//! Timecode-Hardware: LTC über Audio (cpal) und MTC über MIDI (midir), in
//! beide Richtungen. Die Logik (Kodieren/Dekodieren, Uhr) steckt in
//! [`crate::core::timecode_io`]; hier nur Geräte und Threads.
//!
//! * **Ausgang** ([`TimecodeOutputs`]): folgt der geteilten Generator-Uhr.
//!   LTC läuft in einem eigenen Audio-Stream (macOS mischt mehrere Streams
//!   auf demselben Gerät), MTC auf einem eigenen Thread mit Quarter-Frames.
//! * **Eingang** ([`TimecodeInputs`]): LTC aus einem Audio-Eingang oder MTC
//!   aus einem MIDI-Eingang; liefert Timecodes an die App.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::core::timecode_io::{
    mtc_full_frame, mtc_quarter_frame, mtc_quarter_interval, LtcDecoder, LtcEncoder, MtcDecoder,
    TimecodeClock, TimecodeConfig, TimecodeInput,
};
use crate::core::Timecode;

/// Geteilte Generator-Uhr (App, LTC-Callback, MTC-Thread).
pub type SharedClock = Arc<Mutex<TimecodeClock>>;

/// Woher ein empfangener Timecode kam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimecodeSource {
    /// LTC über Audio.
    Ltc,
    /// MTC über MIDI.
    Mtc,
    /// OSC `/kuhplay/timecode`.
    Osc,
    /// Eigener Generator (Option „Follow generator").
    Generator,
}

impl TimecodeSource {
    /// Kurzlabel für die Anzeige.
    pub fn label(self) -> &'static str {
        match self {
            TimecodeSource::Ltc => "LTC",
            TimecodeSource::Mtc => "MTC",
            TimecodeSource::Osc => "OSC",
            TimecodeSource::Generator => "GEN",
        }
    }
}

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

/// Namen aller Audio-Eingänge (für die Auswahl).
pub fn audio_input_names() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .map(|devices| devices.filter_map(|d| device_name(&d)).collect())
        .unwrap_or_default()
}

/// Namen aller MIDI-Eingänge bzw. -Ausgänge (für die Auswahl).
pub fn midi_port_names(output: bool) -> Vec<String> {
    if output {
        let Ok(midi) = midir::MidiOutput::new("kuhplay-list") else {
            return Vec::new();
        };
        midi.ports()
            .iter()
            .filter_map(|p| midi.port_name(p).ok())
            .collect()
    } else {
        let Ok(midi) = midir::MidiInput::new("kuhplay-list") else {
            return Vec::new();
        };
        midi.ports()
            .iter()
            .filter_map(|p| midi.port_name(p).ok())
            .collect()
    }
}

/// f32-Stream-Konfiguration für ein Gerät (Standard-Rate).
fn f32_config(device: &cpal::Device, input: bool) -> Result<cpal::StreamConfig, String> {
    let supported = if input {
        device.default_input_config()
    } else {
        device.default_output_config()
    }
    .map_err(|e| format!("no default config: {e}"))?;
    if supported.sample_format() == cpal::SampleFormat::F32 {
        return Ok(supported.into());
    }
    let rate = supported.sample_rate();
    let configs: Vec<cpal::SupportedStreamConfigRange> = if input {
        device
            .supported_input_configs()
            .map_err(|e| e.to_string())?
            .collect()
    } else {
        device
            .supported_output_configs()
            .map_err(|e| e.to_string())?
            .collect()
    };
    configs
        .into_iter()
        .find(|c| {
            c.sample_format() == cpal::SampleFormat::F32
                && c.min_sample_rate() <= rate
                && c.max_sample_rate() >= rate
        })
        .map(|c| c.with_sample_rate(rate).config())
        .ok_or_else(|| "no f32 config available".to_string())
}

fn find_device(name: Option<&str>, input: bool) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    match name {
        Some(name) => {
            let mut devices: Box<dyn Iterator<Item = cpal::Device>> = if input {
                Box::new(host.input_devices().map_err(|e| e.to_string())?)
            } else {
                Box::new(host.output_devices().map_err(|e| e.to_string())?)
            };
            devices
                .find(|d| device_name(d).as_deref() == Some(name))
                .ok_or_else(|| format!("audio device \"{name}\" not found"))
        }
        None => if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
        .ok_or_else(|| "no audio device available".to_string()),
    }
}

fn find_midi_port<T: midir::MidiIO>(io: &T, name: Option<&str>) -> Result<T::Port, String> {
    let ports = io.ports();
    match name.filter(|n| !n.trim().is_empty()) {
        Some(name) => {
            let needle = name.to_lowercase();
            ports
                .into_iter()
                .find(|p| {
                    io.port_name(p)
                        .is_ok_and(|n| n.to_lowercase().contains(&needle))
                })
                .ok_or_else(|| format!("MIDI port \"{name}\" not found"))
        }
        None => ports
            .into_iter()
            .next()
            .ok_or_else(|| "no MIDI port available".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Ausgänge
// ---------------------------------------------------------------------------

/// Laufende Timecode-Ausgänge. Drop beendet sie.
pub struct TimecodeOutputs {
    _ltc: Option<cpal::Stream>,
    mtc_stop: Option<Arc<AtomicBool>>,
    /// Fehler beim Öffnen (Anzeige in den Settings).
    pub errors: Vec<String>,
}

impl Drop for TimecodeOutputs {
    fn drop(&mut self) {
        if let Some(stop) = &self.mtc_stop {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

impl TimecodeOutputs {
    /// Öffnet die in `config` aktivierten Ausgänge.
    pub fn start(config: &TimecodeConfig, clock: SharedClock) -> Self {
        let mut errors = Vec::new();
        let ltc = if config.ltc_out {
            match start_ltc_out(config, clock.clone()) {
                Ok(stream) => Some(stream),
                Err(err) => {
                    errors.push(format!("LTC out: {err}"));
                    None
                }
            }
        } else {
            None
        };
        let mtc_stop = if config.mtc_out {
            match start_mtc_out(config.mtc_out_device.as_deref(), clock) {
                Ok(stop) => Some(stop),
                Err(err) => {
                    errors.push(format!("MTC out: {err}"));
                    None
                }
            }
        } else {
            None
        };
        Self {
            _ltc: ltc,
            mtc_stop,
            errors,
        }
    }
}

/// Zustand des LTC-Audio-Callbacks.
struct LtcOutState {
    encoder: LtcEncoder,
    buffer: VecDeque<f32>,
    /// Nächster zu kodierender Frame.
    next: Timecode,
    frame_index: u64,
    version: Option<u64>,
    running: bool,
    scratch: Vec<f32>,
}

fn start_ltc_out(config: &TimecodeConfig, clock: SharedClock) -> Result<cpal::Stream, String> {
    let device = find_device(config.ltc_out_device.as_deref(), false)?;
    let stream_config = f32_config(&device, false)?;
    let channels = usize::from(stream_config.channels);
    let channel = usize::from(config.ltc_out_channel.max(1)) - 1;
    if channel >= channels {
        return Err(format!(
            "channel {} not available ({channels} channels)",
            channel + 1
        ));
    }
    let sample_rate = stream_config.sample_rate;
    let mut state = LtcOutState {
        encoder: LtcEncoder::new(sample_rate, config.ltc_out_level_db),
        buffer: VecDeque::new(),
        next: Timecode::default(),
        frame_index: 0,
        version: None,
        running: false,
        scratch: Vec::new(),
    };
    let stream = device
        .build_output_stream(
            stream_config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let frames = data.len() / channels;
                let now = Instant::now();
                if let Ok(clock) = clock.try_lock() {
                    let current = clock.at(now);
                    // Neu ausrichten bei Start/Stop/Set oder wenn die
                    // Audio-Uhr mehr als 2 Frames von der Generator-Uhr abweicht.
                    let buffered = (state.buffer.len() as f64 * current.fps.rate()
                        / f64::from(sample_rate.max(1))) as u64;
                    let drift = state
                        .next
                        .frames
                        .abs_diff(current.frames + buffered)
                        .saturating_sub(1);
                    if state.version != Some(clock.version)
                        || (state.running && current.fps == state.next.fps && drift > 2)
                    {
                        state.version = Some(clock.version);
                        state.running = clock.is_running();
                        state.buffer.clear();
                        state.next = current;
                        state.frame_index = 0;
                    }
                }
                if state.running {
                    while state.buffer.len() < frames {
                        state.scratch.clear();
                        let (tc, index) = (state.next, state.frame_index);
                        state.encoder.encode_frame(tc, index, &mut state.scratch);
                        state.buffer.extend(state.scratch.iter().copied());
                        state.next = tc.add_frames(1);
                        state.frame_index += 1;
                    }
                }
                for frame in data.chunks_mut(channels) {
                    let sample = if state.running {
                        state.buffer.pop_front().unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    for (i, out) in frame.iter_mut().enumerate() {
                        *out = if i == channel { sample } else { 0.0 };
                    }
                }
            },
            |err| tracing::error!("ltc out stream error: {err}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    tracing::info!(channel = channel + 1, "ltc-ausgang gestartet");
    Ok(stream)
}

fn start_mtc_out(device: Option<&str>, clock: SharedClock) -> Result<Arc<AtomicBool>, String> {
    let midi = midir::MidiOutput::new("kuhplay-mtc").map_err(|e| e.to_string())?;
    let port = find_midi_port(&midi, device)?;
    let mut conn = midi
        .connect(&port, "kuhplay-mtc")
        .map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    std::thread::Builder::new()
        .name("kuhplay-mtc-out".to_string())
        .spawn(move || {
            let mut version = None;
            let mut piece = 0u8;
            let mut latched = Timecode::default();
            let mut next_at = Instant::now();
            while !stop_thread.load(Ordering::Relaxed) {
                let now = Instant::now();
                let (snapshot, current) = match clock.lock() {
                    Ok(c) => (*c, c.at(now)),
                    Err(_) => return,
                };
                if version != Some(snapshot.version) {
                    // Start/Stop/Set: Position per Full-Frame melden.
                    version = Some(snapshot.version);
                    let _ = conn.send(&mtc_full_frame(current));
                    piece = 0;
                    next_at = now;
                }
                if !snapshot.is_running() {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                if now < next_at {
                    std::thread::sleep((next_at - now).min(Duration::from_millis(5)));
                    continue;
                }
                if piece == 0 {
                    latched = current;
                }
                let _ = conn.send(&mtc_quarter_frame(latched, piece));
                piece = (piece + 1) % 8;
                next_at += mtc_quarter_interval(current.fps);
                // Zu weit hinten (z. B. Rechner hing): nicht nachholen.
                if now.saturating_duration_since(next_at) > Duration::from_millis(100) {
                    next_at = now;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    tracing::info!("mtc-ausgang gestartet");
    Ok(stop)
}

// ---------------------------------------------------------------------------
// Eingänge
// ---------------------------------------------------------------------------

/// Laufender Timecode-Eingang. Drop beendet ihn.
pub struct TimecodeInputs {
    _ltc: Option<cpal::Stream>,
    _mtc: Option<midir::MidiInputConnection<()>>,
    rx: mpsc::Receiver<(Timecode, TimecodeSource)>,
}

impl TimecodeInputs {
    /// Öffnet den in `config` gewählten Eingang. `on_timecode` läuft auf dem
    /// Geräte-Thread bei jedem Timecode (z. B. Repaint anfordern).
    pub fn start(
        config: &TimecodeConfig,
        on_timecode: impl Fn() + Send + 'static,
    ) -> Result<Option<Self>, String> {
        let (tx, rx) = mpsc::channel();
        match config.input {
            TimecodeInput::Off => Ok(None),
            TimecodeInput::Ltc => {
                let device = find_device(config.ltc_in_device.as_deref(), true)?;
                let stream_config = f32_config(&device, true)?;
                let channels = usize::from(stream_config.channels);
                let channel = usize::from(config.ltc_in_channel.max(1)) - 1;
                if channel >= channels {
                    return Err(format!(
                        "channel {} not available ({channels} channels)",
                        channel + 1
                    ));
                }
                let mut decoder = LtcDecoder::new(stream_config.sample_rate);
                decoder.set_forced(config.input_fps);
                let mut mono = Vec::new();
                let stream = device
                    .build_input_stream(
                        stream_config,
                        move |data: &[f32], _: &cpal::InputCallbackInfo| {
                            mono.clear();
                            mono.extend(data.chunks(channels).map(|f| f[channel]));
                            if let Some(tc) = decoder.feed(&mono).pop() {
                                if tx.send((tc, TimecodeSource::Ltc)).is_ok() {
                                    on_timecode();
                                }
                            }
                        },
                        |err| tracing::error!("ltc in stream error: {err}"),
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                stream.play().map_err(|e| e.to_string())?;
                tracing::info!(channel = channel + 1, "ltc-eingang gestartet");
                Ok(Some(Self {
                    _ltc: Some(stream),
                    _mtc: None,
                    rx,
                }))
            }
            TimecodeInput::Mtc => {
                let mut midi =
                    midir::MidiInput::new("kuhplay-mtc-in").map_err(|e| e.to_string())?;
                // MTC sind System-Common-/SysEx-Nachrichten: nicht ausfiltern.
                midi.ignore(midir::Ignore::None);
                let port = find_midi_port(&midi, config.mtc_in_device.as_deref())?;
                let mut decoder = MtcDecoder::default();
                decoder.set_forced(config.input_fps);
                let conn = midi
                    .connect(
                        &port,
                        "kuhplay-mtc-in",
                        // Zeitstempel in µs: misst das Tempo (23,976 vs. 24, 29,97 vs. 30).
                        move |stamp, bytes, _| {
                            if let Some(tc) = decoder.feed_at(bytes, Some(stamp as f64 / 1e6)) {
                                if tx.send((tc, TimecodeSource::Mtc)).is_ok() {
                                    on_timecode();
                                }
                            }
                        },
                        (),
                    )
                    .map_err(|e| e.to_string())?;
                tracing::info!("mtc-eingang gestartet");
                Ok(Some(Self {
                    _ltc: None,
                    _mtc: Some(conn),
                    rx,
                }))
            }
        }
    }

    /// Alle seit dem letzten Aufruf empfangenen Timecodes.
    pub fn drain(&self) -> Vec<(Timecode, TimecodeSource)> {
        self.rx.try_iter().collect()
    }
}
