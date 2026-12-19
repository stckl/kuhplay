//! **Produktive Media-Engine** mit echtem Audio- und Video-Playout.
//!
//! ## Backends
//!
//! * **Audio:** [`super::audio_backend::AudioBackend`] – symphonia-Dekodierung
//!   (mp3/aac/flac/ogg/wav/m4a/…) + cpal-Ausgabe (CoreAudio/WASAPI/ALSA).
//! * **Video:** [`super::video_backend::VideoBackend`] – ffmpeg-Subprocess
//!   (`rawvideo`/`rgba`), frame-genaues Pacing über eine virtuelle Uhr.
//! * **Diashow:** `image`-Preloading + Crossfade im Engine-Tick.
//! * **HTML5:** virtuell (wie Mock) – Events `HtmlLoaded`/`JsExecuted`/
//!   `JsonReceived` mit exakten Timestamps; eine produktive `WryEngine`
//!   mappt sie später auf `wry::WebView::evaluate_script`.
//!
//! ## Scheduling
//!
//! Spiegelt die Semantik der [`super::MockMediaEngine`] (Pre-Wait → Started →
//! Loops/Slices → Finished → Post-Wait), nur dass das Einheiten-Ende aus dem
//! Backend gelesen wird: Audio endet bei `is_finished` (EOF + FIFO leer),
//! Video bei `is_eof` (ffmpeg-Pipe zu) – jeweils begrenzt durch die
//! Cue-Duration (früheres Ende gewinnt).
//!
//! ## Compositor (Screens / Area of Interest / Hard Edge)
//!
//! Pro Stage wird ein Canvas (Größe aus [`Stage::geometry`]) komponiert –
//! siehe [`super::compositor`]. Das Ergebnis landet im `stage_frames`-Store
//! des [`super::EngineHandle`]; die GUI zeigt es als Stage-Fenster und/oder
//! auf einem Hardware-Display (Screen-Zuordnung, [`Stage::screen`]).
//! Zusätzlich kann eine Stage auf eine Blackmagic-Decklink-Karte ausgegeben
//! werden (ffmpeg-Subprocess, siehe [`super::decklink`]; konfiguriert via
//! `KUHPLAY_DECKLINK_*`).
//!
//! ## Erweiterung
//!
//! * GPU-Compositor (wgpu) statt CPU-Nearest; NDI-Out als Stage-Senke.

mod chase;
mod commands;
mod decklink_out;
mod fades;
mod holds;
mod media;
mod render;
mod slideshow;
mod tick;

use crate::sync::LockExt;
use std::collections::{HashMap, HashSet};
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::core::{
    db_to_linear, linear_to_db_clamped, FadeCurve, FadeParam, HtmlSource, LoopMode, ShowResult,
    SlideNav, SlideShow, Stage, SurfaceGeometry, Timecode,
};

use super::audio_backend::AudioBackend;
use super::compositor::{canvas_size, Compositor, SurfaceEntry};
use super::decklink::{scale_nearest, DecklinkConfig, DecklinkSink};
use super::frame::{
    new_frame_store, new_opacity_store, new_route_frame_store, new_stage_frame_store, FrameStore,
    OpacityStore, RouteFrameStore, StageFrameStore, VideoFrame,
};
use super::route_renderer;
use super::video_backend::VideoBackend;
use super::webview_backend::{cef_binary, WebviewInstance};
use super::{EngineCommand, EngineEvent, MediaEngine};
use crate::core::{OutputRoute, RouteManager};

/// Tick-Intervall der Engine (Real-Uhr).
// 16 ms: Stage-/Routen-Re-Render mindestens mit ~60 Hz, damit Videoausgabe
// (25/30 fps) nicht ruckelt (50 ms wären nur 20 Hz und sichtbares Judder).
const TICK: Duration = Duration::from_millis(16);
/// Simulierte Laufzeit für HTML5-Cues ohne `duration` (wie Mock).
const DEFAULT_PLAYBACK: Duration = Duration::from_secs(5);

/// Art eines laufenden Playbacks.
#[derive(Debug, Clone)]
enum PlaybackKind {
    /// Audio über cpal/symphonia.
    Audio,
    /// Video über ffmpeg.
    Video,
    /// HTML5 (virtuell – WebView-Bridge-Events).
    Html(HtmlSource),
    /// Diashow (Preload + Crossfade im Tick).
    SlideShow(SlideShowState),
    /// Wait-Cue: reine Timer-Unit (kein Backend, Position = Wanduhr).
    Wait,
}

/// Diashow-Laufzeitzustand.
#[derive(Debug, Clone)]
struct SlideShowState {
    show: SlideShow,
    /// Vorab dekodierte RGBA-Frames (einmaliges Preloading).
    frames: Vec<Arc<VideoFrame>>,
    index: usize,
    started_at: Duration,
    next_advance_at: Option<Duration>,
    /// Crossfade: (vorheriger Index, Start-Zeitpunkt).
    crossfade: Option<(usize, Duration)>,
    /// Seit wann das aktuelle bzw. vorherige Dia zu sehen ist (Ken Burns).
    slide_started: Duration,
    prev_started: Duration,
    /// Ausgabefläche der Effekt-Pipeline (Ken Burns / dynamische Übergänge).
    canvas: (u32, u32),
}

impl SlideShowState {
    /// Wechsel auf Dia `next` zum Zeitpunkt `now` (Übergang startet, sofern
    /// einer eingestellt ist).
    fn switch_to(&mut self, next: usize, now: Duration) {
        let prev = self.index;
        self.index = next;
        self.prev_started = self.slide_started;
        self.slide_started = now;
        if self.show.transition != crate::core::SlideTransition::Cut
            && !self.show.crossfade.is_zero()
        {
            self.crossfade = Some((prev, now));
        }
    }

    /// Zeiten nach einer Pause verschieben (Ken Burns und Auto-Advance
    /// laufen dort weiter, wo sie angehalten wurden).
    fn shift(&mut self, by: Duration) {
        self.slide_started += by;
        self.prev_started += by;
        if let Some((_, started)) = &mut self.crossfade {
            *started += by;
        }
        if let Some(at) = &mut self.next_advance_at {
            *at += by;
        }
    }

    /// Bild mit Ken Burns / dynamischem Übergang (siehe `slide_fx`).
    /// `None`: Effekt-Pipeline nicht nötig (statisches Dia).
    fn render_fx(&mut self, now: Duration) -> Option<Arc<VideoFrame>> {
        use super::slide_fx::{self, Camera, Layer};
        let show = &self.show;
        if !show.ken_burns && !show.transition.is_dynamic() {
            return None;
        }
        let ken_burns = show.ken_burns;
        let crossfade = show.crossfade;
        let camera = |index: usize, started: Duration| {
            if !ken_burns {
                return Camera::STILL;
            }
            let span = (show.hold_at(index) + crossfade).as_secs_f32().max(0.001);
            slide_fx::ken_burns(index, now.saturating_sub(started).as_secs_f32() / span)
        };
        let current = self.frames.get(self.index)?;
        let cur = Layer::new(current, camera(self.index, self.slide_started));
        if let Some((prev, started)) = self.crossfade.filter(|_| !crossfade.is_zero()) {
            let t = now.saturating_sub(started).as_secs_f32() / crossfade.as_secs_f32();
            if let (true, Some(prev_frame)) = (t < 1.0, self.frames.get(prev)) {
                let transition = slide_fx::resolve(show.transition, self.index);
                let old = Layer::new(prev_frame, camera(prev, self.prev_started));
                return Some(Arc::new(slide_fx::transition_frame(
                    self.canvas,
                    transition,
                    old,
                    cur,
                    t,
                )));
            }
            self.crossfade = None;
        }
        if !ken_burns {
            // Statisches Dia ohne Übergang: das vorab dekodierte Bild genügt.
            return Some(current.clone());
        }
        Some(Arc::new(slide_fx::render(
            self.canvas.0,
            self.canvas.1,
            &[cur],
        )))
    }
}

/// Ein laufendes Playback (spiegelt die Mock-Semantik).
struct ActivePlayback {
    kind: PlaybackKind,
    /// Medienpfad (Audio/Video – für Loop-Neustart und Slice-Seeks).
    path: Option<String>,
    /// Audio-Routing (Mehrkanal-Patch/Pan – an das Audio-Backend gereicht).
    route: Option<crate::core::AudioRoute>,
    stage: Option<String>,
    layer: u32,
    /// Surface-Geometrie auf der Stage (AoI/Hard-Edge/Opacity).
    surface: Option<SurfaceGeometry>,
    received_at: Duration,
    pre_wait: Duration,
    started_at: Option<Duration>,
    /// Akkumulierte Laufzeit vor Pausen (nur Html/Diashow; Media: Backend).
    accumulated: Duration,
    paused_since: Option<Duration>,
    /// In-Point im Medium (Seek nach Play-Start).
    in_at: Option<Duration>,
    /// Out-Point im Medium (danach Unit-Ende).
    out_at: Option<Duration>,
    /// Cue-Duration (0 = bis EOF/Stop).
    duration: Duration,
    loop_mode: LoopMode,
    /// Abgeflachter Slice-Plan (Segment-Dauern × Play Count).
    plan: Vec<Duration>,
    /// Slice-Startpositionen (parallel zu `plan`, für Backend-Seeks).
    plan_offset: Vec<Duration>,
    plan_index: usize,
    iterations_done: u32,
    finished_at: Option<Duration>,
    post_wait: Duration,
    post_wait_done: bool,
    /// Medien-Dauer aus ffprobe (Video).
    media_duration: Option<Duration>,
    /// Unit-Position, an die zuletzt gespult wurde (Audio/Video): die Backends
    /// zählen ihre Position nach einem Seek wieder ab 0, die Unit-Position ist
    /// also `seek_base + Backend-Position`.
    seek_base: Duration,
}

impl ActivePlayback {
    /// Vergangene Wanduhr-Zeit (Pausen eingefroren) – für Html/Diashow.
    fn wall_elapsed(&self, now: Duration) -> Duration {
        match (self.started_at, self.paused_since) {
            (Some(start), None) => self.accumulated + now.saturating_sub(start),
            _ => self.accumulated,
        }
    }

    /// Darf das Bild dieses Cues gezeigt werden? Ein vorgeladenes Video
    /// liegt schon im Frame-Store – sichtbar erst nach dem Start (Pre-Wait).
    fn shows_picture(&self) -> bool {
        !matches!(self.kind, PlaybackKind::Video) || self.started_at.is_some()
    }

    /// Dauer der aktuellen Einheit.
    fn current_unit(&self) -> Duration {
        if matches!(self.kind, PlaybackKind::Wait) {
            // Wait-Cue: explizite Dauer (0 = sofortiges Ende), nie Default.
            return self.duration;
        }
        let unit0 = if !self.plan.is_empty() {
            self.plan
                .get(self.plan_index)
                .copied()
                .unwrap_or(DEFAULT_PLAYBACK)
        } else {
            Duration::MAX
        };
        // Out-Point begrenzt die Einheit (In/Out).
        if let Some(out) = self.out_at {
            let start = self.in_at.unwrap_or(Duration::ZERO);
            return out.saturating_sub(start).min(unit0);
        }
        if !self.plan.is_empty() {
            return unit0;
        }
        if let PlaybackKind::SlideShow(state) = &self.kind {
            if !self.duration.is_zero() {
                return self.duration;
            }
            if !state.show.auto_advance || state.show.loop_slides {
                return Duration::MAX;
            }
            return state.show.total_duration();
        }
        if !self.duration.is_zero() {
            return self.duration;
        }
        match &self.kind {
            // Ohne Cue-Duration: bis EOF (Media); HTML5 läuft bis zum Stoppen
            // (wie Video/Bild als active cue), hat aber kein EOF.
            PlaybackKind::Audio | PlaybackKind::Video => {
                self.media_duration.unwrap_or(Duration::MAX)
            }
            PlaybackKind::Html(_) => Duration::MAX,
            _ => DEFAULT_PLAYBACK,
        }
    }

    /// Startet eine neue Einheit (Loop/Slice): Position zurücksetzen.
    fn restart_unit(&mut self, now: Duration) {
        self.accumulated = Duration::ZERO;
        self.seek_base = Duration::ZERO;
        self.started_at = Some(now);
        if let PlaybackKind::SlideShow(state) = &mut self.kind {
            state.index = 0;
            state.started_at = now;
            state.slide_started = now;
            state.crossfade = None;
            state.next_advance_at = if state.show.auto_advance {
                Some(now + state.show.hold_at(0))
            } else {
                None
            };
        }
    }
}

/// Ein laufender Fade. Schlüssel in `fades` ist (Ziel-Cue, Parameter) –
/// ein neuer Fade auf denselben Parameter ersetzt den laufenden (docs/AUFTRAG-fade.md).
struct ActiveFade {
    /// Fade-Cue, zu dem dieser Fade gehört (meldet Finished, wenn alle fertig).
    fade_cue: Uuid,
    from: f32,
    target: f32,
    duration: Duration,
    curve: FadeCurve,
    started_at: Duration,
    last_value: f32,
}

/// Aktive WebView-Instanz eines HTML5-Cues: echtes Subprocess-Backend
/// (`webview`), wenn verfügbar, sonst virtueller Fallback (`None`).
/// Laufender Script-Cue: WebView-Instanz + Settle-Deadline. `Loaded` allein
/// beendet den Cue nicht sofort – sonst würde asynchrones JS (setTimeout, fetch)
/// abgeschnitten, wenn die Instanz per Drop gekillt wird (Review E12).
struct ScriptState {
    webview: super::webview_backend::WebviewInstance,
    /// Ab wann der Cue als fertig gilt (nach Loaded + Settle-Frist).
    finish_at: Option<Duration>,
}

/// Settle-Frist nach `loaded`, bevor ein Script-Cue endet
/// (Default 1000 ms, `KUHPLAY_SCRIPT_SETTLE_MS`).
const SCRIPT_SETTLE: Duration = Duration::from_millis(1000);

fn script_settle() -> Duration {
    std::env::var("KUHPLAY_SCRIPT_SETTLE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(SCRIPT_SETTLE)
}

/// Stehendes letztes Bild eines beendeten Cues.
struct HeldFrame {
    stage: String,
    layer: u32,
    surface: SurfaceGeometry,
    frame: Arc<VideoFrame>,
    /// Spätestens dann loslassen (`None` = bis gestoppt oder ersetzt).
    expires: Option<Duration>,
}

/// HTML-Cues halten ihr letztes Bild nach dem regulären Ende so lange, bis
/// der nächste Inhalt auf demselben Layer ein Bild hat (neuer Browser braucht
/// rund eine Sekunde) – höchstens aber so lange. Weiß → weiß ohne Schwarz.
const HTML_HOLD_MAX: Duration = Duration::from_secs(3);

/// Alte Cues, die gehen, sobald der neue ein Bild zeigt.
struct DeferredStop {
    cue_id: Uuid,
    stops: Vec<Uuid>,
    fade: Duration,
}

struct ActiveHtml {
    stage: Option<String>,
    /// Echtes CEF-Subprocess (Drop killt den Subprocess).
    webview: Option<WebviewInstance>,
    /// Nächster fälliger Snapshot (Compositing). `None` bis `Loaded` – vor
    /// dem Laden würde jeder Snapshot fehlschlagen.
    next_snapshot_at: Option<Duration>,
    /// Fehlgeschlagene Snapshots in Folge (Backoff, siehe
    /// [`WEBVIEW_MAX_SNAPSHOT_FAILURES`]).
    snapshot_failures: u32,
    /// Seit wann ein Snapshot unterwegs ist. Es läuft immer nur einer: Dauert
    /// ein Bild länger als das Intervall, stauten sich sonst die Anfragen und
    /// das Bild hinkte immer weiter hinterher.
    snapshot_pending_since: Option<Duration>,
    /// Seite geladen (`Loaded`): Daten und Trigger gehen ab jetzt direkt raus.
    loaded: bool,
    /// Data-Cues vor dem Laden – werden nach `Loaded` zugestellt, dann `in`.
    pending_data: Vec<serde_json::Value>,
    /// Stop mit Out-Animation läuft seit … (Trigger `out` geschickt). Endet bei
    /// `TriggerDone("out")` oder nach [`HTML_OUT_TIMEOUT`].
    closing_since: Option<Duration>,
    /// Out-Animation wegen abgelaufener Dauer (nicht wegen Stop): danach gilt
    /// der Cue als fertig (`Finished`) statt gestoppt.
    finish_on_close: bool,
}

/// So lange ohne neuen Timecode gilt er als angehalten (Chasing pausiert).
/// Bei 25 fps kommen sonst alle 40 ms neue Werte.
const CHASE_TIMECODE_TIMEOUT: Duration = Duration::from_millis(300);

/// Höchstens so lange wartet ein Stop auf die Out-Animation des Templates
/// (docs/KONZEPT-html-templates.md §5); ein zweites Stop beendet sofort.
const HTML_OUT_TIMEOUT: Duration = Duration::from_secs(3);

/// Snapshot-Intervall für WebView-Compositing (HTML5-Cues auf Stages).
// ~60 fps für HTML5-Cues: CSS/JS-Animationen sollen flüssig laufen
// (Offscreen-Rendering wie in OBS Studio), nicht ruckeln.
const WEBVIEW_SNAPSHOT_INTERVAL: Duration = Duration::from_millis(16);

/// Nach dieser Anzahl fehlgeschlagener Snapshots in Folge stellt die Engine
/// die Anfragen ein (z. B. Seite ohne Canvas auf Plattformen ohne nativen
/// Snapshot) – Fehler werden nicht endlos wiederholt.
/// Backoff nach Snapshot-Fehlern (Retry statt Dauer-Stopp).
const WEBVIEW_SNAPSHOT_RETRY_INTERVAL: Duration = Duration::from_millis(500);

/// Bleibt die Antwort so lange aus, gilt der Snapshot als verloren.
const WEBVIEW_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(2);

/// So lange wartet ein Kill höchstens auf das erste Bild des neuen Cues.
const STOP_WHEN_VISIBLE_TIMEOUT: Duration = Duration::from_secs(5);

/// Default-Snapshot-Größe, wenn der Cue keiner Stage zugeordnet ist.
const WEBVIEW_SNAPSHOT_DEFAULT: (u32, u32) = (1280, 720);

/// Die produktive Media-Engine (cpal/symphonia + ffmpeg + Software-Compositor).
pub struct RealMediaEngine {
    audio: Option<AudioBackend>,
    video: VideoBackend,
    frames: FrameStore,
    opacities: OpacityStore,
    stage_frames: StageFrameStore,
    events: Sender<EngineEvent>,
    started_at: Instant,
    active: HashMap<Uuid, ActivePlayback>,
    /// Cues, deren letztes Bild am Ende stehen bleiben soll.
    hold_on_end: HashSet<Uuid>,
    /// Vorladungen, die noch nicht startbereit gemeldet sind (seit wann).
    preload_pending: HashMap<Uuid, Instant>,
    /// Videos, die gerade weich aufholen (Chasing): bis dahin nicht erneut
    /// nachregeln, die Bildanzahl hinkt der Uhr kurz hinterher.
    catching_up: HashMap<Uuid, Instant>,
    /// Stehende letzte Bilder.
    held: HashMap<Uuid, HeldFrame>,
    /// Warten auf das erste Bild eines neuen Cues.
    deferred_stops: Vec<DeferredStop>,
    fades: HashMap<(Uuid, FadeParam), ActiveFade>,
    /// Noch laufende Fades pro Fade-Cue (Finished erst bei 0).
    fade_pending: HashMap<Uuid, u32>,
    /// Data-Cues für HTML-Cues, die gestartet, aber noch nicht angelegt sind
    /// (HTML-Instanz entsteht erst im nächsten Tick) – Auto-Continue direkt
    /// nach dem HTML-Cue darf seine Daten nicht verlieren.
    pending_html_data: HashMap<Uuid, Vec<serde_json::Value>>,
    /// Stop-when-done: Ziel-Cues pro Fade-Cue (Gruppen-Ziel: mehrere Kinder).
    fade_stop_target: HashMap<Uuid, Vec<Uuid>>,
    /// Aktueller Lautstärke-Wert pro Cue (für from=None und Reset nach Neustart).
    current_volumes: HashMap<Uuid, f32>,
    chasing: HashMap<Uuid, Timecode>,
    /// Engine-Zeit des letzten empfangenen Timecodes (Chasing).
    last_timecode_at: Option<Duration>,
    /// Vom Chasing pausierte Cues (Timecode steht) – laufen mit ihm weiter.
    chase_paused: HashSet<Uuid>,
    stages: HashMap<String, Stage>,
    /// Testbild pro Stage-Name („Test Pattern"; überdeckt die Inhalte).
    /// Output Routes und ihre gerenderten Bilder.
    routes: RouteManager,
    route_frames: RouteFrameStore,
    /// Routen, die neu gerendert werden muessen (Config oder Stage-Aenderung).
    route_dirty: HashSet<Uuid>,
    html: HashMap<Uuid, ActiveHtml>,
    compositor: Compositor,
    /// Fade-Zwischenwerte (im Tick nach der Iteration anwenden).
    pending_fade_values: Vec<(Uuid, Uuid, FadeParam, f32)>,
    /// Audio-Device-Fehler nur einmal melden (kein Log-Spam pro Cue).
    audio_broken_reported: bool,
    /// Zusätzliche Audio-Streams (weitere Ausgabegeräte parallel); teilen den
    /// Mixer des primären Backends. Pro Gerät höchstens einer (device_name).
    extra_audio: Vec<AudioBackend>,
    /// DMX-Stand pro Universe (Art-Net und sACN getrennt über Protokoll im
    /// Schlüssel): Light-Cues mit start_channel > 1 mischen sich hinein, statt
    /// Kanäle davor auf 0 zu setzen.
    dmx_state: HashMap<(crate::core::LightProtocol, u16), [u8; crate::core::light::DMX_CHANNELS]>,
    /// Laufende sACN-Sequenznummer pro Universe.
    sacn_seq: HashMap<u16, u8>,
    /// Feste sACN-CID dieser KuhPlay-Instanz (pro Start generiert).
    sacn_cid: [u8; 16],
    /// Zuletzt angewendeter Audio-Patch (überlebt Gerätewechsel des Primären).
    audio_patch: crate::core::AudioPatch,
    /// Decklink-Hardware-Ausgabe (optional, siehe [`Self::start_decklink_from_env`]).
    decklink: Option<DecklinkSink>,
    /// Geteilte Statistik für das EngineHandle (GUI liest mit, G4).
    decklink_stats_handle: std::sync::Arc<std::sync::Mutex<super::decklink::DecklinkStats>>,
    /// Zweiter Decklink-Ausgang für den Key-SDI (Key/Fill, 2-Kabel):
    /// `KUHPLAY_DECKLINK_KEY_DEVICE`. Push: Alpha der Key-Route als Luma.
    decklink_key: Option<DecklinkSink>,
    /// Stage, deren Compositor-Frames auf die Decklink-Karte gehen.
    decklink_stage: String,
    /// Decklink-Framerate (Pacing der Frame-Pushes).
    decklink_fps: u32,
    /// Nächster Push-Zeitpunkt (Engine-Zeit).
    decklink_next_push: Duration,
    /// CEF-Subprocess-Binary für HTML5-Cues (`None` = virtueller Fallback).
    renderer_bin: Option<PathBuf>,
    /// Cue-IDs mit aktiver Audio-Voice (Spiegel für [`super::EngineHandle::audio_voices`]).
    audio_voices: Arc<Mutex<HashSet<Uuid>>>,
    /// MIDI-Ausgang für MIDI-Cues (lazy geöffnet beim ersten `SendMidi`,
    /// Device via `KUHPLAY_MIDI_OUT_DEVICE`; `None` = noch nicht versucht).
    midi_out: Option<super::midi_out::MidiOutputGuard>,
    /// Laufende Script-Cues: WebView-Instanz (führt das JS aus) + Post-Wait.
    /// Nach `Loaded`/Fehler → `Finished` und Entfernen (Tick pollt Events).
    scripts: HashMap<Uuid, ScriptState>,
}

impl RealMediaEngine {
    /// Erzeugt die Engine. Die Stores sind die geteilten des
    /// [`super::EngineHandle`]. Ohne Audio-Device läuft die Engine trotzdem
    /// (Video-only) – Audio-Cues melden `Error`.
    pub fn new(
        frames: FrameStore,
        opacities: OpacityStore,
        stage_frames: StageFrameStore,
        route_frames: RouteFrameStore,
        events: Sender<EngineEvent>,
    ) -> Self {
        let audio_off = std::env::var("KUHPLAY_AUDIO")
            .map(|v| v == "off")
            .unwrap_or(false);
        let audio = if audio_off {
            None
        } else {
            match AudioBackend::new() {
                Ok(backend) => {
                    debug!("audio backend ready (cpal)");
                    Some(backend)
                }
                Err(err) => {
                    warn!(%err, "audio backend unavailable – video-only mode");
                    None
                }
            }
        };
        let video = VideoBackend::new(frames.clone());
        Self {
            audio,
            video,
            frames,
            opacities,
            stage_frames,
            events,
            started_at: Instant::now(),
            dmx_state: HashMap::new(),
            sacn_seq: HashMap::new(),
            sacn_cid: *Uuid::new_v4().as_bytes(),
            active: HashMap::new(),
            hold_on_end: HashSet::new(),
            preload_pending: HashMap::new(),
            catching_up: HashMap::new(),
            held: HashMap::new(),
            deferred_stops: Vec::new(),
            fades: HashMap::new(),
            fade_pending: HashMap::new(),
            pending_html_data: HashMap::new(),
            fade_stop_target: HashMap::new(),
            current_volumes: HashMap::new(),
            chasing: HashMap::new(),
            last_timecode_at: None,
            chase_paused: HashSet::new(),
            stages: HashMap::new(),
            routes: RouteManager::new(),
            route_frames,
            route_dirty: HashSet::new(),
            html: HashMap::new(),
            compositor: Compositor::new(),
            pending_fade_values: Vec::new(),
            audio_broken_reported: false,
            extra_audio: Vec::new(),
            audio_patch: crate::core::AudioPatch::default(),
            decklink: None,
            decklink_stats_handle: std::sync::Arc::new(std::sync::Mutex::new(
                super::decklink::DecklinkStats::default(),
            )),
            decklink_key: None,
            decklink_stage: String::new(),
            decklink_fps: 25,
            decklink_next_push: Duration::ZERO,
            renderer_bin: cef_binary(),
            audio_voices: Arc::new(Mutex::new(HashSet::new())),
            midi_out: None,
            scripts: HashMap::new(),
        }
    }

    /// Setzt den Voice-Store (produktiver Pfad: `spawn_real_engine_with_join`
    /// reicht ihn an die [`super::EngineHandle`] durch).
    pub fn with_audio_voice_store(mut self, store: Arc<Mutex<HashSet<Uuid>>>) -> Self {
        self.audio_voices = store;
        self
    }

    /// Setzt das CEF-Subprocess-Binary für HTML5-Cues (Builder; für
    /// Tests – produktiv wird es in `new()` aufgelöst).
    pub fn with_renderer_bin(mut self, bin: PathBuf) -> Self {
        self.renderer_bin = Some(bin);
        self
    }

    fn now(&self) -> Duration {
        self.started_at.elapsed()
    }

    fn emit(&self, event: EngineEvent) {
        // UI könnte geschlossen sein → Fehler ignorieren (kein Panic).
        let _ = self.events.send(event);
    }
}

/// Meldet das Ergebnis eines asynchronen Sends (ggf. als `EngineEvent::Error`)
/// – läuft im gespawnten Send-Thread.
fn finish_send(events: Sender<EngineEvent>, cue_id: Uuid, label: &str, result: Result<(), String>) {
    if let Err(message) = result {
        let _ = events.send(EngineEvent::Error {
            cue_id: Some(cue_id),
            message: format!("{label} send failed: {message}"),
        });
    }
}

/// Sendet `bytes` per UDP an `host:port` in einem eigenen Thread
/// (fire-and-forget; ein blockierendes Ziel hält die Engine nicht auf).
fn spawn_udp_send(
    events: Sender<EngineEvent>,
    cue_id: Uuid,
    label: &'static str,
    host: String,
    port: u16,
    bytes: Vec<u8>,
) {
    std::thread::spawn(move || {
        let result = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))
            .and_then(|socket| {
                // Broadcast-Ziele (255.255.255.255) brauchen SO_BROADCAST,
                // sonst EACCES/Permission denied (Default-Host der Light-Cues).
                socket.set_broadcast(true)?;
                socket.send_to(&bytes, (host.as_str(), port)).map(|_| ())
            })
            .map_err(|err| err.to_string());
        finish_send(events, cue_id, label, result);
    });
}

impl MediaEngine for RealMediaEngine {
    fn name(&self) -> &'static str {
        "real-media-engine"
    }

    fn handle(&mut self, command: EngineCommand) -> ShowResult<()> {
        self.handle_command(command)
    }

    fn tick(&mut self) {
        self.tick_engine()
    }

    fn shutdown(&mut self) {
        // Alle Backends sauber herunterfahren (keine hängenden Prozesse).
        self.scripts.clear();
        self.decklink_key = None;
        let ids: Vec<Uuid> = self.active.keys().copied().collect();
        if let Some(audio) = self.audio.as_mut() {
            for cue_id in &ids {
                audio.stop_voice(*cue_id);
            }
        }
        for cue_id in &ids {
            self.video.stop(*cue_id);
        }
        debug!("real engine shut down");
    }
}

/// Startet die RealMediaEngine in einem eigenen Thread (wie Mock) und gibt
/// das Handle zurück.
pub fn spawn_real_engine() -> super::EngineHandle {
    spawn_real_engine_with_join().0
}

/// Wie [`spawn_real_engine`], liefert zusätzlich das [`std::thread::JoinHandle`].
pub fn spawn_real_engine_with_join() -> (super::EngineHandle, std::thread::JoinHandle<()>) {
    let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<EngineCommand>();
    let (evt_tx, evt_rx) = crossbeam_channel::unbounded::<EngineEvent>();
    let frames = new_frame_store();
    let opacities = new_opacity_store();
    let stage_frames = new_stage_frame_store();
    let route_frames = new_route_frame_store();

    let frames_e = frames.clone();
    let opacities_e = opacities.clone();
    let stage_frames_e = stage_frames.clone();
    let route_frames_e = route_frames.clone();
    let audio_voices = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
    let audio_voices_e = audio_voices.clone();
    let decklink_stats = std::sync::Arc::new(std::sync::Mutex::new(
        super::decklink::DecklinkStats::default(),
    ));
    let decklink_stats_e = decklink_stats.clone();

    let join = std::thread::Builder::new()
        .name("real-playback-engine".to_string())
        .spawn(move || {
            let mut engine = RealMediaEngine::new(
                frames_e,
                opacities_e,
                stage_frames_e,
                route_frames_e,
                evt_tx,
            )
            .with_audio_voice_store(audio_voices_e)
            .with_decklink_stats(decklink_stats_e);
            // Decklink-Hardware-Ausgabe starten, falls konfiguriert
            // (KUHPLAY_DECKLINK_* – siehe DecklinkConfig::from_env).
            engine.start_decklink_from_env();
            debug!(engine = engine.name(), "engine loop started");
            let ticker = crossbeam_channel::tick(TICK);
            loop {
                crossbeam_channel::select! {
                    recv(cmd_rx) -> msg => match msg {
                        Ok(command) => {
                            if let Err(err) = engine.handle(command) {
                                warn!(%err, "engine command failed");
                            }
                        }
                        Err(_) => break,
                    },
                    recv(ticker) -> _ => engine.tick(),
                }
            }
            engine.shutdown();
            debug!("engine loop terminated");
        })
        .expect("real playback engine thread must spawn");

    (
        super::EngineHandle {
            decklink_stats,
            commands: cmd_tx,
            events: evt_rx,
            frames,
            opacities,
            stage_frames,
            route_frames,
            audio_voices,
        },
        join,
    )
}
