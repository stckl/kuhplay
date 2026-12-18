//! Timecode-Ein- und -Ausgabe als reine Logik (ohne Hardware, testbar):
//!
//! * **LTC** (SMPTE 12M, Audio): [`LtcEncoder`] erzeugt Samples,
//!   [`LtcDecoder`] liest sie zurück.
//! * **MTC** (MIDI Time Code): Quarter-Frames und Full-Frame-SysEx erzeugen
//!   ([`mtc_quarter_frame`], [`mtc_full_frame`]) und lesen ([`MtcDecoder`]).
//! * **Generator-Uhr** ([`TimecodeClock`]): Start/Stop/Set/Reset, aktueller Wert.
//! * **Einstellungen** ([`TimecodeConfig`], mit der Show gespeichert).
//!
//! Drop-Frame wird nicht unterstützt (wie [`Fps`]).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::core::timecode::{Fps, Timecode};

// ---------------------------------------------------------------------------
// Einstellungen
// ---------------------------------------------------------------------------

/// Woher eingehender Timecode kommt (OSC `/kuhplay/timecode` geht immer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimecodeInput {
    /// Nur OSC.
    #[default]
    Off,
    /// LTC über einen Audio-Eingang.
    Ltc,
    /// MTC über einen MIDI-Eingang.
    Mtc,
}

impl TimecodeInput {
    /// Alle Quellen (UI).
    pub const ALL: [TimecodeInput; 3] =
        [TimecodeInput::Off, TimecodeInput::Ltc, TimecodeInput::Mtc];

    /// Anzeige-Label.
    pub fn label(self) -> &'static str {
        match self {
            TimecodeInput::Off => "OSC only",
            TimecodeInput::Ltc => "LTC (audio in)",
            TimecodeInput::Mtc => "MTC (MIDI in)",
        }
    }
}

/// Timecode-Einstellungen der Show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimecodeConfig {
    /// Eingangs-Quelle.
    #[serde(default)]
    pub input: TimecodeInput,
    /// LTC-Eingang: Audio-Gerät (`None` = System-Standard).
    #[serde(default)]
    pub ltc_in_device: Option<String>,
    /// LTC-Eingang: Kanal (1-basiert).
    #[serde(default = "one")]
    pub ltc_in_channel: u16,
    /// MTC-Eingang: MIDI-Gerät (Namens-Teil; `None` = erstes).
    #[serde(default)]
    pub mtc_in_device: Option<String>,
    /// Eingang: Bildrate fest vorgeben (`None` = automatisch erkennen).
    #[serde(default)]
    pub input_fps: Option<Fps>,
    /// Generator: Bildrate.
    #[serde(default)]
    pub gen_fps: Fps,
    /// Generator: Startwert (Reset), z. B. 01:00:00:00.
    #[serde(default = "default_gen_start")]
    pub gen_start: Timecode,
    /// LTC-Ausgang aktiv.
    #[serde(default)]
    pub ltc_out: bool,
    /// LTC-Ausgang: Audio-Gerät (`None` = System-Standard).
    #[serde(default)]
    pub ltc_out_device: Option<String>,
    /// LTC-Ausgang: Kanal (1-basiert).
    #[serde(default = "one")]
    pub ltc_out_channel: u16,
    /// LTC-Ausgang: Pegel in dBFS.
    #[serde(default = "default_ltc_level")]
    pub ltc_out_level_db: f32,
    /// MTC-Ausgang aktiv.
    #[serde(default)]
    pub mtc_out: bool,
    /// MTC-Ausgang: MIDI-Gerät (Namens-Teil; `None` = erstes).
    #[serde(default)]
    pub mtc_out_device: Option<String>,
    /// Cues folgen dem eigenen Generator (Timecode-Trigger und Chasing), wenn
    /// kein externer Timecode kommt.
    #[serde(default)]
    pub follow_generator: bool,
}

fn one() -> u16 {
    1
}
fn default_gen_start() -> Timecode {
    Timecode::from_hmsf(1, 0, 0, 0, Fps::Fps25)
}
fn default_ltc_level() -> f32 {
    -12.0
}

impl Default for TimecodeConfig {
    fn default() -> Self {
        Self {
            input: TimecodeInput::Off,
            ltc_in_device: None,
            ltc_in_channel: 1,
            mtc_in_device: None,
            input_fps: None,
            gen_fps: Fps::Fps25,
            gen_start: default_gen_start(),
            ltc_out: false,
            ltc_out_device: None,
            ltc_out_channel: 1,
            ltc_out_level_db: default_ltc_level(),
            mtc_out: false,
            mtc_out_device: None,
            follow_generator: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Generator-Uhr
// ---------------------------------------------------------------------------

/// Steuerbefehl für den Timecode-Generator (Steuer-Cue oder UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimecodeGenAction {
    /// Laufen lassen (ab dem aktuellen Wert).
    Start,
    /// Anhalten (Wert bleibt stehen).
    Stop,
    /// Auf einen Wert setzen (läuft weiter, wenn er lief).
    Set(Timecode),
    /// Auf den Startwert der Einstellungen zurück und anhalten.
    Reset,
}

/// Uhr des Generators: Wert = Basis + verstrichene Zeit, solange er läuft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimecodeClock {
    /// Wert beim letzten Start/Set/Stop.
    pub base: Timecode,
    /// Läuft seit (wenn er läuft).
    pub running_since: Option<Instant>,
    /// Zählt jede Änderung (Ausgänge synchronisieren sich darauf neu).
    pub version: u64,
}

impl TimecodeClock {
    /// Neue, stehende Uhr.
    pub fn new(start: Timecode) -> Self {
        Self {
            base: start,
            running_since: None,
            version: 0,
        }
    }

    /// Läuft die Uhr?
    pub fn is_running(&self) -> bool {
        self.running_since.is_some()
    }

    /// Wert zum Zeitpunkt `now`.
    pub fn at(&self, now: Instant) -> Timecode {
        match self.running_since {
            Some(since) => {
                let elapsed = now.saturating_duration_since(since).as_nanos();
                let (num, den) = self.base.fps.ratio();
                let frames = elapsed * u128::from(num) / (u128::from(den) * 1_000_000_000);
                self.base.add_frames(frames as u64)
            }
            None => self.base,
        }
    }

    /// Befehl anwenden. `start` = Startwert für Reset, `fps` = Bildrate.
    pub fn apply(&mut self, action: TimecodeGenAction, start: Timecode, now: Instant) {
        match action {
            TimecodeGenAction::Start => {
                if self.running_since.is_none() {
                    self.running_since = Some(now);
                }
            }
            TimecodeGenAction::Stop => {
                self.base = self.at(now);
                self.running_since = None;
            }
            TimecodeGenAction::Set(tc) => {
                self.base = with_fps(tc, self.base.fps);
                if self.running_since.is_some() {
                    self.running_since = Some(now);
                }
            }
            TimecodeGenAction::Reset => {
                self.base = with_fps(start, self.base.fps);
                self.running_since = None;
            }
        }
        self.version += 1;
    }

    /// Bildrate wechseln (Wert bleibt als HH:MM:SS:FF erhalten).
    pub fn set_fps(&mut self, fps: Fps, now: Instant) {
        if self.base.fps == fps {
            return;
        }
        let current = self.at(now);
        self.base = with_fps(current, fps);
        if self.running_since.is_some() {
            self.running_since = Some(now);
        }
        self.version += 1;
    }
}

/// Timecode in eine andere Bildrate umrechnen (die Anzeige bleibt), siehe
/// [`Timecode::with_fps`].
pub fn with_fps(tc: Timecode, fps: Fps) -> Timecode {
    tc.with_fps(fps)
}

/// Anzeige (Stunden modulo 24, wie LTC/MTC sie übertragen).
pub fn hmsf(tc: Timecode) -> (u64, u64, u64, u64) {
    let (h, m, s, f) = tc.to_hmsf();
    (h % 24, m, s, f)
}

/// Zählweise einer Bildraten-Familie (Anzeige gleich, Tempo verschieden):
/// 23,976/24 → 24, 29,97/30 → 30, DF → 30 DF.
fn counting(fps: Fps) -> Fps {
    match fps {
        Fps::Fps23_976 | Fps::Fps24 => Fps::Fps24,
        Fps::Fps25 => Fps::Fps25,
        Fps::Fps29_97 | Fps::Fps30 => Fps::Fps30,
        Fps::Fps29_97Df | Fps::Fps30Df => Fps::Fps30Df,
    }
}

/// Raten einer Familie (gleiche Anzeige, unterschiedliches Tempo).
fn family(counting: Fps) -> &'static [Fps] {
    match counting {
        Fps::Fps24 => &[Fps::Fps23_976, Fps::Fps24],
        Fps::Fps30 => &[Fps::Fps29_97, Fps::Fps30],
        Fps::Fps30Df => &[Fps::Fps29_97Df, Fps::Fps30Df],
        _ => &[Fps::Fps25],
    }
}

/// Misst das echte Tempo eines Timecode-Stroms, um 23,976 von 24 und 29,97
/// von 30 zu unterscheiden (die Anzeige ist bei beiden gleich, LTC und MTC
/// kennzeichnen das nicht). Braucht gut eine Sekunde ununterbrochenen Lauf.
#[derive(Debug, Clone, Default)]
pub struct RateMeter {
    /// (Zeit in s, Frame-Nummer in der Zählweise der Familie).
    samples: VecDeque<(f64, u64)>,
    counting: Option<Fps>,
    /// Zuletzt erkannte Rate (bleibt, bis eine andere sicher ist).
    detected: Option<Fps>,
}

impl RateMeter {
    /// Einen gelesenen Frame eintragen; Rückgabe: Rate, mit der er gilt.
    pub fn push(&mut self, time: f64, h: u64, m: u64, s: u64, f: u64, counting: Fps) -> Fps {
        if self.counting != Some(counting) {
            self.samples.clear();
            self.counting = Some(counting);
            self.detected = None;
        }
        let frame = Timecode::from_hmsf(h, m, s, f, counting).frames;
        if let Some(&(t0, n0)) = self.samples.back() {
            // Sprung oder Lücke: neu messen (Tempo nur aus ununterbrochenem Lauf).
            let expected = (time - t0) * counting.rate();
            let got = frame as f64 - n0 as f64;
            if time <= t0 || (got - expected).abs() > 2.0 + expected * 0.05 {
                self.samples.clear();
            }
        }
        self.samples.push_back((time, frame));
        while self.samples.len() > 2 && time - self.samples.front().map_or(time, |s| s.0) > 4.0 {
            self.samples.pop_front();
        }
        let candidates = family(counting);
        if let (Some(&(t0, n0)), true) = (self.samples.front(), candidates.len() > 1) {
            let span = time - t0;
            if span >= 1.0 {
                let rate = (frame - n0) as f64 / span;
                self.detected = candidates
                    .iter()
                    .copied()
                    .min_by(|a, b| (a.rate() - rate).abs().total_cmp(&(b.rate() - rate).abs()));
            }
        }
        // Bis zur Messung: ganze Rate, bei Drop-Frame das übliche 29,97.
        self.detected.unwrap_or(match counting {
            Fps::Fps30Df => Fps::Fps29_97Df,
            other => other,
        })
    }
}

// ---------------------------------------------------------------------------
// LTC
// ---------------------------------------------------------------------------

/// Sync-Wort am Ende jedes LTC-Frames (Bits 64–79 in Sende-Reihenfolge).
const LTC_SYNC: [bool; 16] = [
    false, false, true, true, true, true, true, true, true, true, true, true, true, true, false,
    true,
];

/// Die 80 Bits eines LTC-Frames (Bit 0 zuerst gesendet).
pub fn ltc_frame_bits(tc: Timecode) -> [bool; 80] {
    let (h, m, s, f) = hmsf(tc);
    let mut bits = [false; 80];
    let mut put = |start: usize, len: usize, value: u64| {
        for i in 0..len {
            bits[start + i] = (value >> i) & 1 == 1;
        }
    };
    put(0, 4, f % 10);
    put(8, 2, f / 10);
    put(16, 4, s % 10);
    put(24, 3, s / 10);
    put(32, 4, m % 10);
    put(40, 3, m / 10);
    put(48, 4, h % 10);
    put(56, 2, h / 10);
    bits[10] = tc.fps.is_drop();
    bits[64..80].copy_from_slice(&LTC_SYNC);
    // Polaritäts-Bit: gerade Anzahl Nullen im Frame (bei 25 fps Bit 59,
    // sonst Bit 27) – so beginnt jeder Frame mit derselben Flanke.
    let polarity = if tc.fps.frames_per_second() == 25 {
        59
    } else {
        27
    };
    let zeros = bits.iter().filter(|b| !**b).count();
    if zeros % 2 == 1 {
        bits[polarity] = true;
    }
    bits
}

/// Erzeugt LTC als Audio (Biphase-Mark, Rechteck mit weicher Flanke).
#[derive(Debug, Clone)]
pub struct LtcEncoder {
    sample_rate: f64,
    amplitude: f32,
    /// Aktueller Pegel (+1/−1).
    level: f32,
    /// Geglätteter Ausgangswert (Anstiegszeit gegen Klirren).
    smooth: f32,
}

impl LtcEncoder {
    /// Neuer Encoder. `level_db` = Spitzenpegel in dBFS.
    pub fn new(sample_rate: u32, level_db: f32) -> Self {
        Self {
            sample_rate: f64::from(sample_rate),
            amplitude: 10f32.powf(level_db / 20.0),
            level: 1.0,
            smooth: 0.0,
        }
    }

    /// Samples (Mono) eines ganzen Frames anhängen. Länge schwankt um ±1
    /// Sample, damit die Bildrate im Mittel exakt stimmt (`frame_index` =
    /// fortlaufende Frame-Nummer seit Start).
    pub fn encode_frame(&mut self, tc: Timecode, frame_index: u64, out: &mut Vec<f32>) {
        // Samples je Frame = Abtastrate × Nenner / Zähler (29,97: ×1001/30000).
        let (num, den) = tc.fps.ratio();
        let per_frame = self.sample_rate * den as f64 / num as f64;
        let start = (frame_index as f64 * per_frame).round() as u64;
        let end = ((frame_index + 1) as f64 * per_frame).round() as u64;
        let samples = (end - start) as usize;
        let bits = ltc_frame_bits(tc);
        let per_bit = samples as f64 / 80.0;
        let mut next_half = 0.0;
        for i in 0..samples {
            let pos = i as f64;
            // Flanke am Anfang jeder Bitzelle und bei 1 zusätzlich in der Mitte.
            while pos >= next_half {
                let half = (next_half / (per_bit / 2.0)).round() as usize;
                let bit = half / 2;
                if half.is_multiple_of(2) || (bit < 80 && bits[bit]) {
                    self.level = -self.level;
                }
                next_half += per_bit / 2.0;
            }
            // Einfacher Tiefpass: ~25 µs Anstiegszeit (SMPTE: 25±5 µs).
            let alpha = (1.0 / (self.sample_rate * 25e-6)).min(1.0) as f32;
            self.smooth += (self.level - self.smooth) * alpha;
            out.push(self.smooth * self.amplitude);
        }
    }
}

/// Liest LTC aus Audio-Samples (Mono).
#[derive(Debug, Clone)]
pub struct LtcDecoder {
    sample_rate: f64,
    /// Vorzeichen des letzten Samples (mit Hysterese).
    high: bool,
    /// Samples seit der letzten Flanke.
    since_edge: f64,
    /// Geschätzte Dauer einer Bitzelle in Samples.
    bit_period: f64,
    /// Erste Hälfte einer 1 gesehen.
    half_pending: bool,
    /// Zuletzt gelesene Bits (älteste zuerst).
    bits: Vec<bool>,
    /// Gelesene Samples insgesamt (Zeitbasis der Tempo-Messung).
    position: u64,
    meter: RateMeter,
    /// Feste Bildrate statt Erkennung.
    forced: Option<Fps>,
}

impl LtcDecoder {
    /// Bildrate fest vorgeben (`None` = automatisch erkennen).
    pub fn set_forced(&mut self, fps: Option<Fps>) {
        self.forced = fps;
    }

    /// Neuer Decoder.
    pub fn new(sample_rate: u32) -> Self {
        let sample_rate = f64::from(sample_rate);
        Self {
            sample_rate,
            high: false,
            since_edge: 0.0,
            // Start bei 25 fps; passt sich in wenigen Bits an.
            bit_period: sample_rate / 2000.0,
            half_pending: false,
            bits: Vec::with_capacity(96),
            position: 0,
            meter: RateMeter::default(),
            forced: None,
        }
    }

    /// Samples verarbeiten. Rückgabe: jeder fertig gelesene Frame als der
    /// Timecode, der **jetzt** gilt (gelesener Frame + 1, er ist ja schon
    /// vorbei).
    pub fn feed(&mut self, samples: &[f32]) -> Vec<Timecode> {
        let mut out = Vec::new();
        const HYST: f32 = 0.02;
        for &sample in samples {
            self.position += 1;
            self.since_edge += 1.0;
            let flipped = if self.high {
                sample < -HYST
            } else {
                sample > HYST
            };
            if !flipped {
                // Länger als zwei Bitzellen ohne Flanke: Signal weg.
                if self.since_edge > self.bit_period * 3.0 {
                    self.half_pending = false;
                    self.bits.clear();
                }
                continue;
            }
            self.high = !self.high;
            let interval = self.since_edge;
            self.since_edge = 0.0;
            if let Some(tc) = self.edge(interval) {
                out.push(tc);
            }
        }
        out
    }

    fn edge(&mut self, interval: f64) -> Option<Timecode> {
        // Plausibel: 24–30 fps bei ±20 % → Bitzelle 1/2880 s … 1/1536 s.
        let min = self.sample_rate / 2880.0 / 2.0 * 0.7;
        let max = self.sample_rate / 1536.0 * 1.3;
        if !(min..=max).contains(&interval) {
            self.half_pending = false;
            return None;
        }
        if interval > self.bit_period * 0.75 {
            // Ganze Zelle = 0.
            self.half_pending = false;
            self.bit_period = self.bit_period * 0.9 + interval * 0.1;
            self.push_bit(false)
        } else {
            self.bit_period = self.bit_period * 0.9 + interval * 2.0 * 0.1;
            if self.half_pending {
                self.half_pending = false;
                self.push_bit(true)
            } else {
                self.half_pending = true;
                None
            }
        }
    }

    fn push_bit(&mut self, bit: bool) -> Option<Timecode> {
        self.bits.push(bit);
        if self.bits.len() > 80 {
            self.bits.remove(0);
        }
        if self.bits.len() < 80 || self.bits[64..80] != LTC_SYNC {
            return None;
        }
        let value = |start: usize, len: usize| -> u64 {
            (0..len).fold(0, |acc, i| acc | (u64::from(self.bits[start + i]) << i))
        };
        let f = value(0, 4) + 10 * value(8, 2);
        let s = value(16, 4) + 10 * value(24, 3);
        let m = value(32, 4) + 10 * value(40, 3);
        let h = value(48, 4) + 10 * value(56, 2);
        let drop = self.bits[10];
        self.bits.clear();
        // Zählweise aus der Bitlänge (80 Bits je Frame: 24/25/30 liegen 4 %
        // auseinander) und dem Drop-Frame-Bit; das genaue Tempo (23,976 oder
        // 24, 29,97 oder 30) misst der RateMeter über die Zeit.
        let fps_measured = self.sample_rate / (self.bit_period * 80.0);
        let counting = if drop {
            Fps::Fps30Df
        } else {
            [Fps::Fps24, Fps::Fps25, Fps::Fps30]
                .into_iter()
                .min_by(|a, b| {
                    (a.rate() - fps_measured)
                        .abs()
                        .total_cmp(&(b.rate() - fps_measured).abs())
                })
                .unwrap_or_default()
        };
        let time = self.position as f64 / self.sample_rate;
        let fps = match self.forced {
            Some(fps) => fps,
            None => self.meter.push(time, h, m, s, f, counting),
        };
        if f >= fps.frames_per_second() || s > 59 || m > 59 || h > 23 {
            return None;
        }
        Some(Timecode::from_hmsf(h, m, s, f, fps).add_frames(1))
    }
}

// ---------------------------------------------------------------------------
// MTC
// ---------------------------------------------------------------------------

/// MTC-Ratencode (Bits 5–6 des Stunden-Bytes): 0 = 24 (auch 23,976),
/// 1 = 25, 2 = 30 Drop-Frame (29,97 DF), 3 = 30 (auch 29,97 Non-Drop).
fn mtc_rate(fps: Fps) -> u8 {
    match fps {
        Fps::Fps23_976 | Fps::Fps24 => 0,
        Fps::Fps25 => 1,
        Fps::Fps29_97Df | Fps::Fps30Df => 2,
        Fps::Fps29_97 | Fps::Fps30 => 3,
    }
}

/// Zählweise zu einem MTC-Ratencode.
fn counting_from_rate(rate: u8) -> Fps {
    match rate {
        0 => Fps::Fps24,
        1 => Fps::Fps25,
        2 => Fps::Fps30Df,
        _ => Fps::Fps30,
    }
}

/// Quarter-Frame `piece` (0–7) für den Timecode `tc` (MIDI `F1 xx`).
pub fn mtc_quarter_frame(tc: Timecode, piece: u8) -> [u8; 2] {
    let (h, m, s, f) = hmsf(tc);
    let (h, m, s, f) = (h as u8, m as u8, s as u8, f as u8);
    let value = match piece {
        0 => f & 0x0F,
        1 => f >> 4,
        2 => s & 0x0F,
        3 => s >> 4,
        4 => m & 0x0F,
        5 => m >> 4,
        6 => h & 0x0F,
        _ => (h >> 4) & 0x01 | (mtc_rate(tc.fps) << 1),
    };
    [0xF1, (piece & 7) << 4 | (value & 0x0F)]
}

/// Full-Frame-SysEx (Positionieren, z. B. bei Set/Stop).
pub fn mtc_full_frame(tc: Timecode) -> [u8; 10] {
    let (h, m, s, f) = hmsf(tc);
    [
        0xF0,
        0x7F,
        0x7F,
        0x01,
        0x01,
        (mtc_rate(tc.fps) << 5) | h as u8,
        m as u8,
        s as u8,
        f as u8,
        0xF7,
    ]
}

/// Anzeige (Stunden, Minuten, Sekunden, Frames) und Zählweise einer MTC-Nachricht.
type MtcLabels = (u8, u8, u8, u8, Fps);

/// Liest MTC (Quarter-Frames und Full-Frame).
#[derive(Debug, Clone, Default)]
pub struct MtcDecoder {
    pieces: [u8; 8],
    /// Bitmaske der seit dem letzten Frame empfangenen Teile.
    seen: u8,
    meter: RateMeter,
    /// Feste Bildrate statt Erkennung.
    forced: Option<Fps>,
}

impl MtcDecoder {
    /// Bildrate fest vorgeben (`None` = automatisch erkennen).
    pub fn set_forced(&mut self, fps: Option<Fps>) {
        self.forced = fps;
    }

    /// Eine MIDI-Nachricht ohne Zeitstempel verarbeiten (Tempo wird dann
    /// nicht gemessen: 23,976 gilt als 24, 29,97 als 30).
    pub fn feed(&mut self, bytes: &[u8]) -> Option<Timecode> {
        self.feed_at(bytes, None)
    }

    /// Eine MIDI-Nachricht verarbeiten; `time` = Empfangszeit in Sekunden
    /// (für die Tempo-Messung). Rückgabe: aktueller Timecode, wenn die
    /// Nachricht einen ergab.
    pub fn feed_at(&mut self, bytes: &[u8], time: Option<f64>) -> Option<Timecode> {
        let (labels, offset) = self.labels(bytes)?;
        let (h, m, s, f, counting) = labels;
        let fps = match (self.forced, time) {
            (Some(fps), _) => fps,
            // Full-Frame (Offset 0) ist ein Positionssprung, kein Tempo-Messwert.
            (None, Some(t)) if offset > 0 => self.meter.push(
                t,
                u64::from(h),
                u64::from(m),
                u64::from(s),
                u64::from(f),
                counting,
            ),
            (None, _) => match counting {
                Fps::Fps30Df => Fps::Fps29_97Df,
                other => self
                    .meter
                    .detected
                    .filter(|d| counting_of(*d) == other)
                    .unwrap_or(other),
            },
        };
        valid(h, m, s, f, fps).map(|tc| tc.add_frames(offset))
    }

    /// Anzeige aus Quarter-Frames (Offset 2 Frames) oder Full-Frame (Offset 0).
    fn labels(&mut self, bytes: &[u8]) -> Option<(MtcLabels, u64)> {
        match bytes {
            [0xF1, data, ..] => {
                let piece = (data >> 4) & 7;
                self.pieces[usize::from(piece)] = data & 0x0F;
                self.seen |= 1 << piece;
                // Nach Teil 7 (vorwärts) ist der Frame komplett.
                if piece != 7 || self.seen != 0xFF {
                    return None;
                }
                self.seen = 0;
                let p = &self.pieces;
                let f = p[0] | (p[1] << 4);
                let s = p[2] | (p[3] << 4);
                let m = p[4] | (p[5] << 4);
                let h = p[6] | ((p[7] & 1) << 4);
                let counting = counting_from_rate((p[7] >> 1) & 3);
                // Die 8 Teile beschreiben den Frame von vor 2 Frames.
                Some(((h, m, s, f, counting), 2))
            }
            [0xF0, 0x7F, _, 0x01, 0x01, hr, m, s, f, 0xF7] => {
                self.seen = 0;
                let counting = counting_from_rate((hr >> 5) & 3);
                Some(((hr & 0x1F, *m, *s, *f, counting), 0))
            }
            _ => None,
        }
    }
}

fn counting_of(fps: Fps) -> Fps {
    counting(fps)
}

fn valid(h: u8, m: u8, s: u8, f: u8, fps: Fps) -> Option<Timecode> {
    let dropped = fps.is_drop() && s == 0 && !m.is_multiple_of(10) && f < 2;
    (h < 24 && m < 60 && s < 60 && u64::from(f) < fps.frames_per_second() && !dropped)
        .then(|| Timecode::from_hmsf(u64::from(h), u64::from(m), u64::from(s), u64::from(f), fps))
}

/// Abstand zwischen zwei Quarter-Frames.
pub fn mtc_quarter_interval(fps: Fps) -> Duration {
    fps.frame_duration() / 4
}

/// Hängt Cues an den Timecode, die ein Timecode-Trigger bei `start` gestartet
/// hat, während der Timecode schon bei `now` steht: Medien bekommen
/// `timecode_in` (die Engine springt auf `now - start`), Fades laufen nur noch
/// die restliche Zeit.
pub fn chase_commands(
    commands: &mut [crate::engine::EngineCommand],
    start: crate::core::Timecode,
    now: crate::core::Timecode,
    carts: &crate::core::CartManager,
) {
    // In der Bildrate des eingehenden Timecodes rechnen (Anzeige des
    // Triggers übernehmen): so stimmt die echte Zeit auch bei 29,97/23,976.
    let start = start.with_fps(now.fps);
    let late = now.to_duration().saturating_sub(start.to_duration());
    for command in commands.iter_mut() {
        match command {
            crate::engine::EngineCommand::Play {
                cue_id,
                timecode_in,
                pre_wait,
                ..
            } if timecode_in.is_none() => {
                // Eigenes Chasing des Cues (Inspector) hat Vorrang.
                let own = carts
                    .find_cue_any(*cue_id)
                    .and_then(|c| c.timecode_in)
                    .map(|t| t.with_fps(now.fps));
                *timecode_in = Some(own.unwrap_or_else(|| {
                    let pre = crate::core::Timecode::from_duration(*pre_wait, start.fps);
                    start.add_frames(pre.frames)
                }));
            }
            crate::engine::EngineCommand::Fade { duration, .. } => {
                *duration = duration.saturating_sub(late);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tc(h: u64, m: u64, s: u64, f: u64, fps: Fps) -> Timecode {
        Timecode::from_hmsf(h, m, s, f, fps)
    }

    #[test]
    fn ltc_roundtrips_and_detects_every_rate() {
        for fps in Fps::ALL {
            for sample_rate in [44_100, 48_000, 96_000] {
                let mut enc = LtcEncoder::new(sample_rate, -12.0);
                let mut dec = LtcDecoder::new(sample_rate);
                // Über eine Minutengrenze (Drop-Frame) und 3 s lang (Tempo-Messung).
                let start = tc(10, 58, 58, 0, fps);
                let frames = 3 * fps.frames_per_second();
                let mut samples = Vec::new();
                for i in 0..frames {
                    enc.encode_frame(start.add_frames(i), i, &mut samples);
                }
                let got = dec.feed(&samples);
                assert!(
                    got.len() as u64 >= frames - 3,
                    "{fps:?} @ {sample_rate}: {}",
                    got.len()
                );
                // Jeder gelesene Frame = gesendeter Frame + 1. Das letzte Bit
                // eines Frames schließt erst die Flanke des nächsten ab, daher
                // ist der letzte gesendete Frame noch nicht gelesen.
                let last = *got.last().unwrap();
                assert_eq!(last.fps, fps, "Rate erkannt @ {sample_rate}");
                assert_eq!(
                    last,
                    start.add_frames(frames - 1),
                    "{fps:?} @ {sample_rate}"
                );
            }
        }
    }

    #[test]
    fn forced_rate_overrides_detection() {
        let mut enc = LtcEncoder::new(48_000, -12.0);
        let start = tc(1, 0, 0, 0, Fps::Fps24);
        let mut samples = Vec::new();
        for i in 0..10 {
            enc.encode_frame(start.add_frames(i), i, &mut samples);
        }
        let mut dec = LtcDecoder::new(48_000);
        dec.set_forced(Some(Fps::Fps23_976));
        let last = *dec.feed(&samples).last().unwrap();
        assert_eq!(last.fps, Fps::Fps23_976);
        assert_eq!(last.to_hmsf(), (1, 0, 0, 9));
    }

    #[test]
    fn drop_frame_flag_is_sent_in_ltc() {
        assert!(ltc_frame_bits(tc(1, 0, 0, 0, Fps::Fps29_97Df))[10]);
        assert!(!ltc_frame_bits(tc(1, 0, 0, 0, Fps::Fps29_97))[10]);
    }

    #[test]
    fn mtc_detects_every_rate_from_timestamps() {
        for fps in Fps::ALL {
            let mut dec = MtcDecoder::default();
            let start = tc(3, 0, 58, 0, fps);
            let quarter = 1.0 / fps.rate() / 4.0;
            let mut last = None;
            let mut t = 0.0;
            // 4 s Quarter-Frames, jede Folge beschreibt den Frame von vor 2 Frames.
            for seq in 0..(2 * fps.frames_per_second()) {
                let frame = start.add_frames(seq * 2);
                for piece in 0..8 {
                    last = dec
                        .feed_at(&mtc_quarter_frame(frame, piece), Some(t))
                        .or(last);
                    t += quarter;
                }
            }
            let last = last.unwrap();
            assert_eq!(last.fps, fps, "{fps:?}");
            let sent = start.add_frames((2 * fps.frames_per_second() - 1) * 2);
            assert_eq!(last, sent.add_frames(2), "{fps:?}");
        }
    }

    #[test]
    fn ltc_decoder_survives_inverted_and_quiet_signal() {
        let mut enc = LtcEncoder::new(48_000, -30.0);
        let mut samples = Vec::new();
        let start = tc(1, 0, 0, 0, Fps::Fps25);
        for i in 0..10 {
            enc.encode_frame(start.add_frames(i), i, &mut samples);
        }
        let inverted: Vec<f32> = samples.iter().map(|s| -s).collect();
        let got = LtcDecoder::new(48_000).feed(&inverted);
        assert_eq!(
            got.last().map(|t| t.to_hmsf()),
            Some(start.add_frames(9).to_hmsf())
        );
    }

    #[test]
    fn ltc_frame_has_even_zero_count_and_sync_word() {
        for f in 0..25 {
            let bits = ltc_frame_bits(tc(23, 59, 59, f, Fps::Fps25));
            assert_eq!(bits.iter().filter(|b| !**b).count() % 2, 0);
            assert_eq!(bits[64..80], LTC_SYNC);
        }
    }

    #[test]
    fn mtc_quarter_frames_roundtrip_with_two_frame_offset() {
        let mut dec = MtcDecoder::default();
        let t = tc(3, 0, 1, 23, Fps::Fps25);
        let mut got = None;
        for piece in 0..8 {
            got = dec.feed(&mtc_quarter_frame(t, piece)).or(got);
        }
        assert_eq!(got, Some(t.add_frames(2)));
        let t30 = tc(23, 59, 58, 29, Fps::Fps30);
        let mut got = None;
        for piece in 0..8 {
            got = dec.feed(&mtc_quarter_frame(t30, piece)).or(got);
        }
        assert_eq!(got, Some(t30.add_frames(2)));
    }

    #[test]
    fn mtc_full_frame_roundtrip() {
        let t = tc(12, 34, 56, 23, Fps::Fps24);
        assert_eq!(MtcDecoder::default().feed(&mtc_full_frame(t)), Some(t));
    }

    #[test]
    fn clock_start_stop_set_reset() {
        let start = tc(1, 0, 0, 0, Fps::Fps25);
        let t0 = Instant::now();
        let mut clock = TimecodeClock::new(start);
        assert_eq!(clock.at(t0 + Duration::from_secs(5)), start, "steht");
        clock.apply(TimecodeGenAction::Start, start, t0);
        assert_eq!(
            clock.at(t0 + Duration::from_millis(2040)),
            tc(1, 0, 2, 1, Fps::Fps25)
        );
        clock.apply(TimecodeGenAction::Stop, start, t0 + Duration::from_secs(10));
        assert_eq!(
            clock.at(t0 + Duration::from_secs(60)),
            tc(1, 0, 10, 0, Fps::Fps25)
        );
        let target = tc(3, 0, 0, 0, Fps::Fps25);
        clock.apply(TimecodeGenAction::Set(target), start, t0);
        assert_eq!(clock.base, target);
        assert!(!clock.is_running());
        clock.apply(TimecodeGenAction::Reset, start, t0);
        assert_eq!(clock.base, start);
        assert_eq!(clock.version, 4);
    }

    #[test]
    fn fps_change_keeps_hmsf() {
        let t = tc(1, 2, 3, 24, Fps::Fps25);
        assert_eq!(hmsf(with_fps(t, Fps::Fps30)), (1, 2, 3, 24));
        assert_eq!(hmsf(with_fps(t, Fps::Fps24)), (1, 2, 3, 23));
    }
}
