//! Zentrale Anwendungsstruktur ([`eframe::App`]) – Workspace-Layout.
//!
//! Verbindet Domain ([`CartManager`]/[`CueList`](crate::core::CueList)) und
//! Engine ([`EngineHandle`]) mit der `egui`-Oberfläche. Alle
//! Zustandsänderungen laufen über Methoden dieser Struktur; die Panels
//! selbst sind in eigene Module ausgelagert.
//!
//! ## Layout („The Workspace")
//!
//! Verbindlich beschrieben in **`docs/UI.md`** (Layout, Farben,
//! Typografie, Komponenten). Gezeichnet wird es in
//! [`ShowApp::draw_workspace`]:
//!
//! ```text
//! Menüleiste
//! Masthead:  [GO]  STANDBY / Q# • Name / Notes / Toolbar
//! Toolbox | Cue-Liste                                  | Sidebar
//! Inspector (volle Breite)
//! Footer (unterste Zeile)
//! ```
//!
//! * Toolbox = einzige Cue-Typ-Button-Quelle (Masthead-Toolbar entfällt).
//! * Screens/Stages: eigenes Fenster „Workspace Settings" (Seite „Video").
//! * UI-Layout (Panel-Sichtbarkeit, Tabs) persistiert via `eframe::Storage`
//!   ([`super::state::UiState`]).
//!
//! **Wichtig:** Panel-Reihenfolge in egui ist `top → bottom → side →
//! central` – das CentralPanel muss zuletzt hinzugefügt werden und claimt
//! den Restplatz. Bei Bottom-Panels ist das ZUERST hinzugefügte das
//! UNTERSTE (Footer vor Inspector).
//!
//! ## Erweiterung
//!
//! * **Persistenz:** Show als JSON speichern/laden (Datei-Dialog via `rfd`,
//!   siehe `ShowDocument`).
//! * **Mehrere Engine-Instanzen:** Audio- und Video-Engine parallel betreiben.
//! * **Netzwerk-Remote:** Engine-Commands zusätzlich per OSC/WebSocket an
//!   andere Rechner (Show-Caller) weiterleiten.

use crate::sync::LockExt;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Key;
use uuid::Uuid;

use crate::core::timecode_io::with_fps;
use crate::core::{
    cue_type_for_file, default_routes_for_displays, CartManager, Cue, CueStatus, CueType,
    DeviceRef, DisplayRefInfo, DropPlace, GroupMode, LoopMode, OutputRoute, Region, RouteManager,
    ScreenManager, ShowDocument, ShowResult, Stage, StageGeometry, StageManager,
};
use crate::engine::waveform::{Waveform, WaveformCache, WAVEFORM_BUCKETS};
use crate::engine::{EngineCommand, EngineEvent, EngineHandle};
use crate::remote::{
    CartInfo, CueInfo, RemoteCommand, RemoteConfig, RemoteEvent, RemoteStatus, RemoteWorkspace,
    RunningCue, StandbyCue,
};

use super::shortcuts::ShortcutAction;

mod dispatch;
mod editing;
mod events;
mod files;
mod hotkeys;
mod modes;
mod playback;
mod preload;
mod problems;
mod qlab_actions;
mod remote;
mod row_meta;
mod stages;
mod timecode;
mod timing;
mod ui_state;
pub use files::ExportReport;
pub use preload::{
    media_items_of, preload_items_of, PRELOAD_GOS, PRELOAD_MAX_AUDIO, PRELOAD_MAX_VIDEO,
    PRELOAD_TRIGGER_AHEAD,
};
pub use qlab_actions::{draw_quick_dialog, InspectorFocus, QuickDialog, QuickDialogKind};
pub use remote::RemoteServers;
use timing::GroupClock;

use super::{
    audition_window, cue_table, footer, inspector, masthead, menu_bar, shortcuts, sidebar,
    stage_view, status_window, target_search, theme, toolbox,
};

/// Tab-Auswahl der Sidebar („Lists & Carts" / „Active Cues";
/// Screens liegen in den Workspace Settings → Video).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SidebarTab {
    /// Cue-Listen & Carts.
    ListsCarts,
    /// Laufende Cues mit Einzel-Steuerung.
    ActiveCues,
}

/// Tab-Auswahl des Inspectors (typabhängige Tabs, docs/TODO-offen.md Phase 4).
///
/// Serde per Varianten-Name – neue Varianten sind abwärtskompatibel
/// (alte gespeicherte Zustände deserialisieren weiter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InspectorTab {
    /// Grundparameter (Basics-Reihenfolge, zweispaltig).
    Basics,
    /// Trigger (Timecode-In / Chasing).
    Triggers,
    /// Time & Loops (Loop-Modus, Slices, Waveform) – Audio/Video.
    TimeLoops,
    /// Geometry (Stage/Layer/Surface) – Video/HTML5/Diashow.
    Geometry,
    /// Audio Levels (Volume/Patch) – Audio/Video.
    AudioLevels,
    /// Curve (Fade-Parameter/-Kurve/Start/Ziel) – Fade-Cues.
    Curve,
    /// Source (HTML-Quelle + JS-Test) – HTML5-Cues.
    Source,
    /// Slides (Slide-Liste + Transitions) – Diashow-Cues.
    Slides,
    /// Data (Ziel-HTML + JSON-Payload) – HTML-Data-Cues.
    Data,
    /// Text (Text-Inhalt/Schrift/Farbe/Ausrichtung) – Text-Cues.
    Text,
    /// Network (Protokoll/Host/Port/Nachricht) – Network-Cues.
    Network,
    /// MIDI (Typ/Kanal/Note/Velocity) – MIDI-Cues.
    Midi,
    /// Light (Universe/Kanal/Werte/Host) – Light-Cues (Art-Net/sACN DMX).
    Light,
    /// Companion (Host/Port/Page/Row/Column/Aktion) – Companion-Cues.
    Companion,
    /// Timecode (Trigger-Zeitcode + FPS) – Timecode-Cues.
    Timecode,
    /// Script (JavaScript-Quelltext) – Script-Cues.
    ScriptTab,
    /// Group (Modus, Einstellungen je Modus, Timeline-Editor) – Group-Cues.
    Group,
}

impl InspectorTab {
    /// Anzeigename des Tabs (Begriffe, docs/TODO-offen.md Phase 4).
    pub fn label(self) -> &'static str {
        match self {
            InspectorTab::Basics => "Basics",
            InspectorTab::Triggers => "Triggers",
            InspectorTab::TimeLoops => "Time & Loops",
            InspectorTab::Geometry => "Geometry",
            InspectorTab::AudioLevels => "Audio Levels",
            InspectorTab::Curve => "Curve",
            InspectorTab::Source => "Source",
            InspectorTab::Slides => "Slides",
            InspectorTab::Data => "Data",
            InspectorTab::Text => "Text",
            InspectorTab::Network => "Network",
            InspectorTab::Midi => "MIDI",
            InspectorTab::Light => "Light",
            InspectorTab::Companion => "Companion",
            InspectorTab::Timecode => "Timecode",
            InspectorTab::ScriptTab => "Script",
            InspectorTab::Group => "Group",
        }
    }
}

/// Hauptanwendung: Show-Zustand (Carts), Engine-Verbindung und
/// Panel-Sichtbarkeit (Workspace).
pub struct ShowApp {
    /// Cue-Listen & Carts (Domain-Modell).
    pub carts: CartManager,
    /// Playback-Engine (non-blocking).
    pub engine: EngineHandle,
    /// Anzeige-Name der Engine („real"/„mock") – z. B. Workspace-Status-Fenster.
    pub engine_label: String,
    /// Name der Show (Fenster-Titel + Persistenz).
    pub show_name: String,
    /// Show-Mode: Editing deaktiviert (Sicherheitsfunktion).
    pub show_mode: bool,
    /// Audition-Mode: Video-Cues spielen ohne Stage-Ziel (Audio normal).
    pub audition_mode: bool,
    /// Reiner UI-Zustand (Panel-Sichtbarkeit, Tabs, Fenster) – serde-fähig
    /// für die Layout-Persistenz via `eframe::Storage` (docs/TODO-offen.md Phase 0b).
    pub ui: super::state::UiState,
    /// Workspace-Templates („Workspace Templates"): benannte
    /// Layout-Vorlagen, Persistenz über eigenen Storage-Key.
    pub workspace_templates: Vec<super::state::WorkspaceTemplate>,
    /// Eingabe-Puffer für den Namen eines neuen Workspace-Templates
    /// (Settings → General). Reiner Laufzeit-Zustand.
    pub template_name_buffer: String,
    /// Aktuell geöffnete Datei (für „Save Show" ohne Dialog).
    current_file: Option<PathBuf>,
    /// Space-GO wurde gedrückt (Ausführung nach den Panels, damit Hotkeys
    /// nicht mit fokussierten Buttons kollidieren).
    pub(crate) pending_go: bool,
    /// Zuletzt aufgetretener Fehler (UI-Anzeige).
    last_error: Option<String>,
    /// Widget-IDs aller Textfelder des aktuellen Frames. Für das
    /// Hotkey-Gate „Textfeld fokussiert?“: egui 0.30 unterscheidet
    /// Textfelder nicht von Slidern (beide fordern Fokus beim Klick),
    /// daher registrieren die Zeichenfunktionen ihre Textfelder hier.
    pub text_field_ids: HashSet<egui::Id>,
    /// Zuletzt geänderte Startdaten (Cue → Zeitpunkt der letzten Eingabe):
    /// nach kurzer Tipp-Pause gehen sie live an laufende HTML-Cues.
    pub data_edits: HashMap<Uuid, Instant>,
    /// Textfeld-IDs des vorherigen Frames (die Hotkeys lesen diese – ein
    /// Frame Verzögerung ist unkritisch, da Felder vor dem Anklicken
    /// bereits existieren müssen).
    text_field_ids_prev: HashSet<egui::Id>,
    /// Zwischengespeicherter Gate-Wert „Textfeld fokussiert" (aktualisiert
    /// am Ende jedes Frames via [`ShowApp::refresh_text_field_gate`]).
    /// Cache statt Live-Abfrage, weil egui den Fokus bei Esc bereits in
    /// `begin_pass` löscht – bevor die Hotkeys laufen.
    text_field_active: bool,
    /// Clock-Trigger: Zeitpunkt der letzten Prüfung – gefeuert wird nur, was
    /// seitdem fällig wurde (nie doppelt, nichts Vergangenes beim Laden).
    clock_last_check: Option<std::time::SystemTime>,
    /// Startzeitpunkte laufender Cues (für elapsed-Anzeige in der Sidebar).
    started_at: HashMap<Uuid, Instant>,
    /// Medien-Dauer pro Cue (aus `EngineEvent::Started`), Basis fürs Spulen.
    media_durations: HashMap<Uuid, Duration>,
    /// Beendete Cues, deren letztes Bild noch steht.
    holding: HashSet<Uuid>,
    /// Länge noch nicht gespielter Medien (für die Anzeige von Anfang an).
    probed_durations: crate::engine::media_probe::MediaDurations,
    /// Zuletzt vorgeladener Standby-Video-Cue (Cue + Datei).
    /// Zuletzt an die Engine gesendete Vorlade-Menge.
    preload_sent: Vec<crate::engine::PreloadItem>,
    /// Cue-IDs daraus (Anzeige „lädt").
    preload_wanted: HashSet<Uuid>,
    /// Per Load-Cue festgehaltene Cues (bis sie starten oder Unload kommt).
    pinned_loads: HashSet<Uuid>,
    /// Felddefinitionen der HTML-Templates (aus den Template-Dateien gelesen).
    template_schemas: crate::core::html_template::TemplateSchemaCache,
    /// Zwischenablage für „Copy/Paste Cue Properties" (JSON der Cue-Felder).
    properties_clipboard: Option<serde_json::Value>,
    /// Akkumulierte aktive Zeit pausierter Cues.
    banked: HashMap<Uuid, Duration>,
    /// Startzeitpunkte von Cues in Pre-Wait (Countdown in der Pre-Wait-
    /// Spalte, docs/TODO-offen.md Phase 2).
    prewait_started: HashMap<Uuid, Instant>,
    /// Gruppen, deren Fade-Out zum Ende schon läuft (nur einmal auslösen).
    groups_fading_out: HashSet<Uuid>,
    /// Letzter gesendeter Scrub-Seek pro Cue (Zeitstempel, Fraktion) –
    /// Throttle gegen ffmpeg-Neustart-Spam beim Ziehen im Active-Cues-Balken.
    scrub_last: HashMap<Uuid, (Instant, f32)>,
    /// Wanduhr laufender Gruppen (pro Durchgang) – Fallback für die
    /// Zeitanzeige, wenn die Gesamtlaufzeit unbekannt ist (Endlos-Loop,
    /// Kind ohne Dauer wie „HTML bleibt bis GO").
    group_clocks: HashMap<Uuid, GroupClock>,
    /// Stage-Manager: alle Video-Stages mit Screen-Mapping & Geometrie.
    pub stages: StageManager,
    /// Screen-Manager: physische Ausgabebereiche („Screens") –
    /// frei platzierbar (Teile eines Displays, mehrere Displays, mehrere
    /// Screens pro Display), mit Drehung und Testbild.
    pub screens: ScreenManager,
    /// Output Routes ("Video -> Output Routing"): logische Ausgaenge
    /// mit eigener Aufloesung auf Displays oder Blackmagic-Geraeten.
    pub routes: RouteManager,
    /// Offen gehaltene Stage-Vorschau-Fenster („Stage Window").
    pub stage_windows: HashSet<String>,
    /// Von Hand (× im Fenster) geschlossene Device-Ausgaben (bis zum naechsten
    /// Moduswechsel; Display-ID).
    pub(super) closed_device_outputs:
        std::sync::Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
    /// Erkannte Displays (für Screen-Mapping in der UI).
    pub displays: Vec<display_info::DisplayInfo>,
    /// Stage-Editor (eigenes Fenster): Stage-ID, oder `None` = zu.
    pub stage_editor_open: Option<Uuid>,
    /// Offenes Timeline-Fenster (Gruppen-ID).
    pub timeline_window: Option<Uuid>,
    /// Stand beim letzten Speichern/Öffnen (ohne Laufzeit-Zustand).
    saved_snapshot: Option<String>,
    /// Nachfrage „Änderungen speichern?“ beim Schließen offen.
    close_prompt: bool,
    /// Schließen ist bestätigt (gespeichert oder verworfen).
    close_confirmed: bool,
    /// Sichtbare Bereiche je Modus (Edit/Show), in der Show gespeichert.
    layouts: crate::core::ModeLayouts,
    /// Multi-Output-Assistent („New Stage → Multi-Output Stage…“).
    pub multi_output_wizard: Option<MultiOutputWizard>,
    /// Optionaler Auto-Demo-Modus (automatische GO-Abfolge für Screen-Tests).
    autodemo: Option<AutodemoState>,
    /// Remote-Server (Web-Remote + Companion), falls aktiviert.
    remote: Option<RemoteServers>,
    /// Laufender Ctrl-Klick, der als Rechtsklick gilt (macOS).
    ctrl_click_active: bool,
    /// Zuletzt an die Web-Remote gesendete Show (nur bei Änderung neu senden).
    last_workspace_json: String,
    /// Aktuelle Video-Ausgabe.
    pub output_mode: OutputMode,
    /// In der Show gespeicherte Video-Ausgabe (vom Operator gewählt). Kann
    /// von `output_mode` abweichen, wenn beim Start nur ein Display da ist.
    show_output_mode: Option<OutputMode>,
    /// Esc im Vollbild-Ausgabefenster: Panic für die App anfordern (das
    /// Fenster hat eigenen Tastaturfokus, die Hotkeys der App sehen es nicht).
    pub(super) output_panic_requests: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// DMX-Fernsteuerung (mit der Show gespeichert).
    pub dmx_remote: crate::core::DmxRemoteConfig,
    /// Laufender DMX-Empfang (passend zu `dmx_remote`).
    dmx_input: Option<crate::remote::dmx_in::DmxInput>,
    /// Wertet die DMX-Pakete aus (Flanken, erstes Paket).
    pub(super) dmx_mapper: crate::core::DmxMapper,
    /// Letztes DMX-Paket: Absender + Zeit (Anzeige „empfängt").
    pub(super) dmx_last_packet: Option<(std::net::SocketAddr, Instant)>,
    /// Fehler beim Start des DMX-Empfangs (z. B. Port belegt) samt der
    /// Einstellung, mit der er auftrat (erst nach einer Änderung neu versuchen).
    pub(super) dmx_error: Option<(String, (crate::core::DmxProtocol, u16))>,
    /// ⇧Esc im Vollbild-Ausgabefenster: Vollbild verlassen.
    pub(super) output_leave_requests: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Zuletzt empfangener externer Timecode + Empfangszeit (Remote-Status).
    last_timecode: Option<(crate::core::Timecode, Instant)>,
    /// Quelle des zuletzt empfangenen Timecodes (Anzeige im Footer).
    pub(super) last_timecode_source: Option<crate::engine::timecode_hw::TimecodeSource>,
    /// Zuletzt empfangener externer Timecode (LTC/MTC/OSC) – für „Follow
    /// generator" (der Generator springt nur ein, wenn extern nichts kommt).
    last_external_timecode: Option<Instant>,
    /// Timecode-Einstellungen (mit der Show gespeichert).
    pub timecode: crate::core::TimecodeConfig,
    /// Uhr des Timecode-Generators (geteilt mit den Ausgängen).
    pub(super) tc_clock: crate::engine::timecode_hw::SharedClock,
    /// Laufende Timecode-Ausgänge + die Einstellung, mit der sie liefen.
    tc_outputs: Option<(crate::engine::timecode_hw::TimecodeOutputs, String)>,
    /// Laufender Timecode-Eingang + Einstellung; Fehler beim Öffnen.
    tc_inputs: Option<(Option<crate::engine::timecode_hw::TimecodeInputs>, String)>,
    pub(super) tc_input_error: Option<String>,
    /// Zuletzt an die Cues weitergegebener Generator-Frame (Follow generator).
    last_generator_frame: Option<u64>,
    /// Von Hand geschlossene Vorschau-Fenster (bis zum nächsten Moduswechsel).
    pub(super) closed_previews: std::sync::Arc<std::sync::Mutex<HashSet<Uuid>>>,
    /// macOS-Menüleiste; `None` = egui-Menüleiste (auch in Headless-Tests).
    #[cfg(target_os = "macos")]
    pub(super) native_menu: Option<super::native_menu::NativeMenu>,
    /// Aktives Audio-Ausgabegerät (`None` = System-Standard).
    audio_output: Option<String>,
    /// Zuordnung der Audio-Kanäle zu Geräte-Ausgängen.
    pub audio_patch: crate::core::AudioPatch,
    /// Ausblendzeit von Panic (0 = sofort stoppen), wird mit der Show gespeichert.
    pub panic_duration: Duration,
    /// Solange gesetzt, blendet Panic gerade aus.
    panic_deadline: Option<std::time::Instant>,
    /// Eigene Fade-IDs von Panic; ihre Engine-Events betreffen keinen Cue.
    panic_fade_ids: std::collections::HashSet<Uuid>,
    /// S (Panic Selected): ausblendende Cues und wann sie stoppen.
    selected_panic: Option<(Vec<Uuid>, std::time::Instant)>,
    /// V (Preview): als Vorschau gestartete Cues – lösen keine Ketten aus.
    previewing: HashSet<Uuid>,
    /// ⌘T (Load to Time): Startposition je Cue bis zu seinem Start.
    load_to: HashMap<Uuid, Duration>,
    /// Offener Eingabe-Dialog (⌘R, ⌘J, ⇧⌘J, ⌘T).
    pub quick_dialog: Option<QuickDialog>,
    /// Inspector-Feld, das beim nächsten Zeichnen den Fokus bekommt (O, T).
    pub inspector_focus: Option<InspectorFocus>,
    /// Cues, die die Engine als geladen gemeldet hat.
    loaded_cues: std::collections::HashSet<Uuid>,
    /// Geräteliste der Audio-Seite; `None` = beim nächsten Öffnen neu abfragen.
    pub(super) audio_devices: Option<AudioDeviceList>,
    /// Remote-Konfiguration aus der Umgebung (Anzeige in den Settings).
    pub(super) remote_config: RemoteConfig,
    /// Seit dem letzten Push relevante Änderung → Remote-Status broadcasten.
    remote_dirty: bool,
    /// Update-Zustand (Block U4) + Kanäle der Hintergrund-Threads.
    pub update_state: super::update_ui::UpdateUiState,
    pub update_rx: Option<crossbeam_channel::Receiver<super::update_ui::UpdateCheckResult>>,
    pub update_dl_rx: Option<crossbeam_channel::Receiver<Result<std::path::PathBuf, String>>>,
    /// Auto-Update-Check beim Start schon gelaufen (einmalig pro Sitzung).
    auto_update_checked: bool,
    /// Zeitpunkt des letzten Remote-Status-Push (sonst periodisch 1×/s).
    last_status_push: Instant,
    /// Broken-Cue-Cache (inkl. Gruppen-Kinder für das ✕ in der Cue-Liste;
    /// der Footer zählt nur Top-Level-Cues) – siehe
    /// [`problems::cue_problems`](super::problems::cue_problems).
    problems: Vec<BrokenCue>,
    /// Zeitpunkt der letzten Broken-Neuberechnung (`None` = noch nie;
    /// Neuberechnung max. alle 2 s, nicht jeden Frame das Dateisystem).
    problems_at: Option<Instant>,
    /// Waveform-Peaks pro Datei (Cache für die Inspector-Vorschau).
    pub waveforms: WaveformCache,
}

/// Assistent für eine Multi-Output-Stage: Raster (Zeilen × Spalten) aus
/// Projektoren, Auflösung je Projektor und Überlappung (getrennt horizontal /
/// vertikal, Pixel).
#[derive(Debug, Clone, PartialEq)]
pub struct MultiOutputWizard {
    /// Spalten (Projektoren nebeneinander).
    pub cols: u32,
    /// Zeilen (Projektoren untereinander).
    pub rows: u32,
    /// Auflösung je Projektor (Pixel).
    pub width: u32,
    /// Höhe je Projektor (Pixel).
    pub height: u32,
    /// Horizontale Überlappung benachbarter Projektoren (Pixel).
    pub overlap_x: u32,
    /// Vertikale Überlappung benachbarter Projektoren (Pixel).
    pub overlap_y: u32,
}

impl Default for MultiOutputWizard {
    fn default() -> Self {
        Self {
            cols: 2,
            rows: 1,
            width: 1920,
            height: 1080,
            overlap_x: 200,
            overlap_y: 200,
        }
    }
}

/// Zustand des optionalen Auto-Demo-Modus (für automatische Screen-Tests).
struct AutodemoState {
    /// Zeitpunkt des nächsten GO.
    next_go: Instant,
    /// Anzahl bereits ausgelöster GOs.
    count: u32,
}

/// Ein kaputter Cue (Eintrag des Broken-Cache, docs/TODO-offen.md Phase 2).
#[derive(Debug, Clone)]
struct BrokenCue {
    /// Cart-Index.
    cart: usize,
    /// Index in der Liste (bei Gruppen-Kindern: Index der Gruppe).
    index: usize,
    /// Cue-ID.
    id: Uuid,
    /// `true` = Gruppen-Kind (nur Top-Level-Cues zählen für den Footer).
    child: bool,
    /// Broken-Gründe (Tooltip des ✕ in der Cue-Liste).
    problems: Vec<String>,
}

/// Status-Werte, die als „laufend" gelten (für den Remote-Status).
fn is_running_status(status: CueStatus) -> bool {
    matches!(
        status,
        CueStatus::PreWait | CueStatus::Playing | CueStatus::Paused | CueStatus::PostWait
    )
}

/// Repaint-Intervall des Workspaces: Während Cues laufen ~60 fps (16 ms),
/// damit Video-/HTML5-Animationen flüssig sind (Offscreen-Rendering wie in
/// OBS Studio); im Leerlauf reicht die 500-ms-Uhr. Engine-Events lösen
/// zusätzlich ein sofortiges Repaint aus (siehe `update`).
pub fn live_repaint_delay(any_running: bool) -> Duration {
    if any_running {
        Duration::from_millis(16)
    } else {
        Duration::from_millis(500)
    }
}

/// Wohin Stages ausgegeben werden (Definition im Core, weil sie mit der
/// Show gespeichert wird).
pub use crate::core::OutputMode;

/// Ausgabegeräte für die Audio-Seite der Workspace Settings.
pub(super) struct AudioDeviceList {
    pub(super) devices: Vec<crate::engine::audio_backend::OutputDevice>,
    pub(super) default_name: Option<String>,
}

/// Ergebnis des MIDI-Starts im Hintergrund-Thread.
type MidiStartResult = Result<
    (
        tokio::sync::mpsc::Receiver<RemoteCommand>,
        crate::remote::midi::MidiInputGuard,
    ),
    crate::remote::midi::MidiError,
>;

impl ShowApp {
    /// Erzeugt die App mit einer Demo-Show (Default-UI-Layout).
    pub fn new(engine: EngineHandle) -> Self {
        Self::new_inner(engine, None)
    }

    /// Erzeugt die App mit einer Demo-Show und lädt das persistierte
    /// UI-Layout aus dem `eframe::Storage` (fehlend/ungültig → Defaults).
    pub fn new_with_storage(engine: EngineHandle, storage: &dyn eframe::Storage) -> Self {
        Self::new_inner(engine, Some(storage))
    }

    /// Gemeinsamer Konstruktor (UI-Layout optional aus Storage laden).
    fn new_inner(engine: EngineHandle, storage: Option<&dyn eframe::Storage>) -> Self {
        let mut carts = CartManager::new();
        for cue in super::demo::demo_cues() {
            carts.active_mut().add(cue);
        }
        carts.select(None);
        let stages = StageManager::new();
        let autodemo = std::env::var_os("KUHPLAY_AUTODEMO")
            .is_some_and(|v| v == "1" || v == "true")
            .then(|| AutodemoState {
                next_go: Instant::now() + Duration::from_millis(1500),
                count: 0,
            });
        // Default-Screens: einer pro Display .
        let displays = stage_view::detect_displays();
        let screens = ScreenManager::from_displays(&displays);
        // UI-Layout aus Storage laden (fehlend/ungültig → Defaults).
        let ui = storage
            .and_then(|s| s.get_string(super::state::UI_STATE_STORAGE_KEY))
            .map(|json| super::state::UiState::from_json(&json))
            .unwrap_or_default();
        // Workspace-Templates aus Storage laden (fehlend/ungültig → leer).
        let workspace_templates = storage
            .and_then(|s| s.get_string(super::state::UI_TEMPLATES_STORAGE_KEY))
            .map(|json| super::state::templates_from_json(&json))
            .unwrap_or_default();
        let mut app = Self {
            carts,
            engine,
            engine_label: "real".to_string(),
            show_name: "Demo Show".to_string(),
            show_mode: false,
            audition_mode: false,
            ui,
            workspace_templates,
            template_name_buffer: String::new(),
            current_file: None,
            pending_go: false,
            last_error: None,
            text_field_ids: HashSet::new(),
            data_edits: HashMap::new(),
            text_field_ids_prev: HashSet::new(),
            text_field_active: false,
            clock_last_check: None,
            started_at: HashMap::new(),
            media_durations: HashMap::new(),
            holding: HashSet::new(),
            probed_durations: Default::default(),
            template_schemas: Default::default(),
            preload_sent: Vec::new(),
            preload_wanted: HashSet::new(),
            pinned_loads: HashSet::new(),
            properties_clipboard: None,
            banked: HashMap::new(),
            prewait_started: HashMap::new(),
            groups_fading_out: HashSet::new(),
            scrub_last: HashMap::new(),
            group_clocks: HashMap::new(),
            stages,
            screens,
            routes: RouteManager::new(),
            stage_windows: HashSet::new(),
            closed_device_outputs: Default::default(),
            displays,
            stage_editor_open: None,
            timeline_window: None,
            saved_snapshot: None,
            close_prompt: false,
            close_confirmed: false,
            layouts: Default::default(),
            multi_output_wizard: None,
            autodemo,
            remote: None,
            ctrl_click_active: false,
            last_workspace_json: String::new(),
            output_mode: OutputMode::Off,
            show_output_mode: None,
            output_panic_requests: Default::default(),
            output_leave_requests: Default::default(),
            dmx_remote: Default::default(),
            dmx_input: None,
            dmx_mapper: Default::default(),
            dmx_last_packet: None,
            dmx_error: None,
            last_timecode: None,
            last_timecode_source: None,
            last_external_timecode: None,
            timecode: Default::default(),
            tc_clock: std::sync::Arc::new(std::sync::Mutex::new(crate::core::TimecodeClock::new(
                crate::core::TimecodeConfig::default().gen_start,
            ))),
            tc_outputs: None,
            tc_inputs: None,
            tc_input_error: None,
            last_generator_frame: None,
            closed_previews: Default::default(),
            #[cfg(target_os = "macos")]
            native_menu: None,
            audio_output: None,
            audio_patch: crate::core::AudioPatch::default(),
            panic_duration: Duration::from_millis(crate::core::DEFAULT_PANIC_DURATION_MS),
            panic_deadline: None,
            panic_fade_ids: Default::default(),
            selected_panic: None,
            previewing: HashSet::new(),
            load_to: HashMap::new(),
            quick_dialog: None,
            inspector_focus: None,
            loaded_cues: Default::default(),
            audio_devices: None,
            remote_config: RemoteConfig::default(),
            remote_dirty: false,
            update_state: super::update_ui::UpdateUiState::Idle,
            update_rx: None,
            update_dl_rx: None,
            auto_update_checked: false,
            last_status_push: Instant::now(),
            problems: Vec::new(),
            problems_at: None,
            waveforms: WaveformCache::new(),
        };
        // Sichtbare Bereiche: beide Modi zunächst wie das gespeicherte Layout.
        app.layouts = crate::core::ModeLayouts::both(app.panel_layout());
        // Alle Stages beim Start an die Engine melden (Stage-Konfiguration).
        for stage in app.stages.stages().to_vec() {
            app.configure_stage(stage);
        }
        // Auto-Demo: Stage 1 dem ersten Screen zuordnen (Vollbild-Ausgabe auf
        // dem ersten Display), Stage-Vorschau-Fenster öffnen und optional das
        // Testbild aktivieren (KUHPLAY_AUTOTESTPATTERN=1 – zum Screen-Setup).
        if app.autodemo.is_some() {
            app.stage_windows = app.stages.names().into_iter().collect();
            let autotest = std::env::var_os("KUHPLAY_AUTOTESTPATTERN")
                .is_some_and(|v| v == "1" || v == "true");
            if autotest {
                let first = app.routes.routes().first().map(|r| r.id);
                if let Some(route) = first.and_then(|id| app.routes.find_mut(id)) {
                    route.test_pattern = true;
                    app.configure_routes();
                }
            }
        }
        // Default-Video-Setup: pro Display eine Route ("Display n")
        // und Stages mit einer Region ueber die ganze Flaeche; Stage 1 bleibt
        // fuer die Demo-Cues bestehen und liegt auf dem ersten Display.
        app.setup_default_routes();
        // Remote-Server starten (Web-Remote + Companion, konfigurierbar via
        // Umgebungsvariablen – siehe RemoteConfig::from_env).
        app.remote_config = RemoteConfig::from_env();
        app.remote = RemoteServers::start(app.remote_config.clone());
        app.mark_saved();
        app
    }

    /// Zugriff auf den Cart-Manager (nur lesend).
    pub fn carts(&self) -> &CartManager {
        &self.carts
    }

    /// Zugriff auf den Cart-Manager (mutabel).
    pub fn carts_mut(&mut self) -> &mut CartManager {
        &mut self.carts
    }

    /// Zeichnet den kompletten Workspace (Panels + Fenster) in der
    /// verbindlichen Reihenfolge aus docs/UI.md §2:
    /// `menu_bar → masthead → footer → inspector → toolbox → sidebar →
    /// cue list`. Bei egui ist das zuerst hinzugefügte Bottom-Panel das
    /// UNTERSTE – deshalb Footer vor Inspector (Footer = unterste Zeile).
    ///
    /// Public, damit die headless GUI-Tests exakt dasselbe Layout rendern.
    pub fn draw_workspace(&mut self, ctx: &egui::Context) {
        use theme::{palette, size};

        // Neu gelesene Medienlängen auch ohne Mausbewegung anzeigen.
        ctx.request_repaint_after(Duration::from_millis(500));

        #[cfg(target_os = "macos")]
        let native_menu = self.native_menu.is_some();
        #[cfg(not(target_os = "macos"))]
        let native_menu = false;
        if !native_menu {
            egui::TopBottomPanel::top("menu_bar")
                .frame(
                    egui::Frame::none()
                        .fill(palette::BACKGROUND)
                        .inner_margin(egui::Margin::symmetric(6.0, 2.0)),
                )
                .show(ctx, |ui| {
                    menu_bar::draw(ui, self);
                });
        }
        if self.ui.masthead_visible {
            // Show-Mode sofort erkennbar: roter Rahmen um den Masthead.
            let mut masthead_frame =
                theme::panel_frame(size::SPACE_MEDIUM_LARGE, size::SPACE_MEDIUM_LARGE);
            if self.show_mode {
                masthead_frame = masthead_frame
                    .stroke(egui::Stroke::new(2.0_f32, palette::PANIC))
                    .fill(palette::SHOW_MODE_BG);
            }
            // F1.5: Masthead-Höhe per Drag am unteren Rand änderbar (persistiert).
            // Die Toolbar braucht ihre Zeile, auch mit einer alten gespeicherten Höhe.
            let masthead_min = if self.ui.toolbar_visible {
                size::MASTHEAD_HEIGHT
            } else {
                48.0
            };
            let masthead_height = self.ui.masthead_height.clamp(masthead_min, 320.0);
            let inner = egui::TopBottomPanel::top("masthead")
                .frame(masthead_frame)
                .exact_height(masthead_height)
                .resizable(true)
                .min_height(masthead_min)
                .max_height(320.0)
                .show(ctx, |ui| {
                    masthead::draw(ui, self);
                });
            // Tatsächliche Höhe persistieren (Drag des Panel-Rands).
            let h = inner.response.rect.height();
            if (h - self.ui.masthead_height).abs() > 0.5 {
                self.ui.masthead_height = h.clamp(48.0, 320.0);
            }
        }
        // Footer ZUERST unter den Bottom-Panels → unterste Zeile.
        let mut footer_frame = theme::panel_frame(size::SPACE_MEDIUM, 2.0);
        if self.show_mode {
            footer_frame = footer_frame.fill(palette::SHOW_MODE_BG);
        }
        egui::TopBottomPanel::bottom("footer")
            .frame(footer_frame)
            .exact_height(size::FOOTER_HEIGHT)
            .resizable(false)
            .show(ctx, |ui| {
                footer::draw(ui, self);
            });
        if self.ui.inspector_visible {
            egui::TopBottomPanel::bottom("inspector")
                .frame(theme::panel_frame(
                    size::SPACE_LARGE,
                    size::SPACE_MEDIUM_LARGE,
                ))
                .resizable(true)
                .min_height(120.0)
                .default_height(size::INSPECTOR_HEIGHT)
                .show(ctx, |ui| {
                    inspector::draw(ui, self);
                });
        }
        // Toolbox nach dem Inspector: Sie ist so hoch wie Cue-Liste und Sidebar.
        if self.ui.toolbox_visible {
            egui::SidePanel::left("toolbox")
                .frame(theme::panel_frame(size::SPACE_SMALL, size::SPACE_MEDIUM))
                .resizable(true)
                .default_width(size::TOOLBOX_WIDTH)
                .width_range(110.0..=220.0)
                .show(ctx, |ui| {
                    toolbox::draw(ui, self);
                });
        }
        if self.ui.sidebar_visible {
            egui::SidePanel::right("sidebar")
                .frame(theme::panel_frame(
                    size::SPACE_MEDIUM_LARGE,
                    size::SPACE_MEDIUM,
                ))
                .resizable(true)
                .default_width(size::SIDEBAR_WIDTH)
                .width_range(180.0..=420.0)
                .show(ctx, |ui| {
                    sidebar::draw(ui, self);
                });
        }

        // CentralPanel IMMER zuletzt (egui-Regel) – claimt den Restplatz.
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(palette::LIST_BG))
            .show(ctx, |ui| {
                // Find-Leiste über der Cue-Liste (docs/TODO-offen.md Phase 5, ⌘F).
                if self.ui.find.open {
                    cue_table::draw_find_bar(
                        ui,
                        self.carts.active_mut(),
                        &mut self.ui.find,
                        &mut self.text_field_ids,
                    );
                }
                // Anzeige-Metadaten (Broken-✕, Fortschrittsbalken,
                // Pre-Wait-Countdown) vor dem Zeichnen bauen (Phase 2).
                let row_meta = self.cue_row_meta();
                // Tabelle zeichnen; strukturelle Aktionen (Löschen,
                // Duplizieren, Gruppieren, Drag & Drop) werden NACH dem
                // Rendern ausgeführt (docs/TODO-offen.md Phase 3).
                let actions = cue_table::draw(
                    ui,
                    self.carts.active_mut(),
                    !self.show_mode,
                    &row_meta,
                    &mut self.ui.cue_columns,
                    &self.ui.find,
                );
                for id in &actions.delete {
                    // Löschen stoppt laufende Cues vorher (Engine `Stop`).
                    self.delete_cue_by_id(*id);
                }
                if let Some((ids, target, place)) = &actions.move_cues {
                    self.carts.active_mut().move_ids_to(ids, *target, *place);
                }
                if !actions.duplicate.is_empty() {
                    self.duplicate_cues(&actions.duplicate);
                }
                if !actions.group.is_empty() {
                    self.group_cues(&actions.group);
                }
                if let Some((ids, armed)) = &actions.arm {
                    self.set_cues_armed(ids, *armed);
                }
                if let Some((ids, color)) = &actions.color {
                    self.set_cues_color(ids, *color);
                }
            });

        // About-Fenster (echtes OS-Fenster, in Headless-Tests Overlay-Fallback).
        if self.ui.about_open {
            let mut open = true;
            super::viewport_window::draw(
                ctx,
                &super::viewport_window::WindowSpec::new(
                    "kuhplay-about",
                    "About KuhPlay",
                    [440.0, 470.0],
                    [380.0, 400.0],
                )
                .resizable(false)
                .show_mode_badge(self.show_mode),
                &mut open,
                self,
                |_ctx, ui, app| {
                    if super::about::draw(ui) {
                        app.ui.about_open = false;
                    }
                },
            );
            if !open {
                self.ui.about_open = false;
            }
        }

        // „Keyboard Shortcuts"-Fenster (Help-Menü, docs/TODO-offen.md Phase 5):
        // rendert dieselbe zentrale Tabelle wie Menüs und Hotkeys.
        shortcuts::draw_window(ctx, &mut self.ui.shortcuts_open);
        draw_quick_dialog(ctx, self);

        // „File Target Search" (Tools-Menü, Workflow-Tool).
        target_search::draw(ctx, self);

        // „Workspace Status" (Tools-Menü, Status-Übersicht).
        status_window::draw(ctx, self);

        // Audition-Fenster (Workspace-Menü).
        audition_window::draw(ctx, self);

        stage_view::draw_stage_previews(self, ctx);

        // Workspace-Settings-Fenster (Workspace → Workspace Settings;
        // Screens/Stages auf der Seite „Video").
        super::workspace_settings::draw(ctx, self);
        // Stage-Editor, Route-Editor und Multi-Output-Assistent (Video).
        super::stage_editor::draw(ctx, self);
        super::inspector::draw_timeline_window(ctx, self);
        super::workspace_settings::draw_multi_output_wizard(ctx, self);
    }

    /// Aktualisiert den gecachten Hotkey-Gate-Wert „Textfeld fokussiert"
    /// (am Ende von `update` aufgerufen, nach dem Rendern der Panels).
    /// Public für headless GUI-Tests.
    pub fn refresh_text_field_gate(&mut self, ctx: &egui::Context) {
        self.text_field_active = self.text_field_focused(ctx);
    }
}

/// macOS: Ctrl-Klick ist dort ein Rechtsklick, egui kennt das aber nicht. Wandelt
/// den Klick um. `active` merkt sich das Drücken, denn beim Loslassen kann Ctrl
/// schon wieder gelöst sein.
pub fn ctrl_click_to_secondary(events: &mut [egui::Event], active: &mut bool) {
    for event in events {
        if let egui::Event::PointerButton {
            button,
            pressed,
            modifiers,
            ..
        } = event
        {
            if *button != egui::PointerButton::Primary {
                continue;
            }
            if *pressed {
                *active = modifiers.ctrl;
            }
            if *active {
                *button = egui::PointerButton::Secondary;
            }
            if !*pressed {
                *active = false;
            }
        }
    }
}

impl eframe::App for ShowApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if cfg!(target_os = "macos") {
            ctrl_click_to_secondary(&mut raw_input.events, &mut self.ctrl_click_active);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Block U4: Update-Check (Auto-Check einmalig, dann manuelle Checks).
        self.poll_update_results();
        self.poll_update_download();
        if !self.auto_update_checked {
            self.auto_update_checked = true;
            if self.ui.auto_check_updates {
                self.start_update_check();
            }
        }
        if self.ui.update_dialog_open
            || matches!(
                self.update_state,
                super::update_ui::UpdateUiState::Available(_)
                    | super::update_ui::UpdateUiState::Failed(_)
                    | super::update_ui::UpdateUiState::Downloading
                    | super::update_ui::UpdateUiState::ReadyToInstall(_)
            )
        {
            self.ui.update_dialog_open = true;
            self.draw_update_window(ctx);
        }
        // Theme wird einmalig in `main` (CreationContext) gesetzt – nicht
        // jeden Frame (docs/TODO-offen.md Phase 0b).
        self.swap_text_field_registry();
        // Engine-Events sofort sichtbar machen – im 500-ms-Leerlauf-Takt
        // würde ein Statuswechsel sonst bis zu 500 ms verzögert erscheinen.
        if self.poll_engine_events() {
            ctx.request_repaint();
        }
        self.fire_clock_triggers();
        self.flush_data_edits();
        self.sync_group_clocks();
        self.fade_out_ending_groups();
        self.update_preloads();
        self.poll_remote_commands();
        self.poll_dmx_remote(ctx);
        self.poll_timecode(ctx);
        self.handle_hotkeys(ctx);

        // Datei-Drop aus dem Finder (docs/TODO-offen.md Phase 6): Audio-/Video-/
        // Bild-Dateien legen passende Cues im aktiven Cart an.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            let target_id = cue_table::file_drop_target_id();
            let target: Option<(Uuid, DropPlace)> = ctx.data(|d| d.get_temp(target_id));
            ctx.data_mut(|d| d.remove::<(Uuid, DropPlace)>(target_id));
            self.add_cues_from_files(&dropped, target);
        }

        #[cfg(target_os = "macos")]
        self.poll_native_menu(ctx);
        self.draw_workspace(ctx);

        // Stage-Vorschau-Fenster („Stage Window") und Vollbild-Screen-
        // Ausgaben (borderless auf dem zugeordneten Display).
        stage_view::draw_stage_windows(self, ctx);
        stage_view::draw_device_outputs(self, ctx);

        // Optionaler Auto-Demo-Modus: automatische GO-Abfolge für Screen-Tests.
        if let Some(demo) = &mut self.autodemo {
            if demo.count < 4 && Instant::now() >= demo.next_go {
                demo.count += 1;
                demo.next_go = Instant::now() + Duration::from_secs(3);
                self.pending_go = true;
            }
        }

        self.flush_pending_go();
        self.handle_close_request(ctx);

        // Hotkey-Gate für das nächste Frame aktualisieren (nach den Panels,
        // damit Klicks des aktuellen Frames berücksichtigt sind).
        self.refresh_text_field_gate(ctx);

        self.pump_remote();

        // Repaint für Live-Updates (Timecode, elapsed-Anzeige): Läuft ein
        // Cue, eng mit ~60 fps takten (flüssige Animationen wie in OBS
        // Studio), im Leerlauf reicht die 500-ms-Uhr.
        ctx.request_repaint_after(live_repaint_delay(self.any_cue_running()));
    }

    /// Persistiert das UI-Layout (Panel-Sichtbarkeit, Tabs, Fenster) beim
    /// Beenden (Workspace bleibt über Neustarts erhalten).
    /// egui-eigenen Zustand nicht speichern: Beim Wiederherstellen ging die
    /// Icon-Schrift verloren (Absturz „phosphor is not bound to any fonts").
    /// Layout & Co. speichert KuhPlay selbst (`save_ui_state`).
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.save_ui_state(storage);
        self.save_ui_templates(storage);
        self.save_last_show(storage);
    }
}

/// Tipp-Pause, nach der geänderte Startdaten live an laufende HTML-Cues gehen.
pub const DATA_EDIT_SETTLE: Duration = Duration::from_millis(800);
