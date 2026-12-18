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

mod qlab_actions;
pub use qlab_actions::{draw_quick_dialog, InspectorFocus, QuickDialog, QuickDialogKind};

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

/// Gestartete Remote-Server (Web-Remote HTTP/WS + Companion TCP).
///
/// Hält den tokio-Runtime, auf dem die Server laufen (muss leben, solange
/// die App läuft), plus die Kanäle: eingehende Commands (pro Server) und
/// ausgehende Event-Broadcasts (pro Server, da beide eigene
/// `broadcast::Sender` besitzen).
pub struct RemoteServers {
    /// tokio-Runtime der Server (Worker-Threads laufen hier).
    _runtime: tokio::runtime::Runtime,
    /// Commands vom Web-Remote (HTTP/WS).
    web_auth: crate::remote::web::WebAuth,
    web_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Commands von Companion (TCP).
    companion_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Commands von OSC (UDP).
    osc_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Commands von MIDI (Controller-Input).
    /// Laufender MIDI-Start im Hintergrund (`None`: fertig oder deaktiviert).
    midi_start: Option<std::sync::mpsc::Receiver<MidiStartResult>>,
    midi_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Hält die MIDI-Verbindung offen (Drop = disconnect).
    _midi_guard: Option<crate::remote::midi::MidiInputGuard>,
    /// CoreMIDI hat den Client abgelehnt (nur ein Neustart hilft).
    midi_init_failed: bool,
    /// Event-Broadcast an Web-Remote-Clients.
    web_events: Option<tokio::sync::broadcast::Sender<RemoteEvent>>,
    /// Event-Broadcast an Companion-Clients.
    companion_events: Option<tokio::sync::broadcast::Sender<RemoteEvent>>,
    /// Event-Broadcast an OSC-Out.
    osc_events: Option<tokio::sync::broadcast::Sender<RemoteEvent>>,
}

/// Prüft einen Show-Pfad aus der Remote: nur `.kuhplay`-Dateien, damit sich über
/// den Browser keine beliebigen Dateien lesen oder überschreiben lassen.
fn remote_show_path(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path.trim());
    if path.extension().and_then(|e| e.to_str()) == Some("kuhplay") && path.is_absolute() {
        Ok(path)
    } else {
        Err("Use a full path ending in .kuhplay.".to_string())
    }
}

/// Überträgt die Felder aus `changes` (JSON-Objekt) auf eine Kopie von `value`.
/// Felder in `protected` bleiben unverändert.
fn merge_json<T: serde::Serialize + serde::de::DeserializeOwned>(
    value: &T,
    changes: serde_json::Value,
    protected: &[&str],
) -> Result<T, String> {
    let serde_json::Value::Object(changes) = changes else {
        return Err("Changes must be a JSON object.".to_string());
    };
    let mut merged = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let object = merged.as_object_mut().ok_or("Not a JSON object.")?;
    for (key, change) in changes {
        if !protected.contains(&key.as_str()) {
            object.insert(key, change);
        }
    }
    serde_json::from_value(merged).map_err(|e| format!("Invalid value: {e}"))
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

impl RemoteServers {
    /// Startet die aktivierten Remote-Server. `None`, wenn deaktiviert oder
    /// der Runtime nicht gebaut werden konnte (App läuft dann ohne Remote).
    fn start(config: RemoteConfig) -> Option<Self> {
        if !config.web_enabled
            && !config.companion_enabled
            && !config.osc_enabled
            && !config.midi_enabled
        {
            return None;
        }
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .thread_name("kuhplay-remote")
            .worker_threads(2)
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                tracing::error!(%e, "remote runtime konnte nicht erstellt werden");
                return None;
            }
        };
        // tokio::spawn in den Server-Startern braucht einen Runtime-Kontext.
        let _guard = runtime.enter();
        let web_auth = crate::remote::web::WebAuth::new(config.web_pin.clone());
        let (web_commands, web_events) = if config.web_enabled {
            let (rx, tx) =
                crate::remote::web::start_web_remote_with_auth(config.web_port, web_auth.clone());
            (Some(rx), Some(tx))
        } else {
            (None, None)
        };
        let (companion_commands, companion_events) = if config.companion_enabled {
            let (rx, tx) = crate::remote::companion::start_companion_server(config.companion_port);
            (Some(rx), Some(tx))
        } else {
            (None, None)
        };
        let (osc_commands, osc_events) = if config.osc_enabled {
            let (rx, tx) = crate::remote::osc::start_osc_server(
                config.osc_port,
                config.osc_out.clone(),
                &config.osc_prefix,
            );
            (Some(rx), Some(tx))
        } else {
            (None, None)
        };
        // MIDI läuft callback-basiert (kein Server, kein Runtime nötig);
        // Fehler (z. B. kein Device) sind nicht fatal – App läuft ohne MIDI.
        // MIDI im Hintergrund starten: CoreMIDI braucht fürs Anlegen des
        // Clients teils mehrere Sekunden, das darf den App-Start nicht aufhalten.
        // Das Ergebnis holt `poll_midi_start` ab.
        let midi_start = config.midi_enabled.then(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            let (device, map) = (config.midi_device.clone(), config.midi_map);
            std::thread::spawn(move || {
                let result = crate::remote::midi::start_midi_input(device.as_deref(), &map);
                // Empfänger weg (App zu): Ergebnis wird nicht mehr gebraucht.
                let _ = tx.send(result);
            });
            rx
        });
        tracing::info!(
            web = config.web_enabled,
            web_port = config.web_port,
            companion = config.companion_enabled,
            companion_port = config.companion_port,
            osc = config.osc_enabled,
            osc_port = config.osc_port,
            midi = config.midi_enabled,
            "remote server gestartet"
        );
        Some(Self {
            _runtime: runtime,
            web_auth,
            web_commands,
            companion_commands,
            osc_commands,
            midi_start,
            midi_commands: None,
            _midi_guard: None,
            midi_init_failed: false,
            web_events,
            companion_events,
            osc_events,
        })
    }
}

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
                if let Some(route) = app.routes.routes().first().cloned() {
                    app.routes.find_mut(route.id).unwrap().test_pattern = true;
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

    // ------------------------------------------------------------------
    // Stages & Screens (Stage → Screen, Hard Edge, Area of Interest)
    // ------------------------------------------------------------------

    /// Übernimmt eine Stage-Änderung: im Manager speichern und an die
    /// Engine melden (`ConfigureStage`).
    pub fn configure_stage(&mut self, stage: Stage) {
        let name = stage.name.clone();
        if let Some(existing) = self.stages.find_mut(&name) {
            *existing = stage;
        } else {
            self.stages.add(stage);
        }
        if let Some(found) = self.stages.find(&name) {
            let _ = self.engine.send(EngineCommand::ConfigureStage {
                stage: found.clone(),
            });
        }
    }

    /// Baut das Default-Video-Setup einer neuen Show: pro Display
    /// eine Route ("Display n", Aufloesung in echten Pixeln) und pro
    /// weiterem Display eine Stage in dessen Pixelgroesse mit einer Region
    /// ueber die ganze Flaeche. Stage 1 bleibt fuer die Demo-Cues bestehen
    /// und liegt mit einer Full-Canvas-Region auf dem ersten Display.
    pub fn setup_default_routes(&mut self) {
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        self.routes = default_routes_for_displays(&displays);
        let route_ids = self.routes.ids();
        let Some(first) = route_ids.first().copied() else {
            return;
        };
        if let Some(stage) = self.stages.find_mut("Stage 1") {
            let (w, h) = (
                stage.geometry.width.max(1.0),
                stage.geometry.height.max(1.0),
            );
            let mut region = Region::full_stage(w, h);
            region.route = Some(first);
            stage.regions = vec![region];
        }
        for (i, id) in route_ids.iter().enumerate().skip(1) {
            let Some(route) = self.routes.find(*id) else {
                continue;
            };
            let (w, h) = (route.width as f32, route.height as f32);
            let mut stage = Stage::new(format!("Stage {}", i + 1), StageGeometry::new(w, h));
            let mut region = Region::full_stage(w, h);
            region.route = Some(*id);
            stage.regions = vec![region];
            self.stages.add(stage);
        }
        self.resolve_device_refs();
        // Stages mit den neuen Regionen erneut an die Engine melden: Die
        // Startupschleife in new() laeuft VOR dieser Methode, die Engine
        // kennt die Regionen sonst nicht (Route-Bild bliebe schwarz).
        for stage in self.stages.stages().to_vec() {
            self.configure_stage(stage);
        }
        self.configure_routes();
        self.fit_regions_to_aspect();
    }

    /// Eine Region behält das Seitenverhältnis ihres Ausschnitts: Passt es auf dem
    /// Display nicht, wird die Größe korrigiert statt das Bild zu verzerren.
    pub fn fit_regions_to_aspect(&mut self) {
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        let mut changed = false;
        for stage in self.stages.stages() {
            for region in &stage.regions {
                let Some(route) = region.route.and_then(|id| self.routes.find_mut(id)) else {
                    continue;
                };
                let Some(crate::core::DeviceRef::Display { id, .. }) = &route.device else {
                    continue;
                };
                let Some(display) = displays.iter().find(|d| d.id == *id) else {
                    continue;
                };
                let device = display.pixel_size();
                let ratio = super::stage_editor::picture_ratio(region, route.rotation);
                if let Some(rect) =
                    super::stage_editor::corrected_area(route.device_area, ratio, device)
                {
                    super::stage_editor::set_placement(route, rect, device);
                    changed = true;
                }
            }
        }
        if changed {
            self.configure_routes();
        }
    }

    /// Stellt sicher, dass eine Stage existiert (Default 1920×1080) und
    /// meldet sie an die Engine. Rückgabe: `true` bei Neuanlage.
    pub fn ensure_stage(&mut self, name: &str) -> bool {
        let created = self.stages.ensure(name);
        if created {
            if let Some(found) = self.stages.find(name) {
                let _ = self.engine.send(EngineCommand::ConfigureStage {
                    stage: found.clone(),
                });
            }
        }
        created
    }

    /// Legt eine neue leere Stage an (1920×1080, ohne Regionen).
    pub fn add_empty_stage(&mut self) {
        let mut number = self.stages.len() + 1;
        while self.stages.find(&format!("Stage {number}")).is_some() {
            number += 1;
        }
        self.configure_stage(Stage::new(
            format!("Stage {number}"),
            StageGeometry::new(1920.0, 1080.0),
        ));
    }

    /// Legt eine Stage mit Ausgabe an: neue Route (ohne Device) und eine
    /// Region über die ganze Fläche („New Stage with Output“).
    pub fn add_stage_with_output(&mut self) {
        let mut number = self.stages.len() + 1;
        while self.stages.find(&format!("Stage {number}")).is_some() {
            number += 1;
        }
        let mut route_number = self.routes.len() + 1;
        while self
            .routes
            .find_by_name(&format!("Route {route_number}"))
            .is_some()
        {
            route_number += 1;
        }
        let route = OutputRoute::new(format!("Route {route_number}"), 1920, 1080);
        let route_id = route.id;
        if self.routes.add(route).is_err() {
            return;
        }
        let mut stage = Stage::new(
            format!("Stage {number}"),
            StageGeometry::new(1920.0, 1080.0),
        );
        let mut region = Region::full_stage(1920.0, 1080.0);
        region.route = Some(route_id);
        stage.regions = vec![region];
        self.configure_stage(stage);
        self.configure_routes();
    }

    /// Multi-Output-Stage: `count` Routen (Projektoren) mit `width`×`height`,
    /// horizontal mit `overlap` Pixeln Überlappung; eine Stage, deren
    /// Regionen die Stage in Projektionsbreite aufteilen (Auto-Blend an).
    pub fn add_multi_output_stage(&mut self, wizard: &MultiOutputWizard) {
        let cols = wizard.cols.clamp(1, 6);
        let rows = wizard.rows.clamp(1, 6);
        let (w, h) = (wizard.width.clamp(1, 30000), wizard.height.clamp(1, 30000));
        let overlap_x = wizard.overlap_x.min(w.saturating_sub(1));
        let overlap_y = wizard.overlap_y.min(h.saturating_sub(1));
        let mut number = self.stages.len() + 1;
        while self.stages.find(&format!("Stage {number}")).is_some() {
            number += 1;
        }
        // Routen: „Route n“ (je Projektor, zeilenweise von links oben).
        let mut route_ids = Vec::new();
        for _ in 0..(cols * rows) {
            let mut route_number = self.routes.len() + 1;
            while self
                .routes
                .find_by_name(&format!("Route {route_number}"))
                .is_some()
            {
                route_number += 1;
            }
            let route = OutputRoute::new(format!("Route {route_number}"), w, h);
            let id = route.id;
            if self.routes.add(route).is_ok() {
                route_ids.push(id);
            }
        }
        // Stage: Raster-Gesamtgröße = cols·w − (cols−1)·overlap_x bzw. Zeilen.
        let stage_w = (cols as f32 * w as f32 - (cols as f32 - 1.0) * overlap_x as f32).max(1.0);
        let stage_h = (rows as f32 * h as f32 - (rows as f32 - 1.0) * overlap_y as f32).max(1.0);
        let mut stage = Stage::new(
            format!("Stage {number}"),
            StageGeometry::new(stage_w, stage_h),
        );
        // Regionen zeilenweise (row-major): oben links → rechts, dann nächste Zeile.
        for (index, id) in route_ids.iter().enumerate() {
            let col = (index as u32) % cols;
            let row = (index as u32) / cols;
            let x = col as f32 * (w as f32 - overlap_x as f32);
            let y = row as f32 * (h as f32 - overlap_y as f32);
            let mut region = Region::new(x, y, w as f32, h as f32);
            region.route = Some(*id);
            region.auto_blend = true;
            stage.regions.push(region);
        }
        self.configure_stage(stage);
        self.configure_routes();
    }

    /// Legt eine neue Route an (ohne Device). Rückgabe: ID.
    pub fn add_route(&mut self) -> Uuid {
        let mut route_number = self.routes.len() + 1;
        while self
            .routes
            .find_by_name(&format!("Route {route_number}"))
            .is_some()
        {
            route_number += 1;
        }
        let route = OutputRoute::new(format!("Route {route_number}"), 1920, 1080);
        let id = route.id;
        let _ = self.routes.add(route);
        self.configure_routes();
        id
    }

    /// Legt eine neue Route für ein Display an (Auflösung in echten
    /// Pixeln, Name „Display n“). Rückgabe: ID.
    pub fn add_route_for_display(&mut self, display: &DisplayRefInfo) -> Uuid {
        let (w, h) = display.pixel_size();
        let mut route = OutputRoute::new(display.name.clone(), w, h);
        route.device = Some(DeviceRef::Display {
            id: display.id,
            name: display.name.clone(),
            width: display.width,
            height: display.height,
        });
        let id = route.id;
        let _ = self.routes.add(route);
        self.configure_routes();
        id
    }

    /// Entfernt eine Route; Regionen, die sie nutzen, verlieren ihre
    /// Zuweisung ( betroffene Stages werden neu gemeldet).
    pub fn remove_route(&mut self, id: Uuid) {
        self.routes.remove(id);
        let mut affected: Vec<Stage> = Vec::new();
        for stage in self.stages.stages_mut() {
            let mut changed = false;
            for region in &mut stage.regions {
                if region.route == Some(id) {
                    region.route = None;
                    changed = true;
                }
            }
            if changed {
                affected.push(stage.clone());
            }
        }
        for stage in affected {
            self.configure_stage(stage);
        }
        self.configure_routes();
    }

    /// Meldet die Output Routes an die Engine (nach jeder Änderung an
    /// `self.routes` oder den Regionen einer Stage).
    pub fn configure_routes(&mut self) {
        let _ = self.engine.send(EngineCommand::ConfigureRoutes {
            routes: self.routes.clone(),
        });
    }

    /// Setzt die Farbe eines Ausgangs (Regionen in Editor und Test-Grid).
    pub fn set_route_color(&mut self, id: Uuid, color: [u8; 3]) {
        if let Some(route) = self.routes.find_mut(id) {
            route.color = color;
            self.configure_routes();
        }
    }

    /// Ordnet eine Stage einem Screen zu (`None` = nur In-App-Vorschau) und
    /// meldet die Änderung an die Engine (Legacy-Screen-Modell).
    pub fn assign_stage_to_screen(&mut self, stage_name: &str, screen: Option<Uuid>) {
        if let Some(stage) = self.stages.find_mut(stage_name) {
            stage.screen = screen;
            let stage = stage.clone();
            let _ = self.engine.send(EngineCommand::ConfigureStage { stage });
        }
    }

    /// Aktiviert/deaktiviert das Testbild eines Screens. Das Screen-Modell
    /// ist Legacy (Migration in Routen); das Route-Testbild haengt an der
    /// Route selbst (siehe `Self::configure_routes`).
    pub fn set_screen_test_pattern(&mut self, screen: Uuid, enabled: bool) {
        if let Some(s) = self.screens.find_mut(screen) {
            s.test_pattern = enabled;
        }
    }

    /// Schaltet das Testbild für **alle** Screens an/aus (LED-Wand-Setup).
    pub fn set_all_test_patterns(&mut self, enabled: bool) {
        let ids = self.screens.ids();
        for id in ids {
            self.set_screen_test_pattern(id, enabled);
        }
    }

    /// Benennt eine Stage um, auch in allen Cues. Leere oder vergebene Namen
    /// werden ignoriert.
    pub fn rename_stage(&mut self, old: &str, new: &str) {
        let new = new.trim();
        if new.is_empty() || self.stages.find(new).is_some() {
            return;
        }
        let Some(stage) = self.stages.find_mut(old) else {
            return;
        };
        stage.name = new.to_string();
        let stage = stage.clone();
        self.carts.rename_stage(old, new);
        if self.stage_windows.remove(old) {
            self.stage_windows.insert(new.to_string());
        }
        self.configure_stage(stage);
    }

    /// Löscht eine Stage, sofern kein Cue sie nutzt.
    pub fn remove_stage(&mut self, name: &str) -> bool {
        if self.carts.stage_in_use(name) {
            return false;
        }
        self.stage_windows.remove(name);
        self.stages.remove(name)
    }

    /// Beim App-Start: Stages ohne Screen auf den ersten Screen legen, damit
    /// GO ein Bild zeigt; mit nur einem Display Vorschau statt Vollbild, das
    /// Beim App-Start: Mit nur einem Display Vorschau statt Vollbild, das
    /// sonst die App selbst verdecken wuerde. Das Default-Routing (pro
    /// Display eine Route, Stage 1 mit Region auf dem ersten Display)
    /// liefert bereits ein Bild.
    ///
    /// Hat die Show eine Ausgabe gespeichert, gilt diese (Vollbild bleibt
    /// Vollbild) – nur ohne zweites Display wird aus Vollbild die Vorschau,
    /// gespeichert bleibt trotzdem „Displays".
    pub fn apply_startup_output(&mut self) {
        match self.show_output_mode {
            Some(mode) => self.apply_saved_output_mode(mode),
            None if self.displays.len() <= 1 => self.apply_output_mode(OutputMode::Preview),
            None => {}
        }
    }

    /// Gespeicherte Ausgabe übernehmen (Vollbild nur mit mehr als einem
    /// Display, sonst verdeckt es die App).
    fn apply_saved_output_mode(&mut self, mode: OutputMode) {
        let mode = if mode == OutputMode::Displays && self.displays.len() <= 1 {
            OutputMode::Preview
        } else {
            mode
        };
        self.apply_output_mode(mode);
    }

    /// In der Show gespeicherte Ausgabe (`None` = ältere Show ohne Angabe).
    pub fn saved_output_mode(&self) -> Option<OutputMode> {
        self.show_output_mode
    }

    /// Wechselt die Video-Ausgabe. „Displays" öffnet alle zugeordneten Stages
    /// Wechselt die Video-Ausgabe: `Displays` oeffnet randlose Fenster auf
    /// allen belegten Displays, `Preview` ein Vorschau-Fenster pro Stage.
    /// Ein Wechsel schliesst von Hand geschlossene Fenster wieder auf.
    /// Die Wahl wird mit der Show gespeichert.
    pub fn set_output_mode(&mut self, mode: OutputMode) {
        self.show_output_mode = Some(mode);
        self.apply_output_mode(mode);
    }

    /// Vollbild-Ausgabe verlassen (⇧Esc): zurück in die Vorschau-Fenster.
    /// Nur für diese Sitzung – die Show merkt sich weiter „Displays".
    pub fn close_fullscreen_output(&mut self) {
        if self.output_mode == OutputMode::Displays {
            self.apply_output_mode(OutputMode::Preview);
        }
    }

    /// Schaltet die Ausgabe um, ohne die gespeicherte Wahl zu ändern.
    fn apply_output_mode(&mut self, mode: OutputMode) {
        self.output_mode = mode;
        self.closed_previews.lock().unwrap().clear();
        self.closed_device_outputs.lock().unwrap().clear();
    }

    /// Liest die verfügbaren Displays neu ein und löst die Display-Referenzen
    /// der Routen auf (ID weg → per Name+Auflösung neu finden). Bleibt etwas
    /// „(missing)“, bleibt die UUID-Verknüpfung Region→Route stabil — das
    /// restliche Video-Patching verschiebt sich nicht.
    pub fn refresh_displays(&mut self) {
        self.displays = stage_view::detect_displays();
        self.resolve_device_refs();
    }

    /// Löst alle Display-Referenzen der Routen gegen die erkannten Displays
    /// auf (siehe []) und
    /// meldet geänderte Routen an die Engine.
    pub fn resolve_device_refs(&mut self) {
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        if self.routes.resolve_device_refs(&displays) > 0 {
            self.configure_routes();
        }
    }

    // ------------------------------------------------------------------
    // GO / Panic / Reset / Pause / Resume (Masthead + Sidebar)
    // ------------------------------------------------------------------

    /// GO: nächsten armed Cue des aktiven Carts triggern, inkl.
    /// Auto-Continue-Ketten („Cue Sequences").
    pub fn go_now(&mut self) {
        // Während Panic ausblendet, startet nichts Neues – sichtbar melden,
        // sonst wirkt das GO einfach kaputt.
        if self.panic_deadline.is_some() {
            self.last_error = Some("GO ignored: Panic is still fading out".to_string());
            return;
        }
        match self.carts.go_chained() {
            Some(outcome) => {
                let mut commands = outcome.commands;
                let cues = self.carts.active().cues();
                let Some(new_cue) = cues.get(outcome.index) else {
                    return;
                };
                let is_running = |c: &Cue| c.status.is_active() || self.holding.contains(&c.id);
                let is_picture = |c: &Cue| {
                    matches!(
                        c.cue_type,
                        CueType::Video
                            | CueType::SlideShow
                            | CueType::Image
                            | CueType::Html
                            | CueType::Text
                    )
                };
                let mut stops: Vec<Uuid> = Vec::new();
                // Kill-Switch: die anderen laufenden Cues derselben Ausgabe –
                // Bild-Cues auf derselben Stage bzw. die anderen Audio-Cues.
                let same_output = |c: &Cue| {
                    if is_picture(new_cue) {
                        is_picture(c) && c.stage == new_cue.stage
                    } else {
                        new_cue.cue_type == CueType::Audio && c.cue_type == CueType::Audio
                    }
                };
                if new_cue.kill_others {
                    stops.extend(
                        cues.iter()
                            .filter(|c| c.id != new_cue.id && is_running(c) && same_output(c))
                            .map(|c| c.id),
                    );
                }
                // „Vorherige Cues beenden": alle laufenden Cues vor dem neuen.
                if new_cue.stop_previous {
                    for cue in &cues[..outcome.index] {
                        if is_running(cue) && !stops.contains(&cue.id) {
                            stops.push(cue.id);
                        }
                    }
                }
                // Die alten gehen erst, wenn das neue Bild steht, sonst wird es schwarz.
                if !stops.is_empty() {
                    commands.push(EngineCommand::StopWhenVisible {
                        cue_id: new_cue.id,
                        wait_for_picture: matches!(
                            new_cue.cue_type,
                            CueType::Video | CueType::SlideShow | CueType::Image | CueType::Html
                        ) && new_cue.stage.is_some(),
                        stops,
                        fade: if new_cue.kill_others {
                            new_cue.kill_others_fade
                        } else {
                            Duration::ZERO
                        },
                    });
                }
                self.dispatch(commands);
            }
            None => {
                let list = self.carts.active();
                if !list.is_empty() {
                    // Ab dem Playhead ist nichts mehr startbar (Ende der Liste
                    // oder nur noch laufende Cues wie ein stehender Text-Cue):
                    // zurück an den Anfang, das nächste GO spielt den ersten Cue.
                    self.carts.set_cursor(0);
                } else {
                    tracing::warn!("GO: no armed cue in standby");
                    self.last_error =
                        Some("GO: no armed cue in Standby after the playhead".to_string());
                }
            }
        }
        self.remote_dirty = true;
    }

    /// Panic: blendet alles über [`Self::panic_duration`] aus und stoppt dann.
    /// Ein weiteres Panic während des Ausblendens stoppt sofort hart.
    pub fn panic(&mut self) {
        if self.panic_deadline.is_some() || self.panic_duration.is_zero() {
            self.panic_now();
            return;
        }
        let commands = self.panic_fade_commands();
        if commands.is_empty() {
            self.panic_now();
            return;
        }
        self.dispatch(commands);
        self.panic_deadline = Some(std::time::Instant::now() + self.panic_duration);
        self.remote_dirty = true;
    }

    /// Fade-Befehle für alle aktiven Cues aller Carts. Die Fades laufen unter
    /// eigenen IDs, damit ihr Ende keinen Cue-Status ändert.
    fn panic_fade_commands(&mut self) -> Vec<EngineCommand> {
        fn collect(cues: &[Cue], out: &mut Vec<(Uuid, CueType, f32)>) {
            for cue in cues {
                if cue.status.is_active() {
                    out.push((cue.id, cue.cue_type, cue.volume));
                }
                collect(&cue.children, out);
            }
        }
        let mut active = Vec::new();
        for index in 0..self.carts.cart_count() {
            collect(self.carts.cart(index).cues(), &mut active);
        }
        let active: Vec<(Uuid, CueType)> = active.into_iter().map(|(id, t, _)| (id, t)).collect();
        self.fade_out_commands(&active, true)
    }

    /// Fade-auf-0-Befehle (Lautstärke/Deckkraft je Typ) über die Panic-Zeit
    /// für `active`. Die Fades laufen unter eigenen IDs (`panic_fade_ids`;
    /// `clear` = vorherige vergessen), damit ihr Ende keinen Status ändert.
    fn fade_out_commands(&mut self, active: &[(Uuid, CueType)], clear: bool) -> Vec<EngineCommand> {
        use crate::core::{FadeCurve, FadeParam};
        if clear {
            self.panic_fade_ids.clear();
        }
        let mut commands = Vec::new();
        for &(id, cue_type) in active {
            let params: &[FadeParam] = match cue_type {
                CueType::Audio => &[FadeParam::Volume],
                CueType::Video => &[FadeParam::Volume, FadeParam::Opacity],
                CueType::SlideShow | CueType::Image | CueType::Html | CueType::Text => {
                    &[FadeParam::Opacity]
                }
                _ => &[],
            };
            // Panic: Fade auf 0 mit from=None (aktueller Wert, kein Sprung) –
            // Volume und Opacity in einem Kommando (AUFTRAG-fade §2.10).
            let fade_id = Uuid::new_v4();
            self.panic_fade_ids.insert(fade_id);
            let mut cmd = EngineCommand::Fade {
                cue_id: fade_id,
                target_cue: Some(id),
                from: None,
                volume: None,
                opacity: None,
                duration: self.panic_duration,
                curve: FadeCurve::Decibel,
                stop_when_done: false,
            };
            for param in params {
                match param {
                    FadeParam::Volume => {
                        if let EngineCommand::Fade {
                            volume: v, curve, ..
                        } = &mut cmd
                        {
                            *v = Some(0.0);
                            *curve = FadeCurve::Decibel;
                        }
                    }
                    FadeParam::Opacity => {
                        if let EngineCommand::Fade { opacity: o, .. } = &mut cmd {
                            *o = Some(0.0);
                        }
                    }
                    FadeParam::Rate => {}
                }
            }
            commands.push(cmd);
        }
        commands
    }

    /// Stoppt sofort hart alle Cues (zweites Panic, Ende des Ausblendens).
    pub fn panic_now(&mut self) {
        self.panic_deadline = None;
        self.dispatch(vec![EngineCommand::StopAll]);
        self.carts.stop_all_running_all();
        self.clear_timing();
        self.remote_dirty = true;
    }

    /// Reset: alle Cues stoppen + Playhead aller Carts an den Anfang
    /// (Sidebar: Reset wirkt workspace-weit).
    pub fn reset_all(&mut self) {
        self.panic_deadline = None;
        self.dispatch(vec![EngineCommand::StopAll]);
        self.carts.reset_all();
        self.clear_timing();
        self.remote_dirty = true;
    }

    /// Pause All: alle laufenden Cues pausieren (Sidebar).
    pub fn pause_all(&mut self) {
        let commands = self.carts.pause_all_running();
        self.dispatch(commands);
        self.remote_dirty = true;
    }

    /// Resume All: alle pausierten Cues fortsetzen (Sidebar).
    pub fn resume_all(&mut self) {
        let commands = self.carts.resume_all_running();
        self.dispatch(commands);
        self.remote_dirty = true;
    }

    // ------------------------------------------------------------------
    // Einzel-Cue-Steuerung (Sidebar „Active Cues")
    // ------------------------------------------------------------------

    /// Stoppt einen einzelnen laufenden Cue → Commands zurückgeben.
    pub fn stop_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        self.carts.stop_running(id)
    }

    /// „Eins weiter" in einer laufenden Gruppe → Commands zurückgeben.
    pub fn skip_in_group(&mut self, group_id: Uuid) -> Vec<EngineCommand> {
        self.carts.skip_in_group(group_id)
    }

    /// Pausiert einen einzelnen laufenden Cue → Commands zurückgeben.
    pub fn pause_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        self.carts.pause_running(id)
    }

    /// Setzt einen einzelnen pausierten Cue fort → Commands zurückgeben.
    pub fn resume_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        self.carts.resume_running(id)
    }

    // ------------------------------------------------------------------
    // Edit-Aktionen (Masthead-Toolbar, Menü, Kontextmenü)
    // ------------------------------------------------------------------

    /// Fügt einen Cue des Typs nach der Selektion ein,
    /// nummeriert ihn automatisch (höchste vorhandene Nummer + 1, nie
    /// doppelt) und selektiert ihn.
    pub fn add_cue(&mut self, cue_type: CueType) {
        let list = self.carts.active_mut();
        let at = list.selected_insert_index();
        let n = list.next_free_number();
        let mut cue = Cue::new(n.to_string(), format!("New Cue {n}"), cue_type);
        // Wait-Cue: sinnvolle Vorgabe-Dauer statt 0.
        if cue_type == CueType::Wait {
            cue.duration = std::time::Duration::from_secs(1);
        }
        // Fade-Cue: 3 s, dB-Kurve (docs/AUFTRAG-fade.md §2).
        if cue_type == CueType::Fade {
            cue.duration = std::time::Duration::from_secs(3);
            cue.fade_curve = crate::core::FadeCurve::Decibel;
        }
        // Text-Cue: leerer Text-Inhalt als Vorgabe (sonst „kaputt").
        if cue_type == CueType::Text {
            cue.text_content = Some(crate::core::TextContent::default());
        }
        // Network-Cue: leere Nachricht mit Platzhalter-Ziel als Vorgabe.
        if cue_type == CueType::Network {
            cue.network = Some(crate::core::NetworkMessage::default());
        }
        // MIDI-Cue: Note On C4 als Vorgabe.
        if cue_type == CueType::Midi {
            cue.midi = Some(crate::core::MidiMessage::default());
        }
        // Light-Cue: Universe 0, Kanal 1 auf 255 (Broadcast) als Vorgabe.
        if cue_type == CueType::Light {
            cue.light = Some(crate::core::LightMessage::default());
        }
        // Companion-Cue: localhost:8000, Seite 1, Button 0/0 press.
        if cue_type == CueType::Companion {
            cue.companion = Some(crate::core::CompanionTrigger::default());
        }
        // Timecode-Cue: Trigger 01:00:00:00 @ 25 fps als Vorgabe.
        if cue_type == CueType::Timecode {
            cue.tc_trigger = Some(crate::core::Timecode::from_hmsf(
                1,
                0,
                0,
                0,
                crate::core::Fps::Fps25,
            ));
        }
        // Script-Cue: Hallo-Welt-Vorgabe (sonst „kaputt" wegen leerem Script).
        if cue_type == CueType::Script {
            cue.script = "console.log(\"hello from kuhplay\");".to_string();
        }
        list.insert(at, cue);
        list.select(Some(at));
    }

    /// Legt aus einer Datei (Drag & Drop aus dem Finder, docs/TODO-offen.md Phase 6)
    /// einen passenden Cue an: Endung → Cue-Typ (siehe [`cue_type_for_file`]),
    /// Datei als Target, Dateiname als Cue-Name; neuer Cue wird selektiert.
    /// Im Show-Mode oder bei unbekannter Endung → `None`.
    /// Rückgabe: ID des neuen Cues. Public für headless GUI-Tests.
    /// Datei-Drop: legt je Datei einen Cue an der Drop-Position an (davor/
    /// dahinter bzw. in die Gruppe, wie beim Verschieben). Ohne Zeile unter
    /// dem Zeiger (macOS meldet beim Ziehen nicht immer die Position): hinter
    /// den ausgewählten Cue, sonst ans Ende. Mehrere Dateien bleiben in ihrer
    /// Reihenfolge zusammen. Rückgabe: IDs der neuen Cues.
    pub fn add_cues_from_files(
        &mut self,
        paths: &[PathBuf],
        target: Option<(Uuid, DropPlace)>,
    ) -> Vec<Uuid> {
        if self.show_mode {
            return Vec::new();
        }
        let list = self.carts.active();
        let mut at = target
            .filter(|(t, _)| list.find_cue(*t).is_some())
            .or_else(|| {
                list.primary_selection()
                    .filter(|id| list.find_cue(*id).is_some())
                    .map(|id| (id, DropPlace::After))
            });
        let mut added = Vec::new();
        for path in paths {
            let stage = self.stages.names().into_iter().next();
            let number = self.carts.active().next_free_number();
            let Some(cue) = cue_from_file(number, path, stage.as_deref()) else {
                continue;
            };
            let id = cue.id;
            self.carts.active_mut().insert_at(at, cue);
            // Die nächste Datei direkt dahinter (Reihenfolge bleibt).
            at = Some((id, DropPlace::After));
            added.push(id);
        }
        if let Some(last) = added.last() {
            self.carts.active_mut().select_id(Some(*last));
        }
        added
    }

    pub fn add_cue_from_file(&mut self, path: &Path) -> Option<Uuid> {
        if self.show_mode {
            return None;
        }
        let stage = self.stages.names().into_iter().next();
        let list = self.carts.active_mut();
        let cue = cue_from_file(list.next_free_number(), path, stage.as_deref())?;
        let at = list.cues().len();
        let id = cue.id;
        list.insert(at, cue);
        list.select(Some(at));
        Some(id)
    }

    /// Löscht den Cue an `index` (aktiver Cart) – ein laufender Cue wird
    /// vorher gestoppt (Engine `Stop`), sonst würde er nach dem Löschen
    /// weiterlaufen (gelöschte Cues werden mitgestoppt).
    pub fn delete_cue_at(&mut self, index: usize) {
        if let Some(cue) = self.carts.active().cues().get(index) {
            let id = cue.id;
            let commands = self.carts.stop_running(id);
            self.dispatch(commands);
        }
        let _ = self.carts.active_mut().remove(index);
    }

    /// Löscht einen Cue per ID (Top-Level oder Group-Kind, docs/TODO-offen.md Phase 3
    /// Item 7) – ein laufender Cue wird vorher gestoppt.
    pub fn delete_cue_by_id(&mut self, id: Uuid) {
        let commands = self.carts.stop_running(id);
        self.dispatch(commands);
        let _ = self.carts.active_mut().remove_by_id(id);
    }

    /// Löscht die primäre Selektion (stoppt sie vorher, siehe
    /// `delete_cue_by_id`; auch Group-Kind möglich).
    pub fn delete_selected(&mut self) {
        if let Some(id) = self.carts.active().primary_selection() {
            self.delete_cue_by_id(id);
        }
    }

    /// Dupliziert Cues per ID (Kontextmenü „Duplicate", Mehrfachauswahl).
    /// Rückgabe: IDs der Kopien.
    pub fn duplicate_cues(&mut self, ids: &[Uuid]) -> Vec<Uuid> {
        self.carts.active_mut().duplicate_ids(ids)
    }

    /// Zwischenablage für Cue-Properties gefüllt?
    pub fn has_properties_clipboard(&self) -> bool {
        self.properties_clipboard.is_some()
    }

    /// „Copy Cue Properties" (Edit-Menü): serialisiert die Properties des
    /// selektierten Cues (ohne ID/Nummer/Status/Kinder) in die Zwischenablage.
    pub fn copy_cue_properties(&mut self) {
        const PROTECTED: &[&str] = &[
            "id",
            "number",
            "status",
            "children",
            "parent_group",
            "group_iterations_done",
            "jump_done",
        ];
        if let Some(cue) = self.carts.selected() {
            if let Ok(mut json) = serde_json::to_value(cue) {
                if let Some(obj) = json.as_object_mut() {
                    for key in PROTECTED {
                        obj.remove(*key);
                    }
                }
                self.properties_clipboard = Some(json);
            }
        }
    }

    /// „Paste Cue Properties": Properties aus der Zwischenablage auf alle
    /// selektierten Cues mergen (ID/Nummer/Status bleiben).
    pub fn paste_cue_properties(&mut self) -> usize {
        let Some(props) = self.properties_clipboard.clone() else {
            return 0;
        };
        let ids = self.carts.active().selection().to_vec();
        let mut applied = 0;
        for id in ids {
            if self.remote_update_cue(id, props.clone()).is_ok() {
                applied += 1;
            }
        }
        applied
    }

    /// Gruppiert Cues per ID zu einem neuen Group-Cue (Kontextmenü
    /// „Group Cues"). Rückgabe: ID der neuen Gruppe.
    pub fn group_cues(&mut self, ids: &[Uuid]) -> Option<Uuid> {
        self.carts.active_mut().group_ids(ids)
    }

    /// Setzt den Armed-Zustand mehrerer Cues (Kontextmenü „Arm/Disarm",
    /// Mehrfachauswahl; auch Group-Kinder).
    pub fn set_cues_armed(&mut self, ids: &[Uuid], armed: bool) {
        let list = self.carts.active_mut();
        for id in ids {
            if let Some(cue) = list.find_cue_mut(*id) {
                cue.is_armed = armed;
            }
        }
    }

    /// Setzt die Anzeigefarbe mehrerer Cues (Kontextmenü „Set Color",
    /// Mehrfachauswahl; auch Group-Kinder).
    pub fn set_cues_color(&mut self, ids: &[Uuid], color: Option<[u8; 3]>) {
        let list = self.carts.active_mut();
        for id in ids {
            if let Some(cue) = list.find_cue_mut(*id) {
                cue.color = color;
            }
        }
    }

    /// Verschiebt den selektierten Cue um `delta` (−1 = hoch, +1 = runter).
    pub fn move_selected(&mut self, delta: i32) {
        let Some(i) = self.carts.selected_index() else {
            return;
        };
        let list = self.carts.active_mut();
        if delta < 0 {
            list.move_up(i);
        } else {
            list.move_down(i);
        }
    }

    /// Setzt den Armed-Zustand des selektierten Cues.
    pub fn set_selected_armed(&mut self, armed: bool) {
        if let Some(cue) = self.carts.selected_mut() {
            cue.is_armed = armed;
        }
    }

    /// Setzt die Anzeigefarbe des selektierten Cues („Cue Color",
    /// `None` = keine Farbe).
    pub fn set_selected_color(&mut self, color: Option<[u8; 3]>) {
        if let Some(cue) = self.carts.selected_mut() {
            cue.color = color;
        }
    }

    /// Waveform-Peaks für eine Datei (gecacht; `None` bei Dekodierfehler).
    pub fn waveform_for(&mut self, path: &Path) -> Option<std::sync::Arc<Waveform>> {
        self.waveforms.get_or_compute(path, WAVEFORM_BUCKETS)
    }

    /// Zuletzt aufgetretener Fehler (für die Footer-Fehleranzeige + Tests).
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Verwirft die angezeigte Fehlermeldung (Footer „×").
    pub fn dismiss_error(&mut self) {
        self.last_error = None;
    }

    // ------------------------------------------------------------------
    // UI-Layout-Persistenz (Workspace bleibt über Neustarts erhalten)
    // ------------------------------------------------------------------

    /// Speichert den UI-Zustand (Panel-Sichtbarkeit, Tabs, Fenster) als
    /// JSON im `eframe::Storage` (wird von `eframe::App::save` aufgerufen).
    pub fn save_ui_state(&self, storage: &mut dyn eframe::Storage) {
        storage.set_string(super::state::UI_STATE_STORAGE_KEY, self.ui.to_json());
    }

    /// Lädt den UI-Zustand aus dem `eframe::Storage` (fehlend/ungültig →
    /// die bisherigen Werte bleiben; `from_json` liefert Defaults).
    pub fn load_ui_state(&mut self, storage: &dyn eframe::Storage) {
        if let Some(json) = storage.get_string(super::state::UI_STATE_STORAGE_KEY) {
            self.ui = super::state::UiState::from_json(&json);
            // Jeder Start zeigt zuerst, was gerade läuft.
            self.ui.sidebar_tab = SidebarTab::ActiveCues;
        }
    }

    /// Merkt sich die aktuelle Show-Datei für den nächsten Start (ohne Datei,
    /// z. B. nach „New Show": startet wieder leer).
    pub fn save_last_show(&self, storage: &mut dyn eframe::Storage) {
        let path = self
            .current_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        storage.set_string(super::state::LAST_SHOW_STORAGE_KEY, path);
    }

    /// Start-Show: die zuletzt geöffnete aus dem Storage, sonst eine leere
    /// (nicht die Demo-Show). Fehlt die Datei, startet die App leer.
    pub fn open_startup_show(&mut self, storage: Option<&dyn eframe::Storage>) {
        // Auto-Demo (Screen-Tests) spielt die Demo-Show.
        if self.autodemo.is_some() {
            return;
        }
        let last = storage
            .and_then(|s| s.get_string(super::state::LAST_SHOW_STORAGE_KEY))
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        if let Some(path) = last {
            match self.load_show(&path) {
                Ok(()) => return,
                Err(err) => tracing::warn!(%err, ?path, "letzte Show nicht geladen"),
            }
        }
        self.new_show();
    }

    /// Speichert die Workspace-Templates als JSON im `eframe::Storage`
    /// (wird von `eframe::App::save` aufgerufen).
    pub fn save_ui_templates(&self, storage: &mut dyn eframe::Storage) {
        storage.set_string(
            super::state::UI_TEMPLATES_STORAGE_KEY,
            super::state::templates_to_json(&self.workspace_templates),
        );
    }

    /// Speichert das aktuelle UI-Layout als Workspace-Template
    /// („Workspace Templates"). Gleicher Name → ersetzt (Rename-Semantik);
    /// leerer Name → ignoriert.
    pub fn save_workspace_template(&mut self, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let layout = self.ui.clone();
        self.workspace_templates.retain(|t| t.name != name);
        self.workspace_templates
            .push(super::state::WorkspaceTemplate { name, layout });
    }

    /// Wendet ein Workspace-Template an (Layout wiederherstellen).
    /// Laufzeit-Zustand (Find-Leiste) bleibt erhalten.
    pub fn apply_workspace_template(&mut self, index: usize) {
        if let Some(template) = self.workspace_templates.get(index) {
            let find = self.ui.find.clone();
            let mut layout = template.layout.clone();
            layout.find = find;
            self.ui = layout;
        }
    }

    /// Löscht ein Workspace-Template.
    pub fn delete_workspace_template(&mut self, index: usize) {
        if index < self.workspace_templates.len() {
            self.workspace_templates.remove(index);
        }
    }

    // ------------------------------------------------------------------
    // Broken Cues (Warnungs-Zähler im Footer, ✕ in der Cue-Liste)
    // ------------------------------------------------------------------

    /// Aktualisiert den Broken-Cache (max. alle 2 s – Dateisystem-Checks
    /// nicht jeden Frame; siehe [`super::problems::cue_problems`]).
    /// Gruppen-Kinder werden einzeln gecacht (✕ in der eingerückten Zeile);
    /// der Footer-Zähler zählt nur Top-Level-Cues (kein Doppelzählen).
    pub fn refresh_problems(&mut self) {
        let stale = self
            .problems_at
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(2));
        if !stale {
            return;
        }
        self.problems_at = Some(Instant::now());
        let mut found = Vec::new();
        for cart_idx in 0..self.carts.cart_count() {
            let list = self.carts.cart(cart_idx);
            for (index, cue) in list.cues().iter().enumerate() {
                let cue_problems = super::problems::cue_problems(cue, self);
                if !cue_problems.is_empty() {
                    found.push(BrokenCue {
                        cart: cart_idx,
                        index,
                        id: cue.id,
                        child: false,
                        problems: cue_problems,
                    });
                }
                // Alle Nachfahren (auch verschachtelte Gruppen).
                let mut stack: Vec<&Cue> = cue.children.iter().collect();
                while let Some(child) = stack.pop() {
                    let child_problems = super::problems::cue_problems(child, self);
                    if !child_problems.is_empty() {
                        found.push(BrokenCue {
                            cart: cart_idx,
                            index,
                            id: child.id,
                            child: true,
                            problems: child_problems,
                        });
                    }
                    stack.extend(child.children.iter());
                }
            }
        }
        self.problems = found;
    }

    /// Anzahl kaputter Cues (Footer: „⚠ N"; Top-Level-Cues, Gruppen-
    /// Kinder zählen nicht doppelt).
    /// Anzeige-Name der Engine (Workspace-Status-Fenster, Footer).
    pub fn engine_name(&self) -> &str {
        &self.engine_label
    }

    /// DeckLink-Statistik aus dem EngineHandle (frames, late, dropped, queued) – G4.
    pub fn engine_decklink_stats(&self) -> (u64, u64, u64, u64) {
        let st = self.engine.decklink_stats.lock().unwrap();
        (st.frames, st.late, st.dropped, st.queued)
    }

    pub fn broken_count(&mut self) -> usize {
        self.refresh_problems();
        self.problems.iter().filter(|b| !b.child).count()
    }

    /// Probleme des ersten kaputten Cues (Tooltip des Footer-Indikators).
    pub fn first_broken_problems(&mut self) -> Option<Vec<String>> {
        self.refresh_problems();
        self.problems
            .iter()
            .find(|b| !b.child)
            .map(|b| b.problems.clone())
    }

    /// Springt zum ersten kaputten Cue (Footer-Indikator: Cart aktivieren,
    /// Cue selektieren + Playhead setzen).
    pub fn jump_to_first_broken(&mut self) {
        self.refresh_problems();
        let Some((cart, index)) = self
            .problems
            .iter()
            .find(|b| !b.child)
            .map(|b| (b.cart, b.index))
        else {
            return;
        };
        if self.carts.active_index() != cart {
            let _ = self.carts.set_active(cart);
        }
        let list = self.carts.active_mut();
        list.select(Some(index));
        list.set_cursor(index);
    }

    /// Probleme eines einzelnen Cues (gecacht; für das ✕ in der Cue-Liste,
    /// Phase 2). Funktioniert auch für Gruppen-Kinder (eigener Eintrag);
    /// die Gruppe rollt Kinder-Probleme zusätzlich hoch.
    pub fn problems_of(&mut self, cue: &Cue) -> Vec<String> {
        self.refresh_problems();
        self.problems
            .iter()
            .find(|b| b.id == cue.id)
            .map(|b| b.problems.clone())
            .unwrap_or_default()
    }

    // ------------------------------------------------------------------
    // Anzeige-Metadaten für die Cue-Tabelle (docs/TODO-offen.md Phase 2)
    // ------------------------------------------------------------------

    /// Vergangene Zeit seit Phasenbeginn (Playing/Paused/Post-Wait) – für
    /// die Fortschrittsbalken in der Cue-Liste (Phase 2). Während Post-Wait
    /// läuft `started_at` bis `Completed` weiter → Gesamtzeit seit Start.
    pub fn phase_elapsed_of(&self, cue: &Cue) -> Option<Duration> {
        match cue.status {
            CueStatus::Playing | CueStatus::PostWait => {
                let banked = self.banked.get(&cue.id).copied().unwrap_or_default();
                self.started_at
                    .get(&cue.id)
                    .map(|start| banked + start.elapsed())
            }
            CueStatus::Paused => self.banked.get(&cue.id).copied(),
            _ => None,
        }
    }

    /// Verbleibende Pre-Wait-Zeit (Countdown in der Pre-Wait-Spalte,
    /// docs/TODO-offen.md Phase 2). `None`, wenn der Cue nicht in Pre-Wait ist.
    pub fn pre_wait_remaining(&self, cue: &Cue) -> Option<Duration> {
        if cue.status != CueStatus::PreWait {
            return None;
        }
        let start = self.prewait_started.get(&cue.id)?;
        Some(cue.pre_wait.saturating_sub(start.elapsed()))
    }

    /// Pflegt die Pre-Wait-Startzeitpunkte: Cues, die neu in Pre-Wait sind,
    /// bekommen `Instant::now()`, Einträge nicht mehr laufender Cues
    /// werden entfernt.
    fn reconcile_prewait_timings(&mut self) {
        let now = Instant::now();
        let mut seen = HashSet::new();
        for cue in self.carts.active().cues() {
            if cue.status == CueStatus::PreWait {
                seen.insert(cue.id);
                self.prewait_started.entry(cue.id).or_insert(now);
            }
            for child in &cue.children {
                if child.status == CueStatus::PreWait {
                    seen.insert(child.id);
                    self.prewait_started.entry(child.id).or_insert(now);
                }
            }
        }
        self.prewait_started.retain(|id, _| seen.contains(id));
    }

    /// Baut die Anzeige-Metadaten für die Cue-Tabelle (Broken-Cache,
    /// Phasen-Zeiten, Pre-Wait-Countdown; docs/TODO-offen.md Phase 2). Einmalig pro
    /// Frame aufrufen (verwaltet dabei auch die Pre-Wait-Zeitpunkte).
    pub fn cue_row_meta(&mut self) -> HashMap<Uuid, cue_table::CueRowMeta> {
        self.reconcile_prewait_timings();
        // Cues klonen: problems_of braucht &mut self (Cache), die Liste wird
        // danach für die Tabelle mutable geborgt.
        let snapshot: Vec<Cue> = self.carts.active().cues().to_vec();
        let mut map = HashMap::new();
        for cue in &snapshot {
            map.insert(
                cue.id,
                cue_table::CueRowMeta {
                    problems: self.problems_of(cue),
                    warnings: super::problems::cue_warnings(cue, self),
                    loaded: self.loaded_cues.contains(&cue.id),
                    preloading: self.is_preloading(cue.id),
                    elapsed: self
                        .group_elapsed(cue)
                        .or_else(|| self.phase_elapsed_of(cue)),
                    pre_wait_remaining: self.pre_wait_remaining(cue),
                    media_duration: self.listed_duration_of(cue),
                },
            );
            // Alle Nachfahren (auch verschachtelte Gruppen).
            let mut stack: Vec<&Cue> = cue.children.iter().collect();
            while let Some(child) = stack.pop() {
                stack.extend(child.children.iter());
                map.insert(
                    child.id,
                    cue_table::CueRowMeta {
                        problems: self.problems_of(child),
                        warnings: super::problems::cue_warnings(child, self),
                        loaded: self.loaded_cues.contains(&child.id),
                        preloading: self.is_preloading(child.id),
                        elapsed: self
                            .group_elapsed(child)
                            .or_else(|| self.phase_elapsed_of(child)),
                        pre_wait_remaining: self.pre_wait_remaining(child),
                        media_duration: self.listed_duration_of(child),
                    },
                );
            }
        }
        map
    }

    // ------------------------------------------------------------------
    // Show-Mode (Sicherheitsfunktion)
    // ------------------------------------------------------------------

    /// Schaltet den Show-Mode um (Editing deaktiviert/aktiviert).
    pub fn set_show_mode(&mut self, show_mode: bool) {
        // Sichtbare Bereiche je Modus: alte Anordnung merken, neue herstellen.
        if show_mode != self.show_mode {
            let current = self.panel_layout();
            self.layouts.set(self.show_mode, current);
            let next = self.layouts.get(show_mode);
            self.apply_panel_layout(next);
        }
        self.show_mode = show_mode;
        if show_mode {
            // Show-Mode: Test-Grid immer aus (kein Overlay im Playout).
            self.set_test_grid(false);
        }
        self.remote_dirty = true;
    }

    /// Aktuell sichtbare Bereiche.
    pub fn panel_layout(&self) -> crate::core::PanelLayout {
        crate::core::PanelLayout {
            masthead: self.ui.masthead_visible,
            toolbar: self.ui.toolbar_visible,
            toolbox: self.ui.toolbox_visible,
            sidebar: self.ui.sidebar_visible,
            inspector: self.ui.inspector_visible,
        }
    }

    /// Bereiche ein-/ausblenden.
    pub fn apply_panel_layout(&mut self, layout: crate::core::PanelLayout) {
        self.ui.masthead_visible = layout.masthead;
        self.ui.toolbar_visible = layout.toolbar;
        self.ui.toolbox_visible = layout.toolbox;
        self.ui.sidebar_visible = layout.sidebar;
        self.ui.inspector_visible = layout.inspector;
    }

    /// Anordnungen für Edit und Show inkl. der gerade sichtbaren (fürs Speichern).
    pub fn mode_layouts(&self) -> crate::core::ModeLayouts {
        let mut layouts = self.layouts;
        layouts.set(self.show_mode, self.panel_layout());
        layouts
    }

    /// Test-Grid über der ganzen Stage an/aus (Footer-Icon), für alle Stages.
    pub fn set_test_grid(&mut self, on: bool) {
        self.ui.test_grid = on;
        for stage in self.stages.stages_mut() {
            stage.grid = on;
            // Show-Mode: auch die Raster einzelner Regionen gehen aus.
            if self.show_mode {
                for region in &mut stage.regions {
                    region.grid = false;
                }
            }
            let _ = self.engine.send(EngineCommand::ConfigureStage {
                stage: stage.clone(),
            });
        }
        self.configure_routes();
        self.remote_dirty = true;
    }

    /// Toggelt den Show-Mode.
    pub fn toggle_show_mode(&mut self) {
        self.set_show_mode(!self.show_mode);
    }

    // ------------------------------------------------------------------
    // Remote-Steuerung (Web-Remote + Companion)
    // ------------------------------------------------------------------

    /// Non-blocking Poll eingehender Remote-Commands (beide Server).
    /// Public für headless Tests der Web-Remote.
    pub fn poll_remote_commands(&mut self) {
        self.poll_midi_start();
        let Some(remote) = &mut self.remote else {
            return;
        };
        let mut commands = Vec::new();
        if let Some(rx) = &mut remote.web_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        if let Some(rx) = &mut remote.companion_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        if let Some(rx) = &mut remote.osc_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        if let Some(rx) = &mut remote.midi_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        for cmd in commands {
            self.handle_remote_command(cmd);
        }
    }

    /// DMX-Fernsteuerung: Empfang passend zur Konfiguration starten/stoppen,
    /// neue Pakete auswerten und die Aktionen ausführen.
    pub fn poll_dmx_remote(&mut self, ctx: &egui::Context) {
        let cfg = &self.dmx_remote;
        let wanted = cfg.enabled.then_some((cfg.protocol, cfg.universe));
        let running = self.dmx_input.as_ref().map(|i| (i.protocol, i.universe));
        let failed = self.dmx_error.as_ref().map(|(_, key)| *key);
        if wanted != running && (wanted.is_none() || wanted != failed) {
            self.dmx_input = None;
            self.dmx_error = None;
            self.dmx_last_packet = None;
            self.dmx_mapper = Default::default();
            if let Some((protocol, universe)) = wanted {
                let repaint = ctx.clone();
                match crate::remote::dmx_in::DmxInput::start(protocol, universe, move || {
                    repaint.request_repaint();
                }) {
                    Ok(input) => self.dmx_input = Some(input),
                    Err(err) => {
                        tracing::error!(%err, "dmx-eingang konnte nicht starten");
                        // Nicht jeden Frame neu versuchen: erst nach einer Änderung.
                        self.dmx_error = Some((err, (protocol, universe)));
                    }
                }
            }
        }
        let Some(input) = &self.dmx_input else {
            return;
        };
        let frames = input.drain();
        let mut actions = Vec::new();
        for frame in frames {
            self.dmx_last_packet = Some((frame.source, Instant::now()));
            actions.extend(self.dmx_mapper.feed(&self.dmx_remote, &frame.data));
        }
        for action in actions {
            self.apply_dmx_action(action);
        }
    }

    /// Führt eine DMX-Aktion aus (öffentlich für Tests).
    pub fn apply_dmx_action(&mut self, action: crate::core::DmxAction) {
        use crate::core::DmxAction as A;
        tracing::debug!(?action, "dmx");
        match action {
            A::Go => self.go_now(),
            A::Panic => {
                self.panic();
                self.broadcast_remote_event(RemoteEvent::Panicked);
            }
            A::HardStop => self.panic_now(),
            A::PauseAll => self.pause_all(),
            A::ResumeAll => self.resume_all(),
            A::ResetAll => self.reset_all(),
            A::PlayheadPrev => {
                let c = self.carts.cursor().saturating_sub(1);
                self.carts.set_cursor(c);
            }
            A::PlayheadNext => self.carts.set_cursor(self.carts.cursor() + 1),
            A::ResetCounters => {
                for index in 0..self.carts.cart_count() {
                    self.carts.cart_mut(index).reset_jump_counters();
                }
            }
            A::SetPlayheadRow(row) => {
                if row < self.carts.active().len() {
                    self.carts.set_cursor(row);
                }
            }
            A::GoRow(row) => self.go_row(row),
        }
        self.remote_dirty = true;
    }

    /// Spielt die Zeile `row` (0-basiert) des aktiven Carts wie ein GO von
    /// dort: Playhead auf die Zeile, GO – die Liste läuft ab dort weiter.
    /// Nicht vorhandene oder disarmed Zeilen tun nichts.
    pub fn go_row(&mut self, row: usize) {
        let armed = self
            .carts
            .active()
            .cues()
            .get(row)
            .is_some_and(|cue| cue.is_armed);
        if !armed {
            tracing::warn!(row, "go row: zeile fehlt oder ist disarmed");
            return;
        }
        self.carts.set_cursor(row);
        self.go_now();
    }

    /// Übernimmt das Ergebnis des MIDI-Starts, sobald der Hintergrund-Thread
    /// fertig ist. Public für headless GUI-Tests.
    pub fn poll_midi_start(&mut self) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        let Some(pending) = &remote.midi_start else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                remote.midi_start = None;
                tracing::warn!("midi start thread beendet ohne Ergebnis");
                return;
            }
        };
        remote.midi_start = None;
        match result {
            Ok((rx, guard)) => {
                remote.midi_commands = Some(rx);
                remote._midi_guard = Some(guard);
            }
            Err(e) => {
                tracing::warn!(%e, "midi input nicht gestartet");
                if matches!(e, crate::remote::midi::MidiError::Init(_)) {
                    remote.midi_init_failed = true;
                    // Vor der Show sichtbar machen: MIDI bliebe sonst unbemerkt aus.
                    self.last_error =
                        Some("MIDI unavailable. Restart KuhPlay to retry.".to_string());
                }
            }
        }
    }

    /// `true`, solange der MIDI-Start im Hintergrund läuft.
    pub fn midi_starting(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.midi_start.is_some())
    }

    /// Verarbeitet ein Remote-Command (Web-Remote / Companion) wie die
    /// entsprechende UI-Aktion.
    pub fn handle_remote_command(&mut self, cmd: RemoteCommand) {
        // Cue-Trigger (MIDI/OSC) feuern auch im Show-Mode – sie editieren nichts.
        match &cmd {
            RemoteCommand::MidiNote { channel, note } => {
                let (channel, note) = (*channel, *note);
                self.fire_matching_triggers(|t| {
                    matches!(t, crate::core::CueTrigger::Midi { channel: c, note: n } if *c == channel && *n == note)
                });
                return;
            }
            RemoteCommand::OscAddress { address } => {
                let address = address.clone();
                self.fire_matching_triggers(
                    |t| matches!(t, crate::core::CueTrigger::Osc(a) if *a == address),
                );
                return;
            }
            _ => {}
        }
        if self.show_mode && cmd.is_edit() {
            self.report_remote_error("Show Mode is active: editing is disabled.".to_string());
            return;
        }
        if let Err(message) = self.apply_remote_command(cmd) {
            self.report_remote_error(message);
        }
        self.remote_dirty = true;
    }

    fn report_remote_error(&self, message: String) {
        tracing::warn!(%message, "remote command abgelehnt");
        self.broadcast_remote_event(RemoteEvent::Error { message });
    }

    /// Führt ein Remote-Command aus, wie die entsprechende UI-Aktion.
    fn apply_remote_command(&mut self, cmd: RemoteCommand) -> Result<(), String> {
        match cmd {
            // werden oben in handle_remote_command abgefangen
            RemoteCommand::MidiNote { .. } | RemoteCommand::OscAddress { .. } => {}
            RemoteCommand::Go => self.go_now(),
            RemoteCommand::Panic => {
                self.panic();
                self.broadcast_remote_event(RemoteEvent::Panicked);
            }
            RemoteCommand::PauseAll => self.pause_all(),
            RemoteCommand::TimecodeStart => {
                self.timecode_action(crate::core::TimecodeGenAction::Start)
            }
            RemoteCommand::TimecodeStop => {
                self.timecode_action(crate::core::TimecodeGenAction::Stop)
            }
            RemoteCommand::TimecodeReset => {
                self.timecode_action(crate::core::TimecodeGenAction::Reset)
            }
            RemoteCommand::TimecodeSet { value } => {
                match crate::core::Timecode::parse_hmsf(&value, self.timecode.gen_fps) {
                    Some(tc) => self.timecode_action(crate::core::TimecodeGenAction::Set(tc)),
                    None => {
                        self.last_error = Some(format!("Timecode Set: invalid value \"{value}\""))
                    }
                }
            }
            RemoteCommand::ResumeAll => self.resume_all(),
            RemoteCommand::Reset => self.reset_all(),
            RemoteCommand::GoTo { cue } => match self.carts.go_to_number(&cue) {
                Some(outcome) => self.dispatch(outcome.commands),
                None => {
                    tracing::warn!(%cue, "remote go_to: cue nicht gefunden oder nicht triggerbar")
                }
            },
            RemoteCommand::Arm { cue, armed } => {
                if !self.carts.set_armed_by_number(&cue, armed) {
                    tracing::warn!(%cue, "remote arm: cue nicht gefunden");
                }
            }
            RemoteCommand::PauseCue { id } => {
                let commands = self.pause_running(id);
                self.dispatch(commands);
            }
            RemoteCommand::ResumeCue { id } => {
                let commands = self.resume_running(id);
                self.dispatch(commands);
            }
            RemoteCommand::StopCue { id } => {
                let commands = self.stop_running(id);
                self.dispatch(commands);
            }
            RemoteCommand::SetShowMode { enabled } => {
                self.set_show_mode(enabled);
                self.broadcast_remote_event(RemoteEvent::ShowModeChanged { enabled });
            }
            RemoteCommand::GetStatus => {}
            RemoteCommand::ReceiveTimecode { tc } => self.receive_timecode(tc),
            RemoteCommand::NewCue { cue_type } => self.add_cue(cue_type),
            RemoteCommand::UpdateCue { id, changes } => self.remote_update_cue(id, changes)?,
            RemoteCommand::DeleteCue { id } => self.delete_cue_by_id(id),
            RemoteCommand::DuplicateCues { ids } => {
                self.duplicate_cues(&ids);
            }
            RemoteCommand::GroupCues { ids } => {
                self.group_cues(&ids);
            }
            RemoteCommand::MoveCue { id, to } => {
                let list = self.carts.active_mut();
                let from = list
                    .cues()
                    .iter()
                    .position(|cue| cue.id == id)
                    .ok_or("Only top-level cues can be moved.")?;
                list.move_to(from, to);
            }
            // Ohne Route: Test-Grid wie der Footer-Button (alle Stages).
            RemoteCommand::SetTestPattern {
                route: None,
                enabled,
            } => {
                let on = enabled.unwrap_or(!self.ui.test_grid);
                self.set_test_grid(on);
            }
            RemoteCommand::SetTestPattern { route, enabled } => {
                let ids: Vec<Uuid> = self
                    .routes
                    .routes()
                    .iter()
                    .filter(|r| route.as_deref().is_none_or(|name| r.name == name))
                    .map(|r| r.id)
                    .collect();
                if ids.is_empty() {
                    return Err(match route {
                        Some(name) => format!("Output route '{name}' not found."),
                        None => "There are no output routes.".to_string(),
                    });
                }
                let on = enabled.unwrap_or_else(|| {
                    !ids.iter()
                        .all(|id| self.routes.find(*id).is_some_and(|r| r.test_pattern))
                });
                for id in ids {
                    if let Some(r) = self.routes.find_mut(id) {
                        r.test_pattern = on;
                    }
                }
                self.configure_routes();
            }
            RemoteCommand::SetPlayhead { id } => {
                let index = self
                    .carts
                    .active()
                    .cues()
                    .iter()
                    .position(|cue| cue.id == id)
                    .ok_or("The playhead can only be set on top-level cues.")?;
                self.carts.set_cursor(index);
            }
            RemoteCommand::SetActiveCart { index } => {
                self.carts.set_active(index).map_err(|e| e.to_string())?
            }
            RemoteCommand::AddCart { name } => {
                self.carts.add_cart(name);
            }
            RemoteCommand::SetShowName { name } => self.show_name = name,
            RemoteCommand::NewShow => self.new_show(),
            RemoteCommand::SaveShow => {
                let path = self
                    .current_file
                    .clone()
                    .ok_or("This show has no file yet. Use Save As in the app.")?;
                self.save_show(&path);
                if let Some(err) = &self.last_error {
                    return Err(err.clone());
                }
            }
            RemoteCommand::OpenShow { path } => {
                self.load_show(&remote_show_path(&path)?)
                    .map_err(|e| format!("Could not open the show: {e}"))?;
            }
            RemoteCommand::SaveShowAs { path } => {
                self.save_show(&remote_show_path(&path)?);
                if let Some(err) = &self.last_error {
                    return Err(err.clone());
                }
            }
            RemoteCommand::SetPanicDuration { ms } => {
                self.panic_duration = Duration::from_millis(ms.min(30_000));
            }
            RemoteCommand::SetAudition { enabled } => self.set_audition_mode(enabled),
            RemoteCommand::SetAudioOutput { device } => self.set_audio_output(device),
            RemoteCommand::SetAudioPatch { patch } => self.set_audio_patch(*patch), // migriert in set_audio_patch
            RemoteCommand::RefreshAudioDevices => self.audio_devices = None,
            RemoteCommand::SetOutputMode { mode } => self.set_output_mode(match mode.as_str() {
                "off" => OutputMode::Off,
                "preview" => OutputMode::Preview,
                "displays" => OutputMode::Displays,
                other => return Err(format!("Unknown output mode: {other}")),
            }),
            RemoteCommand::AddRoute {
                name,
                width,
                height,
            } => {
                let route = crate::core::OutputRoute::new(name, width, height);
                self.routes.add(route).map_err(|e| e.to_string())?;
                self.configure_routes();
            }
            RemoteCommand::UpdateRoute { id, changes } => {
                let route = self.routes.find(id).ok_or("Route not found.")?;
                let updated: crate::core::OutputRoute = merge_json(route, changes, &["id"])?;
                if let Some(found) = self.routes.find_mut(id) {
                    *found = updated;
                }
                self.configure_routes();
            }
            RemoteCommand::RemoveRoute { id } => {
                self.remove_route(id);
            }
            RemoteCommand::AddStage { name } => {
                self.ensure_stage(&name);
            }
            RemoteCommand::UpdateStage { name, changes } => {
                let stage = self
                    .stages
                    .find(&name)
                    .ok_or_else(|| format!("Stage not found: {name}"))?;
                let updated = merge_json(stage, changes, &["id", "name"])?;
                self.configure_stage(updated);
            }
            RemoteCommand::RemoveStage { name } => {
                if !self.remove_stage(&name) {
                    return Err("Cues still use this stage.".to_string());
                }
            }
            RemoteCommand::RenameStage { old, new } => {
                self.rename_stage(&old, &new);
            }
            RemoteCommand::AddRegion { stage, changes } => {
                let found = self.stages.find(&stage).ok_or("Stage not found.")?;
                let (sw, sh) = (found.geometry.width, found.geometry.height);
                let base = crate::core::Region::new(sw / 4.0, sh / 4.0, sw / 2.0, sh / 2.0);
                let region: crate::core::Region = merge_json(&base, changes, &["id"])?;
                let mut updated = found.clone();
                updated.regions.push(region);
                self.configure_stage(updated);
            }
            RemoteCommand::UpdateRegion {
                stage,
                region,
                changes,
            } => {
                let found = self.stages.find(&stage).ok_or("Stage not found.")?;
                let existing = found
                    .regions
                    .iter()
                    .find(|r| r.id == region)
                    .ok_or("Region not found.")?;
                let updated: crate::core::Region = merge_json(existing, changes, &["id"])?;
                let mut stage_updated = found.clone();
                if let Some(existing) = stage_updated.regions.iter_mut().find(|r| r.id == region) {
                    *existing = updated;
                }
                self.configure_stage(stage_updated);
            }
            RemoteCommand::RemoveRegion { stage, region } => {
                let found = self.stages.find(&stage).ok_or("Stage not found.")?;
                let mut updated = found.clone();
                updated.regions.retain(|r| r.id != region);
                self.configure_stage(updated);
            }
            RemoteCommand::EvalJs { id, script } => {
                self.dispatch(vec![EngineCommand::EvalJs { cue_id: id, script }]);
            }
            RemoteCommand::SendData { cue, data } => {
                fn find<'a>(cues: &'a [Cue], number: &str) -> Option<&'a Cue> {
                    cues.iter().find_map(|c| {
                        (c.number == number)
                            .then_some(c)
                            .or_else(|| find(&c.children, number))
                    })
                }
                let found = find(self.carts.cues(), cue.trim())
                    .ok_or_else(|| format!("Cue {cue} not found in the active cart."))?;
                let target = match found.cue_type {
                    CueType::Html => found.id,
                    CueType::HtmlData => {
                        found.data_target.ok_or("Choose a target HTML cue first.")?
                    }
                    _ => return Err(format!("Cue {cue} is not an HTML or HTML data cue.")),
                };
                self.dispatch(vec![EngineCommand::PushJson {
                    target,
                    payload: data,
                }]);
            }
            RemoteCommand::PushJson { id } => {
                let cue = self.carts.find_cue_any(id).ok_or("Cue not found.")?;
                let target = cue.data_target.ok_or("Choose a target HTML cue first.")?;
                let payload = cue.data_payload().map_err(|e| e.to_string())?;
                self.dispatch(vec![EngineCommand::PushJson { target, payload }]);
            }
        }
        Ok(())
    }

    /// Ändert Felder eines Cues. Laufzeit-Zustand und Identität bleiben.
    fn remote_update_cue(&mut self, id: Uuid, changes: serde_json::Value) -> Result<(), String> {
        const PROTECTED: &[&str] = &[
            "id",
            "status",
            "children",
            "parent_group",
            "group_iterations_done",
            "jump_done",
        ];
        let cue = self.carts.find_cue_any(id).ok_or("Cue not found.")?;
        let updated: Cue = merge_json(cue, changes, PROTECTED)?;
        if let Some(route) = &updated.route {
            route.validate().map_err(|e| e.to_string())?;
        }
        let (volume_changed, playing) = (
            updated.volume != cue.volume,
            cue.status == CueStatus::Playing,
        );
        if let Some(stage) = updated.stage.clone() {
            self.ensure_stage(&stage);
        }
        let volume = updated.volume;
        *self.carts.find_cue_any_mut(id).ok_or("Cue not found.")? = updated;
        if volume_changed && playing {
            self.dispatch(vec![EngineCommand::SetVolume { cue_id: id, volume }]);
        }
        Ok(())
    }

    /// Baut die komplette Show für die Web-Remote.
    pub fn build_remote_workspace(&mut self) -> RemoteWorkspace {
        use crate::core::{
            BlendCurve, ContinueMode, ControlAction, EdgeSide, FadeCurve, FadeParam, Fps,
            GroupMode, ScreenRotation, TestPatternKind,
        };
        use crate::engine::audio_backend::{default_output_name, output_devices};
        use crate::remote::{RemoteAudioDevice, RemoteDevice, RemoteOption, RemoteShortcut};
        fn options<T: serde::Serialize + Copy>(
            items: &[T],
            label: impl Fn(T) -> String,
        ) -> Vec<RemoteOption> {
            items
                .iter()
                .map(|item| RemoteOption {
                    value: serde_json::to_value(item).unwrap_or_default(),
                    label: label(*item),
                })
                .collect()
        }
        let list = self.audio_devices.get_or_insert_with(|| AudioDeviceList {
            devices: output_devices(),
            default_name: default_output_name(),
        });
        let audio_devices = list
            .devices
            .iter()
            .map(|d| RemoteAudioDevice {
                name: d.name.clone(),
                channels: d.channels,
                sample_rate: d.sample_rate,
            })
            .collect();
        let default_audio_device = list.default_name.clone();
        let cues: Vec<Cue> = self.carts.active().cues().to_vec();
        let mut problems = HashMap::new();
        for cue in cues.iter().chain(cues.iter().flat_map(|c| &c.children)) {
            let found = self.problems_of(cue);
            if !found.is_empty() {
                problems.insert(cue.id, found);
            }
        }
        let on_off = |on: bool, value: String| if on { value } else { "Off".to_string() };
        let config = &self.remote_config;
        let map = config.midi_map;
        let midi_status = if !config.midi_enabled {
            "Off"
        } else if self.midi_connected() {
            "Connected"
        } else if self.midi_init_failed() {
            "Unavailable, restart KuhPlay to retry"
        } else {
            "No device connected"
        };
        // G5/G8: Blackmagic-Geräte + Treiber-Hinweis für die Geräteauswahl.
        let (dl_avail, dl_devices, dl_hint) = crate::engine::decklink_native::devices_with_hint();
        let _ = dl_avail;
        RemoteWorkspace {
            decklink_devices: dl_devices,
            decklink_hint: dl_hint,
            show_name: self.show_name.clone(),
            file: self.current_file.as_ref().map(|p| p.display().to_string()),
            panic_duration_ms: self.panic_duration.as_millis() as u64,
            audition_mode: self.audition_mode,
            output_mode: match self.output_mode {
                OutputMode::Off => "off",
                OutputMode::Preview => "preview",
                OutputMode::Displays => "displays",
            }
            .to_string(),
            audio_output: self.audio_output.clone(),
            audio_patch: self.audio_patch.clone(),
            audio_devices,
            default_audio_device,
            cues,
            problems,
            stages: self.stages.stages().to_vec(),
            routes: self.routes.routes().to_vec(),
            devices: self
                .displays
                .iter()
                .map(|d| RemoteDevice {
                    id: d.id,
                    name: d.name.clone(),
                    x: d.x,
                    y: d.y,
                    width: d.width,
                    height: d.height,
                    scale_factor: d.scale_factor,
                    frequency: d.frequency,
                })
                .collect(),
            options: [
                (
                    "cue_type",
                    options(&CueType::ALL, |v| v.label().to_string()),
                ),
                (
                    "continue_mode",
                    options(&ContinueMode::ALL, |v| v.label().to_string()),
                ),
                (
                    "group_mode",
                    options(&GroupMode::ALL, |v| v.label().to_string()),
                ),
                (
                    "control_action",
                    options(&ControlAction::ALL, |v| v.label().to_string()),
                ),
                (
                    "fade_param",
                    options(&FadeParam::ALL, |v| v.label().to_string()),
                ),
                (
                    "fade_curve",
                    options(&FadeCurve::ALL, |v| v.label().to_string()),
                ),
                ("fps", options(&Fps::ALL, |v| v.label().to_string())),
                (
                    "edge_side",
                    options(&EdgeSide::ALL, |v| v.label().to_string()),
                ),
                (
                    "blend_curve",
                    options(&BlendCurve::ALL, |v| v.label().to_string()),
                ),
                (
                    "geometry_mode",
                    options(&crate::core::GeometryMode::ALL, |v| v.label().to_string()),
                ),
                (
                    "rotation",
                    options(&ScreenRotation::ALL, |v| v.label().to_string()),
                ),
                (
                    "route_scaling",
                    options(&crate::core::RouteScaling::ALL, |v| v.label().to_string()),
                ),
                (
                    "test_pattern_kind",
                    options(&TestPatternKind::ALL, |v| v.label().to_string()),
                ),
            ]
            .into_iter()
            .map(|(key, values)| (key.to_string(), values))
            .collect(),
            shortcuts: shortcuts::ALL
                .iter()
                .map(|s| RemoteShortcut {
                    group: s.group.to_string(),
                    label: s.label.to_string(),
                    keys: s.display(),
                })
                .collect(),
            network: vec![
                (
                    "Web Remote".to_string(),
                    on_off(config.web_enabled, format!("Port {}", config.web_port)),
                ),
                (
                    "Companion".to_string(),
                    on_off(
                        config.companion_enabled,
                        format!("Port {}", config.companion_port),
                    ),
                ),
                (
                    "OSC In".to_string(),
                    on_off(config.osc_enabled, format!("Port {}", config.osc_port)),
                ),
                (
                    "OSC Prefix".to_string(),
                    on_off(config.osc_enabled, config.osc_prefix.clone()),
                ),
            ],
            midi: vec![
                ("Input".to_string(), midi_status.to_string()),
                ("Go".to_string(), format!("Note {}", map.go)),
                ("Panic".to_string(), format!("Note {}", map.panic)),
                ("Pause".to_string(), format!("Note {}", map.pause)),
                ("Resume".to_string(), format!("Note {}", map.resume)),
                ("Reset".to_string(), format!("Note {}", map.reset)),
            ],
        }
    }

    /// Schickt Status und, falls geändert, die Show an die Remote-Clients:
    /// sofort bei Änderungen, sonst einmal pro Sekunde.
    pub fn pump_remote(&mut self) {
        if self.remote.is_none() {
            return;
        }
        if !self.remote_dirty && self.last_status_push.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.remote_dirty = false;
        self.last_status_push = Instant::now();
        self.broadcast_remote_status();
        let web = self
            .remote
            .as_ref()
            .and_then(|remote| remote.web_events.clone());
        if let Some(web) = web {
            let workspace = self.build_remote_workspace();
            let json = serde_json::to_string(&workspace).unwrap_or_default();
            if json != self.last_workspace_json {
                self.last_workspace_json = json;
                let _ = web.send(RemoteEvent::Workspace(Box::new(workspace)));
            }
        }
    }

    /// Sendet ein Event an alle verbundenen Remote-Clients (Web + Companion
    /// + OSC-Out).
    fn broadcast_remote_event(&self, event: RemoteEvent) {
        if let Some(remote) = &self.remote {
            if let Some(tx) = &remote.web_events {
                let _ = tx.send(event.clone());
            }
            if let Some(tx) = &remote.companion_events {
                let _ = tx.send(event.clone());
            }
            if let Some(tx) = &remote.osc_events {
                let _ = tx.send(event.clone());
            }
        }
    }

    /// Baut einen Status-Snapshot für Remote-Clients aus dem App-Zustand.
    pub fn build_remote_status(&self) -> RemoteStatus {
        let active = self.carts.active();
        let standby = active.standby().map(|c| StandbyCue {
            id: c.id,
            number: c.number.clone(),
            name: c.name.clone(),
            armed: c.is_armed,
        });
        // Laufende Cues inkl. Kinder laufender Gruppen (z. B. das Video, das
        // im Werbeloop gerade spielt) – Remote zeigt dessen Lauf-/Restzeit.
        fn collect<'a>(cues: &'a [Cue], out: &mut Vec<&'a Cue>) {
            for c in cues {
                if is_running_status(c.status) {
                    out.push(c);
                    collect(&c.children, out);
                }
            }
        }
        let mut running_cues = Vec::new();
        collect(active.cues(), &mut running_cues);
        let running = running_cues
            .into_iter()
            .map(|c| RunningCue {
                id: c.id,
                number: c.number.clone(),
                name: c.name.clone(),
                status: format!("{:?}", c.status),
                elapsed_ms: self
                    .elapsed_of(c)
                    .map(crate::remote::duration_ms)
                    .unwrap_or(0),
                duration_ms: self.runtime_of(c).unwrap_or(c.duration).as_millis() as u64,
            })
            .collect();
        let carts = (0..self.carts.cart_count())
            .map(|i| CartInfo {
                index: i,
                name: self.carts.cart_name(i).to_string(),
                cue_count: self.carts.cart_cue_count(i),
            })
            .collect();
        let cues = active
            .cues()
            .iter()
            .map(|c| CueInfo {
                id: c.id,
                number: c.number.clone(),
                name: c.name.clone(),
                cue_type: format!("{:?}", c.cue_type),
                armed: c.is_armed,
                status: format!("{:?}", c.status),
                is_running: is_running_status(c.status),
                duration_ms: self.runtime_of(c).unwrap_or(c.duration).as_millis() as u64,
            })
            .collect();
        let mut status = RemoteStatus::from_app(
            &self.show_name,
            self.show_mode,
            self.carts.active_index(),
            self.carts.cart_name(self.carts.active_index()),
            active.cursor(),
            standby,
            running,
            carts,
            cues,
        );
        status.routes = self
            .routes
            .routes()
            .iter()
            .map(|r| crate::remote::RouteInfo {
                id: r.id,
                name: r.name.clone(),
                test_pattern: r.test_pattern,
            })
            .collect();
        status.test_grid = self.ui.test_grid;
        status.output_mode = match self.output_mode {
            OutputMode::Off => "off",
            OutputMode::Preview => "preview",
            OutputMode::Displays => "displays",
        }
        .to_string();
        if let Some((tc, at)) = self.last_timecode {
            let age = at.elapsed();
            let source = self
                .last_timecode_source
                .map(|s| s.label())
                .unwrap_or("OSC");
            status.timecode = Some(Box::new(crate::remote::TimecodeInfo::new(
                tc,
                age,
                age < Duration::from_secs(1),
                source,
            )));
        }
        let (out, running) = self.generator_timecode();
        let outputs = match (self.timecode.ltc_out, self.timecode.mtc_out) {
            (true, true) => "LTC+MTC",
            (true, false) => "LTC",
            (false, true) => "MTC",
            (false, false) => "",
        };
        status.timecode_out = Some(Box::new(crate::remote::TimecodeInfo::new(
            out,
            Duration::ZERO,
            running,
            outputs,
        )));
        status
    }

    /// Pusht den aktuellen Status-Snapshot an alle Remote-Clients. Die
    /// Server cachen ihn für `GET /api/status` und neue Verbindungen.
    fn broadcast_remote_status(&self) {
        let status = self.build_remote_status();
        self.broadcast_remote_event(RemoteEvent::Status(Box::new(status)));
    }

    /// Q-Nummer + Name eines Cues (für Remote-Events) – über alle Carts
    /// gesucht (der Cue kann in einem nicht-aktiven Cart liegen).
    fn cue_label(&self, id: Uuid) -> (String, String) {
        self.carts
            .find_cue_any(id)
            .map(|c| (c.number.clone(), c.name.clone()))
            .unwrap_or_default()
    }

    // ------------------------------------------------------------------
    // Timing-Anzeige (Sidebar „Active Cues")
    // ------------------------------------------------------------------

    /// Spult einen laufenden Media-Cue (Audio/Video) an `position`
    /// („Scrub" in den Active Cues; Bild+Ton springen synchron, weil
    /// beide Backends im selben Engine-Command den Seek bekommen).
    /// Externer Timecode (OSC `/kuhplay/timecode`, später LTC/MTC): in die
    /// Engine injizieren (chasing Cues springen mit) und alle Timecode-Trigger-
    /// Cues feuern, deren Trigger ≤ tc ist („timecode trigger").
    pub fn receive_timecode(&mut self, tc: crate::core::Timecode) {
        self.receive_timecode_from(tc, crate::engine::timecode_hw::TimecodeSource::Osc);
    }

    /// Wie [`Self::receive_timecode`], mit Quelle (LTC/MTC/OSC/Generator).
    ///
    /// **Chasing:** Cues, die ein Timecode-Trigger startet, hängen am
    /// Timecode – Medien stehen an der Stelle, die zum Timecode gehört
    /// (Start bei 03:00:00:00, bei 03:00:01:23 steht das Video auf 01:23),
    /// Fades laufen nur noch die restliche Zeit. Springt der Timecode
    /// zurück, stehen die Cues mit späterem Trigger wieder bereit.
    pub fn receive_timecode_from(
        &mut self,
        tc: crate::core::Timecode,
        source: crate::engine::timecode_hw::TimecodeSource,
    ) {
        use crate::engine::timecode_hw::TimecodeSource;
        let previous = self.last_timecode.map(|(t, _)| t);
        self.last_timecode = Some((tc, Instant::now()));
        self.last_timecode_source = Some(source);
        if source != TimecodeSource::Generator {
            self.last_external_timecode = Some(Instant::now());
        }
        // Rücksprung um mehr als eine Sekunde: spätere Timecode-Cues zurück.
        if previous.is_some_and(|p| p.label_seconds() > tc.label_seconds() + 1.0) {
            self.rearm_timecode_cues_after(tc);
        }
        self.dispatch(vec![EngineCommand::InjectTimecode { tc }]);
        // Timecode-Cues (Cue-Typ Timecode) im Ablauf.
        let fired_start = self.latest_tc_cue_trigger(tc);
        let mut commands = self.carts.receive_timecode(tc);
        if let Some(start) = fired_start {
            crate::core::timecode_io::chase_commands(&mut commands, start, tc, &self.carts);
        }
        self.dispatch(commands);
        // Timecode-Trigger pro Cue (Inspector „Triggers").
        let mut fire = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if !cue.is_armed || cue.status != CueStatus::Standby {
                    continue;
                }
                let start = cue.triggers.iter().find_map(|t| match t {
                    crate::core::CueTrigger::Timecode(tt) if tc.reached(*tt) => Some(*tt),
                    _ => None,
                });
                if let Some(start) = start {
                    fire.push((ci, cue.id, start));
                }
            }
        }
        for (ci, id, start) in fire {
            let mut cmds = self.carts.cart_mut(ci).trigger_id(id);
            crate::core::timecode_io::chase_commands(&mut cmds, start, tc, &self.carts);
            self.dispatch(cmds);
        }
    }

    /// Spätester Trigger eines Timecode-Cues (Cue-Typ), der bei `tc` feuert.
    fn latest_tc_cue_trigger(&self, tc: crate::core::Timecode) -> Option<crate::core::Timecode> {
        (0..self.carts.cart_count())
            .flat_map(|ci| self.carts.cart(ci).cues().iter())
            .filter(|c| c.is_armed && c.status == CueStatus::Standby)
            .filter_map(|c| c.tc_trigger)
            .filter(|t| tc.reached(*t))
            .max_by(|a, b| a.label_seconds().total_cmp(&b.label_seconds()))
    }

    /// Timecode sprang zurück: Cues, deren Timecode-Trigger nach `tc` liegt,
    /// stoppen (falls sie laufen) und stehen wieder bereit.
    fn rearm_timecode_cues_after(&mut self, tc: crate::core::Timecode) {
        let mut ids = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                let later = cue
                    .triggers
                    .iter()
                    .filter_map(|t| match t {
                        crate::core::CueTrigger::Timecode(tt) => Some(*tt),
                        _ => None,
                    })
                    .chain(cue.tc_trigger)
                    .any(|t| !tc.reached(t));
                if later && cue.status != CueStatus::Standby {
                    ids.push((ci, cue.id));
                }
            }
        }
        for (ci, id) in ids {
            let list = self.carts.cart_mut(ci);
            let stops = list.stop_running(id);
            if let Some(cue) = list.find_cue_mut(id) {
                cue.reset_status_recursive();
            }
            self.dispatch(stops);
        }
    }

    /// Timecode-Einstellungen übernehmen (Generator-Bildrate und Startwert).
    pub fn set_timecode_config(&mut self, config: crate::core::TimecodeConfig) {
        if let Ok(mut clock) = self.tc_clock.lock() {
            if !clock.is_running()
                && clock.base == with_fps(self.timecode.gen_start, clock.base.fps)
            {
                // Steht der Generator noch auf dem alten Startwert: neuen übernehmen.
                clock.base = with_fps(config.gen_start, config.gen_fps);
                clock.version += 1;
            }
            clock.set_fps(config.gen_fps, Instant::now());
        }
        self.timecode = config;
    }

    /// Generator steuern (Steuer-Cue oder Buttons).
    pub fn timecode_action(&mut self, action: crate::core::TimecodeGenAction) {
        let start = with_fps(self.timecode.gen_start, self.timecode.gen_fps);
        if let Ok(mut clock) = self.tc_clock.lock() {
            clock.apply(action, start, Instant::now());
        }
        self.last_generator_frame = None;
        self.remote_dirty = true;
    }

    /// Aktueller Generator-Wert und ob er läuft.
    pub fn generator_timecode(&self) -> (crate::core::Timecode, bool) {
        self.tc_clock
            .lock()
            .map(|c| (c.at(Instant::now()), c.is_running()))
            .unwrap_or_default()
    }

    /// Zuletzt empfangener Timecode, seine Quelle und wie alt er ist.
    pub fn incoming_timecode(
        &self,
    ) -> Option<(
        crate::core::Timecode,
        Option<crate::engine::timecode_hw::TimecodeSource>,
        Duration,
    )> {
        self.last_timecode
            .map(|(tc, at)| (tc, self.last_timecode_source, at.elapsed()))
    }

    /// Fehler der Timecode-Ein-/Ausgänge (Anzeige in den Settings).
    pub fn timecode_errors(&self) -> Vec<String> {
        let mut errors: Vec<String> = self.tc_input_error.iter().cloned().collect();
        if let Some((outputs, _)) = &self.tc_outputs {
            errors.extend(outputs.errors.iter().cloned());
        }
        errors
    }

    /// Timecode-Geräte passend zur Einstellung öffnen, Eingänge abholen und
    /// (Option) Cues dem eigenen Generator folgen lassen.
    pub fn poll_timecode(&mut self, ctx: &egui::Context) {
        use crate::engine::timecode_hw::{TimecodeInputs, TimecodeOutputs, TimecodeSource};
        let cfg = self.timecode.clone();
        let out_key = format!(
            "{}|{:?}|{}|{}|{}|{:?}",
            cfg.ltc_out,
            cfg.ltc_out_device,
            cfg.ltc_out_channel,
            cfg.ltc_out_level_db,
            cfg.mtc_out,
            cfg.mtc_out_device
        );
        let wants_out = cfg.ltc_out || cfg.mtc_out;
        if self.tc_outputs.as_ref().map(|(_, k)| k.as_str())
            != wants_out.then_some(out_key.as_str())
        {
            self.tc_outputs = None;
            if wants_out {
                let outputs = TimecodeOutputs::start(&cfg, self.tc_clock.clone());
                self.tc_outputs = Some((outputs, out_key));
            }
        }
        let in_key = format!(
            "{:?}|{:?}|{}|{:?}|{:?}",
            cfg.input, cfg.ltc_in_device, cfg.ltc_in_channel, cfg.mtc_in_device, cfg.input_fps
        );
        if self.tc_inputs.as_ref().map(|(_, k)| k.as_str()) != Some(in_key.as_str()) {
            self.tc_inputs = None;
            self.tc_input_error = None;
            let repaint = ctx.clone();
            let input = match TimecodeInputs::start(&cfg, move || repaint.request_repaint()) {
                Ok(input) => input,
                Err(err) => {
                    tracing::error!(%err, "timecode-eingang konnte nicht starten");
                    self.tc_input_error = Some(format!("Timecode in: {err}"));
                    None
                }
            };
            self.tc_inputs = Some((input, in_key));
        }
        let received = self
            .tc_inputs
            .as_ref()
            .and_then(|(i, _)| i.as_ref())
            .map(|i| i.drain())
            .unwrap_or_default();
        // Nur der neueste Wert zählt (alle 40 ms einer; ältere sind überholt).
        if let Some((tc, source)) = received.last().copied() {
            self.receive_timecode_from(tc, source);
        }
        let (gen_tc, gen_running) = self.generator_timecode();
        let external_recent = self
            .last_external_timecode
            .is_some_and(|at| at.elapsed() < Duration::from_millis(500));
        if cfg.follow_generator
            && gen_running
            && !external_recent
            && self.last_generator_frame != Some(gen_tc.frames)
        {
            self.last_generator_frame = Some(gen_tc.frames);
            self.receive_timecode_from(gen_tc, TimecodeSource::Generator);
        }
        // Uhren im Footer laufen lassen.
        let incoming_recent = self
            .last_timecode
            .is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(2));
        if gen_running || incoming_recent {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }

    /// Spult einen laufenden Cue an `position` (Active-Cues-Scrubber).
    ///
    /// **Timecode-Gruppe:** Hat der Cue ein `timecode_in`
    /// (Chasing), wird zusätzlich der externe Timecode `timecode_in + position`
    /// in die Engine injiziert – alle chasing Cues springen damit auf ihre
    /// neue Zeit mit (`EngineCommand::InjectTimecode`).
    pub fn seek_running(&mut self, id: Uuid, position: Duration) {
        let mut commands = vec![EngineCommand::Seek {
            cue_id: id,
            position,
        }];
        if let Some(cue) = self.carts.find_cue_any(id) {
            if let Some(t0) = cue.timecode_in {
                let frames = crate::core::Timecode::from_duration(position, t0.fps).frames;
                commands.push(EngineCommand::InjectTimecode {
                    tc: crate::core::Timecode {
                        frames: t0.frames + frames,
                        fps: t0.fps,
                    },
                });
            }
        }
        self.dispatch(commands);
    }

    /// Darf für diesen Cue gerade ein Scrub-Seek dispatched werden?
    /// Throttled während des Ziehens (sonst ffmpeg-Neustart pro Frame → Ruckeln):
    /// mind. 150 ms Abstand oder > 2 % Positionssprung; `force` (Klick/Loslassen)
    /// geht immer durch. Rückgabe: true = senden.
    pub fn scrub_throttle(&mut self, id: Uuid, frac: f32, force: bool) -> bool {
        const MIN_INTERVAL: Duration = Duration::from_millis(150);
        const MIN_DELTA: f32 = 0.02;
        let now = Instant::now();
        let allow = match self.scrub_last.get(&id) {
            Some((at, last_frac)) => {
                force
                    || now.duration_since(*at) >= MIN_INTERVAL
                    || (frac - last_frac).abs() >= MIN_DELTA
            }
            None => true,
        };
        if allow {
            self.scrub_last.insert(id, (now, frac));
        }
        allow
    }

    /// Medien-Dauer eines Cues (aus dem Started-Event), falls bekannt.
    pub fn media_duration_of(&self, cue: &Cue) -> Option<Duration> {
        self.media_durations.get(&cue.id).copied().or_else(|| {
            let path = cue.target_path.as_deref()?;
            let is_media = matches!(cue.cue_type, CueType::Audio | CueType::Video);
            let is_local = !path.starts_with("http://") && !path.starts_with("https://");
            (is_media && is_local)
                .then(|| self.probed_durations.request(path))
                .flatten()
        })
    }

    /// Dauer für die Cue-Liste: Bei In/Out oder Slices zählt, was wirklich läuft.
    fn listed_duration_of(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type == CueType::Group {
            return self.group_runtime(cue);
        }
        if cue.slices.is_empty() {
            return self.media_duration_of(cue);
        }
        Some(
            cue.slices
                .iter()
                .map(|slice| slice.duration().saturating_mul(slice.play_count.max(1)))
                .sum(),
        )
    }

    /// Laufzeit eines Cues (ohne eigenes Pre-/Post-Wait), Gruppen als
    /// Gesamtlaufzeit. `None`: unbekannt (Medium noch nicht geprüft, HTML/Text
    /// ohne Dauer) oder endlos.
    pub fn runtime_of(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type == CueType::Group {
            return self.group_runtime(cue);
        }
        if !cue.slices.is_empty() {
            return Some(
                cue.slices
                    .iter()
                    .map(|slice| slice.duration().saturating_mul(slice.play_count.max(1)))
                    .sum(),
            );
        }
        let base = if !cue.duration.is_zero() {
            cue.duration
        } else {
            match cue.cue_type {
                CueType::Audio | CueType::Video => self.media_duration_of(cue)?,
                CueType::Html
                | CueType::SlideShow
                | CueType::Image
                | CueType::Text
                | CueType::Fade
                | CueType::Wait => return None,
                // Sofort-Cues (Control, Netzwerk, MIDI, …).
                _ => return Some(Duration::ZERO),
            }
        };
        match cue.loop_mode {
            LoopMode::Once => Some(base),
            LoopMode::Count(n) => Some(base.saturating_mul(n.max(1))),
            LoopMode::Infinite => None,
        }
    }

    /// Gesamtlaufzeit einer Gruppe: Timeline = spätestes Ende eines Kindes,
    /// Sequential/Shuffle = Summe der Kinder (inkl. Pre-/Post-Wait) mal
    /// Durchgänge. `None`, wenn eine Länge unbekannt ist oder endlos.
    pub fn group_runtime(&self, group: &Cue) -> Option<Duration> {
        let armed = group.children.iter().filter(|c| c.is_armed);
        match group.group_mode {
            GroupMode::Timeline => armed
                .map(|c| Some(c.pre_wait + self.runtime_of(c)?))
                .try_fold(Duration::ZERO, |max, end| end.map(|e| max.max(e))),
            GroupMode::Sequential | GroupMode::Shuffle => {
                let pass = armed
                    .map(|c| Some(c.pre_wait + self.runtime_of(c)? + c.post_wait))
                    .try_fold(Duration::ZERO, |sum, d| d.map(|d| sum + d))?;
                match group.loop_mode {
                    LoopMode::Once => Some(pass),
                    LoopMode::Count(n) => Some(pass.saturating_mul(n.max(1))),
                    LoopMode::Infinite => None,
                }
            }
        }
    }

    /// Restzeit eines laufenden Cues (Gruppen: bis zum Ende der Gruppe).
    pub fn remaining_of(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type == CueType::Group {
            return self.group_remaining(cue);
        }
        match cue.status {
            CueStatus::Completed | CueStatus::Stopped | CueStatus::Error => Some(Duration::ZERO),
            CueStatus::Standby => Some(cue.pre_wait + self.runtime_of(cue)? + cue.post_wait),
            CueStatus::PreWait => Some(
                self.pre_wait_remaining(cue).unwrap_or(cue.pre_wait)
                    + self.runtime_of(cue)?
                    + cue.post_wait,
            ),
            CueStatus::PostWait => Some(cue.post_wait),
            _ => {
                let elapsed = self.elapsed_of(cue).unwrap_or_default();
                Some(self.runtime_of(cue)?.saturating_sub(elapsed) + cue.post_wait)
            }
        }
    }

    /// Gelaufene Zeit einer laufenden Gruppe (Gesamtlaufzeit − Restzeit).
    /// Ist die Laufzeit unbekannt (Endlos-Loop, Kind ohne Dauer), zählt die
    /// Wanduhr seit Start des aktuellen Durchgangs. `None` für andere Cues.
    pub fn group_elapsed(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type != CueType::Group || !cue.status.is_active() {
            return None;
        }
        let positional = match cue.group_mode {
            GroupMode::Sequential | GroupMode::Shuffle => self.sequence_position(cue),
            GroupMode::Timeline => self
                .group_runtime(cue)
                .zip(self.group_remaining(cue))
                .map(|(total, left)| total.saturating_sub(left)),
        };
        positional.or_else(|| self.group_clocks.get(&cue.id).map(GroupClock::elapsed))
    }

    /// Gearmte Kinder einer Gruppe in Spielreihenfolge (Shuffle: aktuelle Runde).
    fn armed_in_order(group: &Cue) -> Vec<&Cue> {
        if group.group_play_order.is_empty() || group.group_mode == GroupMode::Timeline {
            return group.children.iter().filter(|c| c.is_armed).collect();
        }
        group
            .group_play_order
            .iter()
            .filter_map(|id| group.children.iter().find(|c| c.id == *id))
            .filter(|c| c.is_armed)
            .collect()
    }

    /// Länge eines Durchgangs einer Gruppe für Anzeige und Scrubber:
    /// Sequential/Shuffle = Summe der Kinder (Pre-Wait + Laufzeit + Post-Wait;
    /// Kinder ohne Dauer zählen 0 und machen das Ende „offen"), Timeline =
    /// Gesamtlaufzeit. Rückgabe: (Länge, offen).
    pub fn group_pass_runtime(&self, group: &Cue) -> Option<(Duration, bool)> {
        match group.group_mode {
            GroupMode::Timeline => self.group_runtime(group).map(|d| (d, false)),
            GroupMode::Sequential | GroupMode::Shuffle => {
                let mut open = false;
                let total = Self::armed_in_order(group)
                    .into_iter()
                    .map(|c| {
                        let run = self.runtime_of(c);
                        open |= run.is_none();
                        c.pre_wait + run.unwrap_or_default() + c.post_wait
                    })
                    .sum();
                Some((total, open))
            }
        }
    }

    /// Position im aktuellen Durchgang einer Sequential/Shuffle-Gruppe:
    /// Fenster der Kinder davor + Fortschritt im laufenden Kind. `None`,
    /// wenn gerade kein Kind läuft.
    fn sequence_position(&self, group: &Cue) -> Option<Duration> {
        let mut start = Duration::ZERO;
        for child in Self::armed_in_order(group) {
            let run = self.runtime_of(child);
            if child.status.is_active() {
                let within = match child.status {
                    CueStatus::PreWait => child
                        .pre_wait
                        .saturating_sub(self.pre_wait_remaining(child).unwrap_or(child.pre_wait)),
                    CueStatus::PostWait => child.pre_wait + run.unwrap_or_default(),
                    _ if child.cue_type == CueType::Group => {
                        child.pre_wait + self.group_elapsed(child).unwrap_or_default()
                    }
                    _ => child.pre_wait + self.elapsed_of(child).unwrap_or_default(),
                };
                return Some(start + within);
            }
            start += child.pre_wait + run.unwrap_or_default() + child.post_wait;
        }
        None
    }

    /// Spult eine laufende Gruppe an `position` (im aktuellen Durchgang):
    /// das passende Kind startet bzw. springt mit (siehe `CueList::seek_group`).
    pub fn seek_group(&mut self, id: Uuid, position: Duration) {
        let mut runtimes = HashMap::new();
        if let Some(group) = self.carts.find_cue_any(id) {
            let mut stack: Vec<&Cue> = group.children.iter().collect();
            while let Some(cue) = stack.pop() {
                stack.extend(cue.children.iter());
                if let Some(run) = self.runtime_of(cue) {
                    runtimes.insert(cue.id, run);
                }
            }
        }
        let commands = self.carts.seek_group(id, position, &runtimes);
        self.dispatch(commands);
    }

    /// Hält die Wanduhren laufender Gruppen aktuell (jeden Frame): Start beim
    /// Aktivwerden, Einfrieren bei Pause, Neustart je Loop-Durchgang.
    fn sync_group_clocks(&mut self) {
        fn walk(cues: &[Cue], seen: &mut Vec<(Uuid, bool, u32)>) {
            for cue in cues {
                if cue.cue_type == CueType::Group {
                    if cue.status.is_active() {
                        let paused = cue.status == CueStatus::Paused;
                        seen.push((cue.id, paused, cue.group_iterations_done));
                    }
                    walk(&cue.children, seen);
                }
            }
        }
        let mut seen = Vec::new();
        for index in 0..self.carts.cart_count() {
            walk(self.carts.cart(index).cues(), &mut seen);
        }
        self.group_clocks
            .retain(|id, _| seen.iter().any(|(s, _, _)| s == id));
        for (id, paused, iteration) in seen {
            let clock = self
                .group_clocks
                .entry(id)
                .or_insert_with(|| GroupClock::start(iteration));
            if clock.iteration != iteration {
                *clock = GroupClock::start(iteration);
            }
            clock.set_paused(paused);
        }
    }

    /// Restzeit einer Gruppe: Timeline = das am längsten laufende Kind,
    /// Sequential/Shuffle = laufendes + wartende Kinder + übrige Durchgänge.
    fn group_remaining(&self, group: &Cue) -> Option<Duration> {
        if !group.status.is_active() {
            return match group.status {
                CueStatus::Standby => self.group_runtime(group),
                _ => Some(Duration::ZERO),
            };
        }
        let armed = group.children.iter().filter(|c| c.is_armed);
        match group.group_mode {
            GroupMode::Timeline => armed
                .map(|c| self.remaining_of(c))
                .try_fold(Duration::ZERO, |max, r| r.map(|r| max.max(r))),
            GroupMode::Sequential | GroupMode::Shuffle => {
                let pass = armed
                    .map(|c| self.remaining_of(c))
                    .try_fold(Duration::ZERO, |sum, r| r.map(|r| sum + r))?;
                let passes = match group.loop_mode {
                    LoopMode::Infinite => return None,
                    other => other.total_iterations(),
                };
                let left = passes.saturating_sub(group.group_iterations_done + 1);
                if left == 0 {
                    return Some(pass);
                }
                let full = armed_pass(self, group)?;
                Some(pass + full.saturating_mul(left))
            }
        }
    }

    /// Fade-Out am Ende: blendet laufende Gruppen mit Fade-Out die letzten
    /// Sekunden vor ihrem Ende aus (einmal je Lauf).
    fn fade_out_ending_groups(&mut self) {
        fn walk(app: &ShowApp, cues: &[Cue], out: &mut Vec<(Uuid, Vec<Uuid>, Duration)>) {
            for cue in cues {
                if cue.cue_type != CueType::Group {
                    continue;
                }
                if cue.status == CueStatus::Playing
                    && !cue.group_fade_out.is_zero()
                    && !app.groups_fading_out.contains(&cue.id)
                {
                    if let Some(left) = app
                        .group_remaining(cue)
                        .filter(|left| *left <= cue.group_fade_out)
                    {
                        let children = cue
                            .children
                            .iter()
                            .filter(|c| c.status.is_active())
                            .map(|c| c.id)
                            .collect();
                        out.push((cue.id, children, left));
                    }
                }
                walk(app, &cue.children, out);
            }
        }
        let mut ending = Vec::new();
        walk(self, self.carts.active().cues(), &mut ending);
        // Nicht mehr laufende Gruppen dürfen beim nächsten Lauf wieder faden.
        let carts = &self.carts;
        self.groups_fading_out.retain(|id| {
            carts
                .find_cue_any(*id)
                .is_some_and(|g| g.status == CueStatus::Playing)
        });
        let mut commands = Vec::new();
        for (group, children, left) in ending {
            self.groups_fading_out.insert(group);
            for child in children {
                commands.push(EngineCommand::Fade {
                    cue_id: Uuid::new_v4(),
                    target_cue: Some(child),
                    from: None,
                    volume: Some(0.0),
                    opacity: Some(0.0),
                    duration: left,
                    curve: crate::core::FadeCurve::Decibel,
                    stop_when_done: false,
                });
            }
        }
        self.dispatch(commands);
    }

    /// Elapsed-Zeit eines aktiven Cues (Playing: laufend akkumuliert,
    /// Paused: akkumulierter Wert bis zur Pause).
    pub fn elapsed_of(&self, cue: &Cue) -> Option<Duration> {
        match cue.status {
            CueStatus::Playing => {
                let banked = self.banked.get(&cue.id).copied().unwrap_or_default();
                self.started_at
                    .get(&cue.id)
                    .map(|start| banked + start.elapsed())
            }
            CueStatus::Paused => self.banked.get(&cue.id).copied(),
            _ => None,
        }
    }

    fn note_started(&mut self, id: Uuid) {
        self.started_at.insert(id, Instant::now());
    }

    fn note_paused(&mut self, id: Uuid) {
        if let Some(start) = self.started_at.remove(&id) {
            *self.banked.entry(id).or_default() += start.elapsed();
        }
    }

    fn note_resumed(&mut self, id: Uuid) {
        self.started_at.insert(id, Instant::now());
    }

    fn note_finished(&mut self, id: Uuid) {
        self.note_paused(id);
        self.banked.remove(&id);
    }

    fn clear_timing(&mut self) {
        self.started_at.clear();
        self.banked.clear();
        self.prewait_started.clear();
    }

    // ------------------------------------------------------------------
    // Persistenz (File-Menü)
    // ------------------------------------------------------------------

    /// Wechselt das Audio-Ausgabegerät (`None` = System-Standard). Übernommen
    /// wird es erst, wenn die Engine `AudioOutputChanged` meldet; schlägt der
    /// Wechsel fehl, bleibt das bisherige Gerät aktiv und der Footer zeigt den
    /// Fehler.
    pub fn set_audio_output(&mut self, device: Option<String>) {
        if device != self.audio_output {
            self.dispatch(vec![EngineCommand::SetAudioOutput { device }]);
        }
    }

    /// Übernimmt die Kanal-Zuordnung (Matrix: Kanal → mehrere Geräte-Ausgänge)
    /// und meldet sie an die Engine.
    pub fn set_audio_patch(&mut self, mut patch: crate::core::AudioPatch) {
        patch.migrate_legacy();
        self.audio_patch = patch.clone();
        self.dispatch(vec![EngineCommand::SetAudioPatch {
            patch: Box::new(patch),
        }]);
    }

    /// Aktives Audio-Ausgabegerät (`None` = System-Standard).
    pub fn audio_output(&self) -> Option<&str> {
        self.audio_output.as_deref()
    }

    /// Die Show als Dokument (wie sie gespeichert wird).
    fn show_document(&self) -> ShowDocument {
        ShowDocument {
            name: self.show_name.clone(),
            // Laufende Sequential-Gruppen zusammengesetzt speichern.
            carts: self.carts.clone(),
            stages: self.stages.clone(),
            routes: self.routes.clone(),
            screens: self.screens.clone(),
            audio_output: self.audio_output.clone(),
            audio_patch: self.audio_patch.clone(),
            panic_duration_ms: self.panic_duration.as_millis() as u64,
            layouts: Some(self.mode_layouts()),
            output_mode: self.show_output_mode,
            dmx_remote: self.dmx_remote.clone(),
            timecode: self.timecode.clone(),
        }
    }

    /// Inhalt der Show ohne Laufzeit-Zustand (Status, Playhead, Auswahl) –
    /// Grundlage für „ungespeicherte Änderungen“.
    fn edit_snapshot(&self) -> String {
        fn settle(cue: &mut Cue) {
            cue.status = CueStatus::Standby;
            cue.group_iterations_done = 0;
            cue.jump_done = 0;
            cue.children.iter_mut().for_each(settle);
        }
        let mut doc = self.show_document();
        for i in 0..doc.carts.cart_count() {
            let cart = doc.carts.cart_mut(i);
            cart.cues_mut().iter_mut().for_each(settle);
            cart.set_cursor(0);
            cart.select(None);
        }
        doc.to_json().unwrap_or_default()
    }

    /// Aktueller Stand gilt als gespeichert.
    fn mark_saved(&mut self) {
        self.saved_snapshot = Some(self.edit_snapshot());
    }

    /// Hat die Show Änderungen seit dem letzten Speichern/Öffnen?
    pub fn has_unsaved_changes(&self) -> bool {
        self.saved_snapshot
            .as_ref()
            .is_none_or(|saved| *saved != self.edit_snapshot())
    }

    /// Speichert die Show als JSON-Datei (`.kuhplay`).
    pub fn save_show(&mut self, path: &Path) {
        let mut doc = self.show_document();
        // Medien im Ordner der Show relativ speichern (portabler Show-Ordner).
        if let Some(base) = path.parent() {
            doc.make_paths_relative(base);
        }
        let result = doc
            .to_json()
            .and_then(|json| std::fs::write(path, json).map_err(crate::core::ShowError::from));
        match result {
            Ok(()) => {
                self.current_file = Some(path.to_path_buf());
                self.last_error = None;
                self.mark_saved();
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
                tracing::error!(%err, "failed to save show");
            }
        }
    }

    /// Lädt eine Show aus einer JSON-Datei.
    pub fn load_show(&mut self, path: &Path) -> ShowResult<()> {
        let json = std::fs::read_to_string(path)?;
        let mut doc = ShowDocument::from_json(&json)?;
        // Relative Medienpfade (Show-Ordner, Export mit Medien) auflösen.
        if let Some(base) = path.parent() {
            doc.resolve_paths(base);
        }
        // Alte Shows (Screens/Stage.screen) migrieren: Routen + Regionen.
        // Vor der Übernahme der Felder, damit `doc` noch ganz ist.
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        doc.migrate_legacy_screens(&displays);
        // Device-Referenzen gegen die Displays DIESES Rechners auflösen
        // (alte IDs können sich geändert haben).
        let _ = doc.routes.resolve_device_refs(&displays);
        self.show_name = doc.name;
        self.carts = doc.carts;
        // Laufzustände gehören nicht in die Datei: Eine mitten im Lauf
        // gespeicherte Show öffnet sonst mit „Playing"-Cues, die nichts
        // abspielen (und die ein GO nicht mehr startet).
        for index in 0..self.carts.cart_count() {
            for cue in self.carts.cart_mut(index).cues_mut() {
                cue.reset_status_recursive();
                cue.reset_jump_counters();
            }
        }
        // Stages + Screens übernehmen; bei leeren Defaults neu aufbauen.
        self.stages = if doc.stages.is_empty() {
            StageManager::new()
        } else {
            doc.stages.clone()
        };
        // Alte Shows: Stage-Crop, Stage-Edge und Extra-Placements gibt es nicht mehr.
        for stage in self.stages.stages_mut() {
            stage.crop = None;
            stage.edge = crate::core::EdgeBlend::ZERO;
            stage.placements.clear();
        }
        self.routes = doc.routes.clone();
        // Key/Fill alter Shows: Key ist jetzt eine eigene Region.
        for stage in self.stages.stages_mut() {
            if let Some(key_route) = stage.migrate_key_fill() {
                if let Some(route) = self.routes.find_mut(key_route) {
                    route.alpha = true;
                }
            }
            for region in &mut stage.regions {
                let is_key = region
                    .route
                    .and_then(|id| self.routes.find(id))
                    .is_some_and(|route| route.alpha);
                region.key = is_key;
            }
        }
        self.screens = if doc.screens.is_empty() {
            ScreenManager::from_displays(&self.displays)
        } else {
            doc.screens.clone()
        };
        self.set_audio_output(doc.audio_output);
        self.set_audio_patch(doc.audio_patch);
        self.panic_duration = Duration::from_millis(doc.panic_duration_ms);
        // Sichtbare Bereiche der Show (je Modus); ältere Shows: wie bisher.
        self.layouts = doc
            .layouts
            .unwrap_or_else(|| crate::core::ModeLayouts::both(self.panel_layout()));
        let layout = self.layouts.get(self.show_mode);
        self.apply_panel_layout(layout);
        self.stage_windows.clear();
        self.dmx_remote = doc.dmx_remote.clone();
        self.set_timecode_config(doc.timecode.clone());
        // Gespeicherte Ausgabe (Vollbild/Vorschau/Off) wiederherstellen.
        self.show_output_mode = doc.output_mode;
        if let Some(mode) = doc.output_mode {
            self.apply_saved_output_mode(mode);
        }
        // Alle Stages an die Engine melden.
        for stage in self.stages.stages().to_vec() {
            self.configure_stage(stage);
        }
        self.configure_routes();
        self.fit_regions_to_aspect();
        self.current_file = Some(path.to_path_buf());
        self.clear_timing();
        self.last_error = None;
        self.mark_saved();
        Ok(())
    }

    /// Neue leere Show (File → New Show).
    pub fn new_show(&mut self) {
        self.panic_duration = Duration::from_millis(crate::core::DEFAULT_PANIC_DURATION_MS);
        self.set_audio_output(None);
        self.set_audio_patch(crate::core::AudioPatch::default());
        self.carts = CartManager::new();
        self.stages = StageManager::new();
        self.screens = ScreenManager::from_displays(&self.displays);
        self.setup_default_routes();
        self.stage_windows.clear();
        self.show_output_mode = None;
        self.dmx_remote = Default::default();
        self.set_timecode_config(Default::default());
        // Default-Stages an die Engine melden.
        for stage in self.stages.stages().to_vec() {
            self.configure_stage(stage);
        }
        self.configure_routes();
        self.show_name = "Untitled Show".to_string();
        self.current_file = None;
        self.show_mode = false;
        self.clear_timing();
        self.mark_saved();
    }

    /// Öffnet den nativen Datei-Dialog und lädt die gewählte Show.
    ///
    /// **Hinweis:** `rfd` blockiert kurz den UI-Thread (macOS: native Dialoge
    /// laufen auf dem Main-Thread); die Engine arbeitet weiter.
    pub fn open_show_dialog(&mut self, _ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("KuhPlay Show", &["kuhplay", "json"])
            .set_title("Open Show")
            .pick_file()
        {
            if let Err(err) = self.load_show(&path) {
                self.last_error = Some(err.to_string());
                tracing::error!(%err, "failed to load show");
            }
        }
    }

    /// Speichert die Show; ohne geöffnete Datei → „Save As"-Dialog.
    pub fn save_show_dialog(&mut self, ctx: &egui::Context) {
        if let Some(path) = &self.current_file {
            let path = path.clone();
            self.save_show(&path);
        } else {
            self.save_show_as_dialog(ctx);
        }
    }

    /// Öffnet den „Save As"-Dialog und speichert die Show.
    pub fn save_show_as_dialog(&mut self, _ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("KuhPlay Show", &["kuhplay", "json"])
            .set_title("Save Show As")
            .set_file_name(format!("{}.kuhplay", self.show_name))
            .save_file()
        {
            self.save_show(&path);
        }
    }

    /// Schließen mit ungespeicherten Änderungen: erst nachfragen (Speichern /
    /// Nicht speichern / Abbrechen). Gilt für Fenster-Schließen und ⌘Q.
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && !self.close_confirmed && self.has_unsaved_changes() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_prompt = true;
        }
        if !self.close_prompt {
            return;
        }
        let mut choice = None;
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!(
                    "Save changes to \"{}\" before closing?",
                    self.show_name
                ));
                ui.add_space(theme::size::SPACE_MEDIUM);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        choice = Some(CloseChoice::Save);
                    }
                    if ui.button("Don't Save").clicked() {
                        choice = Some(CloseChoice::Discard);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(CloseChoice::Cancel);
                    }
                });
            });
        match choice {
            Some(CloseChoice::Save) => {
                // Ohne Datei fragt „Save As“; abgebrochen → Nachfrage bleibt.
                self.save_show_dialog(ctx);
                if !self.has_unsaved_changes() {
                    self.close_now(ctx);
                }
            }
            Some(CloseChoice::Discard) => self.close_now(ctx),
            Some(CloseChoice::Cancel) => self.close_prompt = false,
            None => {}
        }
    }

    fn close_now(&mut self, ctx: &egui::Context) {
        self.close_prompt = false;
        self.close_confirmed = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// „Export Show with Media…“: legt einen Ordner mit Show-Datei und allen
    /// verwendeten Medien (Unterordner `Media`) an – für Backups und andere
    /// Rechner. Die Pfade in der exportierten Show zeigen auf `Media/…`. Die
    /// geöffnete Show bleibt unverändert.
    pub fn export_show_with_media_dialog(&mut self) {
        let Some(picked) = rfd::FileDialog::new()
            .set_title("Export Show with Media")
            .set_file_name(&self.show_name)
            .save_file()
        else {
            return;
        };
        match self.export_show_with_media(&picked) {
            Ok(report) => {
                self.last_error = (!report.missing.is_empty()).then(|| {
                    format!(
                        "Exported {} files to {} – missing: {}",
                        report.copied,
                        report.folder.display(),
                        report.missing.join(", ")
                    )
                });
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open")
                    .arg(&report.folder)
                    .spawn();
            }
            Err(err) => self.last_error = Some(format!("Export failed: {err}")),
        }
    }

    /// Export in den Ordner `picked` (ohne Endung): `<Ordner>/<Name>.kuhplay`
    /// und `<Ordner>/Media/`. Gleiche Dateien werden nur einmal kopiert,
    /// Namenskonflikte bekommen eine Nummer.
    pub fn export_show_with_media(&mut self, picked: &Path) -> Result<ExportReport, String> {
        let folder = picked.with_extension("");
        let stem = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Show".to_string());
        let media = folder.join("Media");
        std::fs::create_dir_all(&media).map_err(|e| e.to_string())?;
        let mut doc = self.show_document();
        let mut copied: HashMap<PathBuf, PathBuf> = HashMap::new();
        let mut used: HashSet<String> = HashSet::new();
        let mut missing = Vec::new();
        let mut errors = Vec::new();
        doc.for_each_media_path(&mut |path| {
            let source = path.clone();
            if let Some(rel) = copied.get(&source) {
                *path = rel.clone();
                return;
            }
            if !source.is_file() {
                missing.push(source.display().to_string());
                return;
            }
            let name = source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "media".to_string());
            let mut unique = name.clone();
            let mut n = 2;
            while !used.insert(unique.to_lowercase()) {
                let p = Path::new(&name);
                let stem = p
                    .file_stem()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                unique = match p.extension() {
                    Some(ext) => format!("{stem} {n}.{}", ext.to_string_lossy()),
                    None => format!("{stem} {n}"),
                };
                n += 1;
            }
            match std::fs::copy(&source, media.join(&unique)) {
                Ok(_) => {
                    // Immer „/" – die Show soll auf jedem System laden.
                    let rel = PathBuf::from(format!("Media/{unique}"));
                    copied.insert(source, rel.clone());
                    *path = rel;
                }
                Err(e) => errors.push(format!("{}: {e}", source.display())),
            }
        });
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        let json = doc.to_json().map_err(|e| e.to_string())?;
        std::fs::write(folder.join(format!("{stem}.kuhplay")), json).map_err(|e| e.to_string())?;
        Ok(ExportReport {
            folder,
            copied: copied.len(),
            missing,
        })
    }

    /// Beendet die App (⌘Q / File → Quit).
    pub fn quit(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    // ------------------------------------------------------------------
    // Engine-Kommunikation
    // ------------------------------------------------------------------

    /// Sendet Commands an die Engine (non-blocking; Fehler werden geloggt,
    /// nie gepanict – Live-Betrieb). Im Audition-Mode werden Stage-Ziele
    /// aus Video-Commands entfernt (siehe [`Self::apply_audition`]).
    pub fn dispatch(&mut self, commands: Vec<EngineCommand>) {
        for command in commands {
            // Timecode-Generator gehört der App, nicht der Engine.
            if let EngineCommand::TimecodeGenerator { action } = command {
                self.timecode_action(action);
                continue;
            }
            // Load/Unload: die App führt die Vorlade-Menge (Load-Cues halten
            // ihre Ziele samt Gruppen-Kindern mit Startposition und Routing
            // fest, siehe `update_preloads`).
            match &command {
                EngineCommand::Load { cue_id, .. } => {
                    let targets: Vec<Uuid> = self
                        .carts
                        .find_cue_any(*cue_id)
                        .map(|c| {
                            media_items_of(c, false)
                                .into_iter()
                                .map(|(i, _)| i.cue_id)
                                .collect()
                        })
                        .unwrap_or_default();
                    if !targets.is_empty() {
                        self.pinned_loads.extend(targets);
                        continue;
                    }
                }
                EngineCommand::Unload { cue_id } => {
                    match cue_id {
                        Some(id) => {
                            let ids: Vec<Uuid> = self
                                .carts
                                .find_cue_any(*id)
                                .map(|c| {
                                    media_items_of(c, false)
                                        .into_iter()
                                        .map(|(i, _)| i.cue_id)
                                        .collect()
                                })
                                .unwrap_or_else(|| vec![*id]);
                            for id in ids {
                                self.pinned_loads.remove(&id);
                            }
                        }
                        None => self.pinned_loads.clear(),
                    }
                    // Danach neu abgleichen (der Playhead-Bereich lädt wieder).
                    self.preload_sent.clear();
                }
                _ => {}
            }
            let command = self.apply_audition(command);
            // Fades melden kein `Started` (keine Pre-Wait-Phase in der
            // Engine) – Startzeit hier setzen, sonst fehlt die Restzeit.
            if let EngineCommand::Fade { cue_id, .. } = &command {
                self.note_started(*cue_id);
            }
            // Das Standbild am Ende ist eine Eigenschaft des Cues, nicht des Starts.
            let hold = match &command {
                EngineCommand::Play { cue_id, .. }
                | EngineCommand::PlaySlideShow { cue_id, .. } => self
                    .carts
                    .find_cue_any(*cue_id)
                    .is_some_and(|c| c.hold_last_frame)
                    .then_some(*cue_id),
                _ => None,
            };
            // Load to Time (⌘T): Start an der geladenen Stelle.
            let load_to = match &command {
                EngineCommand::Play { cue_id, .. } => {
                    self.load_to
                        .remove(cue_id)
                        .map(|position| EngineCommand::Seek {
                            cue_id: *cue_id,
                            position,
                        })
                }
                _ => None,
            };
            let mut outgoing = vec![command];
            outgoing.extend(load_to);
            outgoing.extend(hold.map(|cue_id| EngineCommand::HoldLastFrame { cue_id }));
            for command in outgoing {
                if let Err(err) = self.engine.send(command) {
                    self.last_error = Some(err.to_string());
                    tracing::error!("failed to dispatch engine command: {err}");
                }
            }
        }
    }

    /// Steht noch das letzte Bild dieses Cues?
    pub fn is_holding(&self, id: Uuid) -> bool {
        self.holding.contains(&id)
    }

    /// Audition-Mode („Workspace → Audition Mode"): Video-Cues spielen
    /// ohne Stage-Ziel – das Bild landet nicht auf einer Stage, Audio bleibt
    /// unverändert (Audio-Play ignoriert `stage` in der Engine ohnehin).
    pub fn set_audition_mode(&mut self, enabled: bool) {
        self.audition_mode = enabled;
        self.remote_dirty = true;
    }

    /// Entfernt im Audition-Mode das Stage-Ziel aus Video-Commands
    /// (`Play`, `PlayHtml`, `PlaySlideShow`); alle anderen Commands bleiben.
    pub fn apply_audition(&self, command: EngineCommand) -> EngineCommand {
        if !self.audition_mode {
            return command;
        }
        match command {
            EngineCommand::Play {
                cue_id,
                path,
                duration,
                pre_wait,
                post_wait,
                loop_mode,
                slices,
                route,
                timecode_in,
                stage: _,
                layer,
                surface,
                in_point,
                out_point,
            } => EngineCommand::Play {
                cue_id,
                path,
                duration,
                pre_wait,
                post_wait,
                loop_mode,
                slices,
                route,
                timecode_in,
                stage: None,
                layer,
                surface,
                in_point,
                out_point,
            },
            EngineCommand::PlayHtml {
                cue_id,
                source,
                stage: _,
                layer,
                duration,
                pre_wait,
                post_wait,
            } => EngineCommand::PlayHtml {
                cue_id,
                source,
                stage: None,
                layer,
                duration,
                pre_wait,
                post_wait,
            },
            EngineCommand::PlaySlideShow {
                cue_id,
                show,
                stage: _,
                layer,
                duration,
                pre_wait,
                post_wait,
                surface,
            } => EngineCommand::PlaySlideShow {
                cue_id,
                show,
                stage: None,
                layer,
                duration,
                pre_wait,
                post_wait,
                surface,
            },
            other => other,
        }
    }

    /// HTML5-Cue-Ziele des aktiven Carts (für HTML-Data-Cues im Inspector).
    /// Felddefinition des Templates eines HTML-Cues (`None` = Template
    /// beschreibt keine Daten; `Some(Err)` = Definition kaputt).
    pub fn template_schema_of(
        &self,
        html_cue: Uuid,
    ) -> Option<Result<crate::core::html_template::TemplateSchema, String>> {
        use crate::core::html_template::TemplateSchema;
        use crate::core::HtmlSource;
        let cue = self.carts.find_cue_any(html_cue)?;
        match cue.html_source.as_ref()? {
            HtmlSource::File(path) => self.template_schemas.for_file(path),
            HtmlSource::Url(url) => {
                // file://…/seite.html?view=x → Datei ohne Query/Fragment.
                let path = url.strip_prefix("file://")?;
                let path = path.split(['?', '#']).next().unwrap_or(path);
                self.template_schemas
                    .for_file(Path::new(&path.replace("%20", " ")))
            }
            HtmlSource::Inline(html) => TemplateSchema::from_html(html),
        }
    }

    pub fn html_targets(&self) -> Vec<(Uuid, String)> {
        self.carts
            .active()
            .cues()
            .iter()
            .filter(|c| c.cue_type == CueType::Html)
            .map(|c| (c.id, format!("{}  {}", c.number, c.name)))
            .collect()
    }

    // ------------------------------------------------------------------
    // Engine-Events → Domain-Status (+ Timing-Hooks + Auto-Follow)
    // ------------------------------------------------------------------

    /// `true`, wenn CoreMIDI den MIDI-Client abgelehnt hat.
    pub(super) fn midi_init_failed(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.midi_init_failed)
    }

    /// Aktueller PIN der Web-Remote (`None` = keine Anmeldung).
    pub(super) fn web_pin(&self) -> Option<String> {
        self.remote
            .as_ref()
            .and_then(|remote| remote.web_auth.pin())
    }

    /// Setzt einen neuen PIN, speichert ihn und meldet alle Browser ab.
    pub(super) fn set_web_pin(&mut self, pin: String) {
        if let Err(e) = crate::remote::web::save_pin(&pin) {
            self.last_error = Some(format!("Could not save the PIN: {e}"));
        }
        if let Some(remote) = &self.remote {
            remote.web_auth.set_pin(pin);
        }
    }

    /// `true`, wenn ein MIDI-Input-Device verbunden ist.
    pub(super) fn midi_connected(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote._midi_guard.is_some())
    }

    /// Non-blocking Poll der Engine-Events → Status-Updates (über alle Carts,
    /// da Engine-Events auch Cues in nicht-aktiven Carts betreffen).
    /// Public für headless GUI-Tests (tests/gui_interaction.rs).
    /// `true`, wenn in irgendeinem Cart ein Cue aktiv ist
    /// (Pre-Wait/Playing/Paused/Post-Wait) – steuert den Repaint-Takt.
    pub fn any_cue_running(&self) -> bool {
        (0..self.carts.cart_count()).any(|i| self.carts.cart(i).running_count() > 0)
    }

    /// Hält die Medien der nächsten Cues startbereit, damit sie beim GO ohne
    /// Ladeverzögerung loslaufen (Video: ffmpeg pausiert auf dem ersten
    /// Bild; Audio/Tonspur: Datei offen, Anfang dekodiert). Vorgeladen wird:
    ///
    /// 1. Load-Cues und Cues mit „Keep Preloaded" (immer, ohne Obergrenze),
    /// 2. Cues, deren Timecode- oder Uhrzeit-Trigger in den nächsten
    ///    [`PRELOAD_TRIGGER_AHEAD`] fällig wird,
    /// 3. die nächsten [`PRELOAD_GOS`] GOs ab dem Playhead – mit allen
    ///    Medien darin (Gruppen-Kinder, Auto-Continue-/Follow-Ketten).
    ///
    /// Punkt 2 und 3 sind begrenzt ([`PRELOAD_MAX_VIDEO`] /
    /// [`PRELOAD_MAX_AUDIO`]); alles andere wird freigegeben, lange
    /// Cuelists belegen also keinen Speicher.
    pub fn update_preloads(&mut self) {
        let items = self.wanted_preloads();
        if items == self.preload_sent {
            return;
        }
        self.preload_wanted = items.iter().map(|i| i.cue_id).collect();
        self.preload_sent = items.clone();
        self.dispatch(vec![EngineCommand::Preload { items }]);
    }

    /// Die Menge der Cues, die gerade vorgeladen sein sollen (siehe
    /// [`Self::update_preloads`]).
    pub fn wanted_preloads(&self) -> Vec<crate::engine::PreloadItem> {
        use crate::core::CueTrigger;
        let mut items: Vec<crate::engine::PreloadItem> = Vec::new();
        let mut seen: HashSet<Uuid> = HashSet::new();
        let (mut videos, mut audios) = (0usize, 0usize);
        // `limited`: zählt gegen die Obergrenze; Rückgabe false = voll.
        // `limited`: zählt gegen die Obergrenze (automatisch). Automatisch
        // überspringt Cues mit Vorladen „Off"; Load-Cues laden sie trotzdem.
        let mut add = |cue: &Cue, limited: bool| -> bool {
            let found = if limited {
                preload_items_of(cue)
            } else {
                media_items_of(cue, false)
            };
            for (item, video) in found {
                if seen.contains(&item.cue_id) {
                    continue;
                }
                if limited {
                    let (count, max) = if video {
                        (&mut videos, PRELOAD_MAX_VIDEO)
                    } else {
                        (&mut audios, PRELOAD_MAX_AUDIO)
                    };
                    if *count >= max {
                        continue;
                    }
                    *count += 1;
                }
                seen.insert(item.cue_id);
                items.push(item);
            }
            videos < PRELOAD_MAX_VIDEO || audios < PRELOAD_MAX_AUDIO
        };
        let idle = |c: &Cue| c.is_armed && !c.status.is_active();

        // 1. Ausdrücklich festgehalten: Vorladen „Always" und Load-Cues.
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                let mut stack = vec![cue];
                while let Some(c) = stack.pop() {
                    stack.extend(c.children.iter());
                    if c.status.is_active() {
                        continue;
                    }
                    if self.pinned_loads.contains(&c.id) {
                        add(c, false);
                    } else if c.preload == crate::core::PreloadMode::Always {
                        for (item, _) in preload_items_of(c) {
                            if let Some(media) = self.carts.find_cue_any(item.cue_id) {
                                add(media, false);
                            }
                        }
                    }
                }
            }
        }

        // 2. Trigger, die als Nächstes fällig werden. Timecode: steht er,
        //    ist der nächste Trigger-Zeitpunkt (alle Cues darauf) bereit,
        //    sobald er losläuft; läuft er, zusätzlich alles in den nächsten
        //    PRELOAD_TRIGGER_AHEAD. Uhrzeit-Trigger: im selben Vorlauf.
        let timecode = self.timecode_reference();
        let wall_now = std::time::SystemTime::now();
        let mut tc_cues: Vec<(f64, &Cue)> = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if !idle(cue) {
                    continue;
                }
                for trigger in &cue.triggers {
                    match trigger {
                        CueTrigger::Timecode(at) => {
                            if let Some((now, _)) = timecode.filter(|(now, _)| !now.reached(*at)) {
                                tc_cues.push((at.label_seconds() - now.label_seconds(), cue));
                            }
                        }
                        CueTrigger::Clock(ct) => {
                            if ct
                                .next_after(wall_now)
                                .is_some_and(|at| at <= wall_now + PRELOAD_TRIGGER_AHEAD)
                            {
                                add(cue, true);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        tc_cues.sort_by(|a, b| a.0.total_cmp(&b.0));
        let next_at = tc_cues.first().map(|(ahead, _)| *ahead);
        let running = timecode.is_some_and(|(_, running)| running);
        let window = PRELOAD_TRIGGER_AHEAD.as_secs_f64();
        for (ahead, cue) in tc_cues {
            // Gleicher Zeitpunkt wie der nächste (auf ~1 Frame genau) oder,
            // bei laufendem Timecode, im Vorlauf.
            let is_next = next_at.is_some_and(|n| ahead - n < 0.02);
            if is_next || (running && ahead <= window) {
                add(cue, true);
            } else {
                break;
            }
        }

        // 3. Die nächsten GOs ab dem Playhead.
        let list = self.carts.active();
        let mut gos = 0;
        let mut chained = false;
        for cue in list.cues().iter().skip(list.cursor()) {
            if !idle(cue) {
                chained = false;
                continue;
            }
            if !chained {
                if gos == PRELOAD_GOS {
                    break;
                }
                gos += 1;
            }
            if !add(cue, true) {
                break;
            }
            // Auto-Continue/-Follow: der nächste Cue gehört zum selben GO.
            chained = cue.continue_mode != crate::core::ContinueMode::Off;
        }
        // Load to Time: ab der geladenen Stelle vorladen (wie der Start).
        for item in &mut items {
            if let Some(at) = self.load_to.get(&item.cue_id) {
                item.seek += *at;
            }
        }
        items
    }

    /// Wo der Timecode für die Trigger gerade steht und ob er läuft:
    /// eingehender Timecode (läuft, wenn in der letzten Sekunde empfangen;
    /// hochgerechnet auf jetzt), sonst der Generator, wenn die Cues ihm
    /// folgen, sonst der zuletzt empfangene Wert (steht).
    pub fn timecode_reference(&self) -> Option<(crate::core::Timecode, bool)> {
        if let Some((tc, at)) = self.last_timecode {
            let age = at.elapsed();
            if age < Duration::from_secs(1) {
                let ahead = crate::core::Timecode::from_duration(age, tc.fps);
                return Some((tc.add_frames(ahead.frames), true));
            }
        }
        if self.timecode.follow_generator {
            return Some(self.generator_timecode());
        }
        self.last_timecode.map(|(tc, _)| (tc, false))
    }

    /// Lädt der Cue gerade vor (angefordert, noch nicht bereit)?
    pub fn is_preloading(&self, cue_id: Uuid) -> bool {
        self.preload_wanted.contains(&cue_id) && !self.loaded_cues.contains(&cue_id)
    }

    /// Feuert Clock-Trigger (Datum+Uhrzeit one-shot; Uhrzeit+Wochentage
    /// wiederkehrend), deren Zeitpunkt seit der letzten Prüfung erreicht ist.
    pub fn fire_clock_triggers(&mut self) {
        self.fire_clock_triggers_at(std::time::SystemTime::now());
    }

    /// Wie [`Self::fire_clock_triggers`] mit vorgegebener Uhrzeit (Tests).
    /// Feuert genau die Zeitpunkte im Fenster (letzte Prüfung, `now`] – ein
    /// Termin, der beim Öffnen der Show schon vorbei ist, feuert also nicht.
    pub fn fire_clock_triggers_at(&mut self, now: std::time::SystemTime) {
        use crate::core::CueTrigger;
        let Some(last) = self.clock_last_check.replace(now) else {
            return; // erste Prüfung: nur Startpunkt merken
        };
        if now <= last {
            return; // Uhr steht oder wurde zurückgestellt
        }
        // Uhrzeit erreicht = GO auf diesen Cue: Playhead dorthin und GO (mit
        // Kill-Switch/„Vorherige beenden", Playhead rückt weiter). Der Cue
        // darf schon gespielt haben – das Setzen des Playheads macht ihn
        // wieder bereit. Cues anderer Carts starten direkt.
        let due = |t: &CueTrigger| match t {
            CueTrigger::Clock(ct) => ct.next_after(last).is_some_and(|at| at <= now),
            _ => false,
        };
        let mut fire: Vec<(usize, Uuid)> = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if cue.triggers.iter().any(due) {
                    fire.push((ci, cue.id));
                }
            }
        }
        for (ci, id) in fire {
            let index = self.carts.cart(ci).index_of_id(id);
            match index {
                Some(index) if ci == self.carts.active_index() => {
                    let running = self.carts.active().cues()[index].status.is_active();
                    if !running {
                        self.carts.set_cursor(index);
                        self.go_now();
                    }
                }
                _ => {
                    let cmds = self.carts.cart_mut(ci).trigger_id(id);
                    self.dispatch(cmds);
                }
            }
        }
    }

    /// Feuert Timecode-/MIDI-/Hotkey-/OSC-Trigger, die `match` erfüllen – in
    /// dem Cart, zu dem der Cue gehört.
    pub fn fire_matching_triggers(&mut self, pred: impl Fn(&crate::core::CueTrigger) -> bool) {
        let mut fire: Vec<(usize, Uuid)> = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if cue.triggers.iter().any(&pred) {
                    fire.push((ci, cue.id));
                }
            }
        }
        for (ci, id) in fire {
            let cmds = self.carts.cart_mut(ci).trigger_id(id);
            self.dispatch(cmds);
        }
    }

    /// Pollt Engine-Events. Rückgabe: `true`, wenn mindestens ein Event anlag
    /// (dann ist ein sofortiges Repaint sinnvoll – siehe `update`).
    pub fn poll_engine_events(&mut self) -> bool {
        let mut got_event = false;
        if self
            .panic_deadline
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            self.panic_now();
        }
        self.finish_selected_panic();
        while let Some(event) = self.engine.try_recv_event() {
            got_event = true;
            if let EngineEvent::Started { cue_id, .. }
            | EngineEvent::Finished { cue_id }
            | EngineEvent::PostWaitElapsed { cue_id } = &event
            {
                if self.panic_fade_ids.contains(cue_id) {
                    continue;
                }
                self.loaded_cues.remove(cue_id);
            }
            if let EngineEvent::Loaded { cue_id } = &event {
                self.loaded_cues.insert(*cue_id);
            }
            if let EngineEvent::Unloaded { cue_id } = &event {
                self.loaded_cues.remove(cue_id);
            }
            // Ein Load-Cue hält nur bis zum Start fest (wie QLab).
            if let EngineEvent::Started { cue_id, .. } = &event {
                self.pinned_loads.remove(cue_id);
            }
            match event {
                EngineEvent::Started { cue_id, duration } => {
                    // Auto-Follow feuert beim Start.
                    self.apply_status_with_follow(cue_id, CueStatus::Playing);
                    self.note_started(cue_id);
                    if let Some(d) = duration {
                        self.media_durations.insert(cue_id, d);
                    }
                    let (number, name) = self.cue_label(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueStarted {
                        id: cue_id,
                        number,
                        name,
                    });
                    self.remote_dirty = true;
                }
                EngineEvent::Paused { cue_id } => {
                    self.apply_status(cue_id, CueStatus::Paused);
                    self.note_paused(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CuePaused { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::Resumed { cue_id } => {
                    self.apply_status(cue_id, CueStatus::Playing);
                    self.note_resumed(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueResumed { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::Finished { cue_id } => {
                    // Post-Wait-Phase oder direkt Completed (je nach Cue).
                    // Über alle Carts gesucht (Engine-Events betreffen auch
                    // Cues in nicht-aktiven Carts).
                    let post_wait = self
                        .carts
                        .find_cue_any(cue_id)
                        .map(|c| c.post_wait)
                        .unwrap_or_default();
                    let target = if post_wait > Duration::ZERO {
                        CueStatus::PostWait
                    } else {
                        CueStatus::Completed
                    };
                    self.apply_status_with_follow(cue_id, target);
                    if target == CueStatus::Completed {
                        self.note_finished(cue_id);
                    }
                    self.broadcast_remote_event(RemoteEvent::CueFinished { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::PostWaitElapsed { cue_id } => {
                    self.apply_status_with_follow(cue_id, CueStatus::Completed);
                    self.note_finished(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueFinished { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::FrameHeld { cue_id } => {
                    self.holding.insert(cue_id);
                    self.remote_dirty = true;
                }
                EngineEvent::HoldEnded { cue_id } => {
                    self.holding.remove(&cue_id);
                    self.remote_dirty = true;
                }
                EngineEvent::Stopped { cue_id } => {
                    self.apply_status(cue_id, CueStatus::Stopped);
                    self.note_finished(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueStopped { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::AudioOutputChanged { device } => {
                    self.audio_output = device;
                }
                EngineEvent::Error { cue_id, message } => {
                    if let Some(id) = cue_id {
                        // Mit Follow: ein kaputtes Kind einer Play-through-Gruppe
                        // wird übersprungen, statt die Gruppe anzuhalten.
                        self.apply_status_with_follow(id, CueStatus::Error);
                        self.note_finished(id);
                        self.broadcast_remote_event(RemoteEvent::CueError {
                            id,
                            message: message.clone(),
                        });
                    }
                    self.last_error = Some(message);
                    self.remote_dirty = true;
                }
                EngineEvent::HtmlLoaded { cue_id } => {
                    tracing::debug!(%cue_id, "html5 webview instance loaded");
                }
                EngineEvent::JsExecuted { cue_id, at, .. } => {
                    tracing::debug!(%cue_id, ?at, "js executed in webview");
                }
                EngineEvent::JsonReceived { target, at, .. } => {
                    tracing::debug!(%target, ?at, "json payload pushed to webview");
                }
                EngineEvent::SlideChanged { cue_id, index, at } => {
                    tracing::debug!(%cue_id, index, ?at, "slideshow changed slide");
                }
                // Spulen (Seek): elapsed-Uhr an die Sprungposition hängen.
                // Neuer Durchlauf: Uhr auf den Anfang des Mediums (Active Cues
                // zählen bei Loops den Durchlauf, ohne über viele Runden zu driften).
                EngineEvent::LoopIteration { cue_id, .. } => {
                    if self.started_at.contains_key(&cue_id) {
                        self.banked.insert(cue_id, Duration::ZERO);
                        self.started_at.insert(cue_id, Instant::now());
                    }
                }
                EngineEvent::TimecodeJump { cue_id, to, .. } => {
                    if self
                        .carts
                        .find_cue_any(cue_id)
                        .map(|c| c.status.is_active())
                        .unwrap_or(false)
                    {
                        self.banked.insert(cue_id, to);
                        if self.started_at.contains_key(&cue_id) {
                            self.started_at.insert(cue_id, Instant::now());
                        }
                    }
                }
                // Informative Events (V1 ohne UI-Anzeige, über Events abgedeckt).
                EngineEvent::Position { .. }
                | EngineEvent::FadeProgress { .. }
                | EngineEvent::FrameDrop { .. }
                | EngineEvent::Loaded { .. }
                | EngineEvent::Unloaded { .. }
                | EngineEvent::StageConfigured { .. }
                | EngineEvent::Pong(_) => {}
            }
        }
        got_event
    }

    /// Wendet einen Status an (State-Machine validiert; Fehler werden geloggt,
    /// nie gepanict – Live-Betrieb).
    fn apply_status(&mut self, cue_id: Uuid, status: CueStatus) {
        if let Err(err) = self.carts.set_status(cue_id, status) {
            tracing::warn!(%cue_id, %err, "status update rejected by state machine");
        }
    }

    /// Status anwenden + Auto-Follow („Cue Sequences": bei `Completed`
    /// feuert der nächste Cue, wenn dieser auf Auto-Follow steht).
    fn apply_status_with_follow(&mut self, cue_id: Uuid, status: CueStatus) {
        // Vorschau (V): Status ja, Auto-Continue/-Follow nein.
        if self.is_previewing(cue_id) {
            if !status.is_active() {
                self.previewing.remove(&cue_id);
            }
            if let Err(err) = self.carts.set_status(cue_id, status) {
                tracing::warn!(%cue_id, %err, "status update rejected by state machine");
            }
            return;
        }
        let (result, follow_commands) = self.carts.set_status_with_follow(cue_id, status);
        if let Err(err) = result {
            tracing::warn!(%cue_id, %err, "status update rejected by state machine");
        }
        self.dispatch(follow_commands);
    }

    /// Startdaten live senden: Ist die letzte Eingabe in den Startdaten eines
    /// Cues (HTML oder Gruppe) [`DATA_EDIT_SETTLE`] her und das JSON gültig,
    /// bekommen alle laufenden HTML-Cues darin ihre neuen Daten (PushJson).
    pub fn flush_data_edits(&mut self) {
        if self.data_edits.is_empty() {
            return;
        }
        let due: Vec<Uuid> = self
            .data_edits
            .iter()
            .filter(|(_, at)| at.elapsed() >= DATA_EDIT_SETTLE)
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.data_edits.remove(&id);
            self.send_live_data(id);
        }
    }

    /// Startdaten von `id` sofort an alle laufenden HTML-Cues darin senden
    /// (nur bei gültigem JSON). Rückgabe: Anzahl erreichter HTML-Cues.
    pub fn send_live_data(&mut self, id: Uuid) -> usize {
        let valid = self.carts.find_cue_any(id).is_some_and(|c| {
            c.data_json_text.trim().is_empty()
                || serde_json::from_str::<serde_json::Value>(&c.data_json_text).is_ok()
        });
        if !valid {
            return 0;
        }
        let commands: Vec<EngineCommand> = (0..self.carts.cart_count())
            .flat_map(|i| self.carts.cart(i).live_data_pushes(id))
            .collect();
        let count = commands.len();
        self.dispatch(commands);
        count
    }

    /// Wählt den vorherigen oder nächsten Top-Level-Cue aus.
    pub fn select_relative(&mut self, delta: i32) {
        let cues = self.carts.active().cues();
        let Some(last) = cues.len().checked_sub(1) else {
            return;
        };
        let index = match self.carts.selected_index() {
            Some(index) => (index as i64 + i64::from(delta)).clamp(0, last as i64) as usize,
            None => 0,
        };
        let id = cues[index].id;
        self.carts.select_id(Some(id));
    }

    /// Löscht die Nummern der ausgewählten Cues.
    pub fn delete_selected_numbers(&mut self) {
        for id in self.carts.active().selection().to_vec() {
            if let Some(cue) = self.carts.find_cue_any_mut(id) {
                cue.number.clear();
            }
        }
        self.remote_dirty = true;
    }

    /// Schaltet das Flag der ausgewählten Cues um.
    pub fn toggle_selected_flags(&mut self) {
        for id in self.carts.active().selection().to_vec() {
            if let Some(cue) = self.carts.find_cue_any_mut(id) {
                cue.flagged = !cue.flagged;
            }
        }
        self.remote_dirty = true;
    }

    /// Globale Hotkeys (docs/TODO-offen.md Phase 5): liest die zentrale
    /// Tabelle [`shortcuts::ALL`] – Space = GO, Esc = Panic, ↑/↓ = Playhead,
    /// ⌘+↑/↓ = Cue auswählen, ⇧⌘+↑/↓ = Playhead, ⌥⌘+↑/↓ = Cue verschieben,
    /// ⌘+Ziffer = neue Cues, ⌘F/⌘G = Find, ⇧⌘D = Duplicate, ⌘D = Nummern löschen, ⌘I/L/K = Panels, ⌘N/O/S/⇧⌘S/Q = Datei.
    /// Public für headless GUI-Tests (tests/gui_interaction.rs).
    ///
    /// Gate: Nur ein fokussiertes **Textfeld** blockiert Space/Esc (dort
    /// sollen die Tasten im Feld wirken). egui 0.30 kann das nicht selbst
    /// erkennen (Slider fordern genau wie Textfelder Fokus beim Klick),
    /// daher registrieren die Zeichenfunktionen ihre Textfeld-IDs in
    /// [`ShowApp::text_field_ids`] und der Gate-Wert wird pro Frame in
    /// [`ShowApp::text_field_active`] gecacht (Esc löscht den Fokus bereits
    /// in egui's `begin_pass`, bevor die Hotkeys laufen – eine Live-Abfrage
    /// wäre auf der Esc-Frame daher immer leer). Pfeiltasten blockiert
    /// zusätzlich JEDES fokussierte Widget, weil Slider/Textfelder Pfeile
    /// selbst konsumieren (Wert/Cursor ändern).
    pub fn handle_hotkeys(&mut self, ctx: &egui::Context) {
        let text_input = self.text_field_active;
        let any_focus = ctx.memory(|m| m.focused().is_some());
        // WICHTIG: Innerhalb von `ctx.input` darf KEINE andere
        // `ctx`-Methode aufgerufen werden (`Context::input` hält den
        // Write-Lock – `ctx.memory_mut`/`send_viewport_cmd` im Closure
        // deadlocken). Daher: erst matchende Aktionen sammeln, dann
        // außerhalb des Closures dispatchen.
        let mut matched: Vec<ShortcutAction> = Vec::new();
        // Cue-Hotkey-Trigger (unabhängig vom Playhead).
        let pressed_names: Vec<String> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if !(modifiers.command || modifiers.ctrl || modifiers.alt) => {
                        Some(format!("{key:?}"))
                    }
                    _ => None,
                })
                .collect()
        });
        // Nicht beim Tippen in Textfeldern; ⌘/Ctrl/Alt-Kombinationen (oben
        // gefiltert) sind App-Shortcuts.
        if !pressed_names.is_empty() && !text_input {
            let names = pressed_names.clone();
            self.fire_matching_triggers(
                |t| matches!(t, crate::core::CueTrigger::Hotkey(h) if names.iter().any(|n| n == h)),
            );
        }
        // Einzeltasten wie S/P/L/V: ein Cue-Hotkey auf derselben Taste hat
        // Vorrang (sonst würde beides auslösen).
        let cue_hotkeys = self.cue_hotkey_names();
        ctx.input(|i| {
            // Eine zentrale Tabelle (docs/TODO-offen.md Phase 5): Menüanzeige,
            // Shortcuts-Fenster und dieses Verhalten lesen alle aus
            // `shortcuts::ALL` – so kann nichts auseinanderlaufen.
            for sc in shortcuts::ALL {
                let Some(key) = sc.key else { continue };
                // `=`, `-`, `>`, `<` kommen layoutunabhängig als Zeichen (unten).
                if sc.action.typed_char().is_some() {
                    continue;
                }
                if !i.key_pressed(key) || !sc.matches(key, &i.modifiers) {
                    continue;
                }
                let plain = !(sc.modifiers.command || sc.modifiers.alt || sc.modifiers.ctrl);
                if plain && key != Key::Space && cue_hotkeys.contains(&format!("{key:?}")) {
                    continue;
                }
                // Esc wie in QLab: einmal = Panic, zweimal = harter Stopp.
                // Eine gehaltene Taste (Auto-Repeat) ist kein zweites Drücken.
                if key == Key::Escape && !fresh_press(i, key) {
                    continue;
                }
                matched.push(sc.action);
            }
            if !(i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt) {
                for event in &i.events {
                    let egui::Event::Text(text) = event else {
                        continue;
                    };
                    for sc in shortcuts::ALL {
                        if sc.action.typed_char() == Some(text.as_str())
                            && !matched.contains(&sc.action)
                        {
                            matched.push(sc.action);
                        }
                    }
                }
            }
        });
        // Esc im Vollbild-Ausgabefenster (eigener Fokus) zählt wie Esc hier.
        let output_panics = self
            .output_panic_requests
            .swap(0, std::sync::atomic::Ordering::Relaxed);
        for _ in 0..output_panics {
            self.panic();
        }
        if self
            .output_leave_requests
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.close_fullscreen_output();
        }
        let mut consume_space = false;
        for action in matched {
            let editable = !self.show_mode;
            match action {
                // Space = GO – auch wenn z. B. ein Slider fokussiert ist;
                // nur Textfelder (Tippen) blockieren. Das Event
                // wird konsumiert, damit ein fokussierter Button
                // (Tab-Fokus) nicht zusätzlich feuert (kein Doppel-GO).
                ShortcutAction::Go => {
                    if text_input {
                        continue;
                    }
                    self.pending_go = true;
                    consume_space = true;
                }
                // Esc = Panic – nicht während Texteingabe (Esc beendet
                // dort die Eingabe und räumt den Fokus auf).
                ShortcutAction::PanicAll => {
                    if text_input {
                        continue;
                    }
                    self.panic();
                }
                // ⇧Esc: Vollbild-Ausgabe verlassen (Esc selbst ist immer Panic).
                ShortcutAction::CloseOutput => {
                    if text_input {
                        continue;
                    }
                    self.close_fullscreen_output();
                }
                // Nackte Klammern: Pause All / Resume All –
                // nicht während Texteingabe.
                ShortcutAction::PauseAll => {
                    if text_input {
                        continue;
                    }
                    self.pause_all();
                }
                ShortcutAction::ResumeAll => {
                    if text_input {
                        continue;
                    }
                    self.resume_all();
                }
                ShortcutAction::ResetAll => {
                    if text_input {
                        continue;
                    }
                    self.reset_all();
                }
                // Pfeile: Playhead bewegen (nackt) bzw. selektierten Cue
                // verschieben (⌘/⌥⌘). Pfeiltasten blockiert zusätzlich
                // JEDES fokussierte Widget (Slider/Textfelder konsumieren
                // Pfeile selbst).
                ShortcutAction::PlayheadUp => {
                    if any_focus {
                        continue;
                    }
                    let c = self.carts.cursor().saturating_sub(1);
                    self.carts.set_cursor(c);
                }
                ShortcutAction::PlayheadDown => {
                    if any_focus {
                        continue;
                    }
                    self.carts.set_cursor(self.carts.cursor() + 1);
                }
                ShortcutAction::SelectPrevious => {
                    if any_focus {
                        continue;
                    }
                    self.select_relative(-1);
                }
                ShortcutAction::SelectNext => {
                    if any_focus {
                        continue;
                    }
                    self.select_relative(1);
                }
                ShortcutAction::DeleteCueNumbers => {
                    if !editable || text_input {
                        continue;
                    }
                    self.delete_selected_numbers();
                }
                ShortcutAction::ToggleFlag => {
                    if !editable || text_input {
                        continue;
                    }
                    self.toggle_selected_flags();
                }
                ShortcutAction::MoveCueUp => {
                    if any_focus || !editable {
                        continue;
                    }
                    self.move_selected(-1);
                }
                ShortcutAction::MoveCueDown => {
                    if any_focus || !editable {
                        continue;
                    }
                    self.move_selected(1);
                }
                // ⌘0–⌘9: neuen Cue des Typs anlegen (Cues-Menü).
                ShortcutAction::NewCue(cue_type) => {
                    if !editable {
                        continue;
                    }
                    self.add_cue(cue_type);
                }
                ShortcutAction::ToggleInspector => {
                    self.ui.inspector_visible = !self.ui.inspector_visible;
                }
                ShortcutAction::ToggleSidebar => {
                    self.ui.sidebar_visible = !self.ui.sidebar_visible;
                }
                ShortcutAction::ToggleToolbox => {
                    self.ui.toolbox_visible = !self.ui.toolbox_visible;
                }
                ShortcutAction::NewShow => self.new_show(),
                ShortcutAction::OpenShow => self.open_show_dialog(ctx),
                ShortcutAction::SaveShow => self.save_show_dialog(ctx),
                ShortcutAction::SaveShowAs => self.save_show_as_dialog(ctx),
                ShortcutAction::WorkspaceSettings => {
                    self.ui.workspace_settings_open = true;
                }
                ShortcutAction::Quit => self.quit(ctx),
                // ⌘F: Find-Leiste toggeln + Fokus; ⌘G: nächster Treffer.
                ShortcutAction::Find => {
                    // F1.6: Find ist im Show-Mode gesperrt.
                    if self.show_mode {
                        continue;
                    }
                    self.ui.find.open = !self.ui.find.open;
                    if self.ui.find.open {
                        ctx.memory_mut(|m| m.request_focus(cue_table::find_bar_id()));
                    } else {
                        self.ui.find.query.clear();
                        self.ui.find.current = 0;
                    }
                }
                ShortcutAction::FindNext => {
                    if !self.ui.find.open {
                        self.ui.find.open = true;
                        ctx.memory_mut(|m| m.request_focus(cue_table::find_bar_id()));
                    }
                    self.find_next();
                }
                // ⌫/Delete/⌘⌫: selektierten Cue löschen – nur Edit-Mode
                // und nie während Texteingabe/anderem Fokus.
                ShortcutAction::DeleteCue => {
                    if text_input || any_focus || !editable {
                        continue;
                    }
                    self.delete_selected();
                }
                ShortcutAction::DuplicateCues => {
                    if !editable {
                        continue;
                    }
                    let ids = self.carts.active().selection().to_vec();
                    if !ids.is_empty() {
                        self.duplicate_cues(&ids);
                    }
                }
                ShortcutAction::GroupCues => {
                    if !editable {
                        continue;
                    }
                    let ids = self.carts.active().selection().to_vec();
                    if !ids.is_empty() {
                        self.group_cues(&ids);
                    }
                }
                // Wie QLab (Einzeltasten und ⌘-Kürzel): nie beim Tippen.
                other => {
                    if text_input {
                        continue;
                    }
                    if other == ShortcutAction::AuditionGo {
                        consume_space = true;
                    }
                    self.run_qlab_action(other, ctx);
                }
            }
        }
        if consume_space {
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key {
                            key: Key::Space,
                            pressed: true,
                            ..
                        }
                    )
                });
            });
        }
    }

    /// Find (⌘F/⌘G, docs/TODO-offen.md Phase 5): nächster Treffer – Playhead +
    /// Selektion springen dorthin (Auto-Scroll scrollt zur Cursor-Zeile).
    /// Public für headless GUI-Tests.
    pub fn find_next(&mut self) {
        let list = self.carts.active_mut();
        cue_table::find_next_hit(list, &mut self.ui.find);
    }

    /// Führt ein ausstehendes Space-GO aus (in `update` nach den Panels,
    /// damit Hotkeys nicht mit fokussierten Buttons kollidieren).
    /// Public für headless GUI-Tests (tests/gui_interaction.rs).
    pub fn flush_pending_go(&mut self) {
        if self.pending_go {
            self.pending_go = false;
            self.go_now();
        }
    }

    /// `true`, wenn aktuell ein Textfeld fokussiert ist (Hotkey-Gate:
    /// Textfelder sollen die Tasten selbst bekommen). Nutzt die
    /// Textfeld-Registrierung des vorherigen Frames (siehe
    /// [`ShowApp::text_field_ids`]) – plus den Zellen-Editor der Cue-Tabelle
    /// (docs/TODO-offen.md Phase 3: Esc bricht den Inline-Edit ab statt Panic).
    pub fn text_field_focused(&self, ctx: &egui::Context) -> bool {
        let Some(focused) = ctx.memory(|m| m.focused()) else {
            return false;
        };
        if self.text_field_ids_prev.contains(&focused) {
            return true;
        }
        ctx.data_mut(|d| d.get_temp::<egui::Id>(super::cue_table::cell_edit_active_id()))
            .is_some_and(|edit_id| edit_id == focused)
    }

    /// Übernimmt die Textfeld-Registrierung: das aktuelle Frame wird zum
    /// „vorherigen" (die Hotkeys lesen die Registrierung des Vor-Frames –
    /// ein Frame Verzögerung ist unkritisch, da Felder vor dem Anklicken
    /// bereits existieren müssen). Public für headless GUI-Tests.
    pub fn swap_text_field_registry(&mut self) {
        std::mem::swap(&mut self.text_field_ids_prev, &mut self.text_field_ids);
        self.text_field_ids.clear();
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

/// Länge eines vollen Durchgangs einer Sequential/Shuffle-Gruppe.
fn armed_pass(app: &ShowApp, group: &Cue) -> Option<Duration> {
    group
        .children
        .iter()
        .filter(|c| c.is_armed)
        .map(|c| Some(c.pre_wait + app.runtime_of(c)? + c.post_wait))
        .try_fold(Duration::ZERO, |sum, d| d.map(|d| sum + d))
}

/// Cue für eine gedroppte Datei (Typ aus der Endung; `None` = nicht abspielbar).
fn cue_from_file(number: impl std::fmt::Display, path: &Path, stage: Option<&str>) -> Option<Cue> {
    let cue_type = cue_type_for_file(path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let mut cue = Cue::new(number.to_string(), name, cue_type);
    // Bild-Cues gleich auf die erste Stage (sonst wären sie nirgends zu sehen),
    // alle auf denselben Layer: der zuletzt gestartete liegt dann obenauf.
    if let Some(stage) = stage {
        let layer = match cue_type {
            CueType::Video | CueType::Image | CueType::Html => Some(1),
            _ => None,
        };
        if let Some(layer) = layer {
            cue = cue
                .with_stage(stage)
                .with_layer(layer)
                .with_surface(crate::core::SurfaceGeometry::fit());
        }
    }
    Some(match cue_type {
        // HTML: Seite als Datei-Quelle (der Renderer lädt sie).
        CueType::Html => cue.with_html_source(crate::core::HtmlSource::file(path)),
        _ => cue.with_target(path.to_string_lossy()),
    })
}

/// Tipp-Pause, nach der geänderte Startdaten live an laufende HTML-Cues gehen.
pub const DATA_EDIT_SETTLE: Duration = Duration::from_millis(800);

/// Antwort auf „Änderungen speichern?“ beim Schließen.
enum CloseChoice {
    Save,
    Discard,
    Cancel,
}

/// Ergebnis von [`ShowApp::export_show_with_media`].
#[derive(Debug)]
pub struct ExportReport {
    /// Angelegter Show-Ordner.
    pub folder: PathBuf,
    /// Anzahl kopierter Dateien.
    pub copied: usize,
    /// Fehlende Dateien (nicht kopiert, Pfad bleibt).
    pub missing: Vec<String>,
}

/// Wanduhr einer laufenden Gruppe (aktueller Durchgang, Pausen eingefroren).
#[derive(Debug, Clone, Copy)]
struct GroupClock {
    since: Option<Instant>,
    banked: Duration,
    iteration: u32,
}

impl GroupClock {
    fn start(iteration: u32) -> Self {
        Self {
            since: Some(Instant::now()),
            banked: Duration::ZERO,
            iteration,
        }
    }

    fn elapsed(&self) -> Duration {
        self.banked + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }

    fn set_paused(&mut self, paused: bool) {
        match (paused, self.since) {
            (true, Some(start)) => {
                self.banked += start.elapsed();
                self.since = None;
            }
            (false, None) => self.since = Some(Instant::now()),
            _ => {}
        }
    }
}

/// Wie viele GOs ab dem Playhead vorgeladen werden.
pub const PRELOAD_GOS: usize = 3;
/// Höchstens so viele Videos automatisch vorladen (je ein ffmpeg-Prozess).
pub const PRELOAD_MAX_VIDEO: usize = 4;
/// Höchstens so viele Audio-Cues automatisch vorladen (je ~2 s Puffer).
pub const PRELOAD_MAX_AUDIO: usize = 16;
/// Timecode- und Uhrzeit-Trigger so lange vorher vorladen.
pub const PRELOAD_TRIGGER_AHEAD: Duration = Duration::from_secs(10);

/// Automatisch vorladbare Medien eines Cues (er selbst oder die scharfen
/// Kinder einer Gruppe, rekursiv) mit Startposition und Routing; `true` =
/// Video. Cues (und Gruppen samt Inhalt) mit Vorladen „Off" fehlen, ebenso
/// chasende Cues (Timecode-In), die an wechselnder Stelle starten.
pub fn preload_items_of(cue: &Cue) -> Vec<(crate::engine::PreloadItem, bool)> {
    media_items_of(cue, true)
}

/// Wie [`preload_items_of`]; `respect_off = false` nimmt auch Cues mit
/// Vorladen „Off" (Load-Cue = ausdrücklicher Wunsch).
pub fn media_items_of(cue: &Cue, respect_off: bool) -> Vec<(crate::engine::PreloadItem, bool)> {
    let mut out = Vec::new();
    let mut stack = vec![cue];
    while let Some(c) = stack.pop() {
        if respect_off && c.preload == crate::core::PreloadMode::Off {
            continue;
        }
        match c.cue_type {
            CueType::Audio | CueType::Video if c.timecode_in.is_none() => {
                if let Some(path) = c.target_path.as_ref().filter(|p| !p.trim().is_empty()) {
                    out.push((
                        crate::engine::PreloadItem {
                            cue_id: c.id,
                            path: path.clone(),
                            seek: c.slices.first().map(|s| s.start).unwrap_or_default(),
                            route: c.route,
                        },
                        c.cue_type == CueType::Video,
                    ));
                }
            }
            CueType::Group => stack.extend(c.children.iter().rev().filter(|k| k.is_armed)),
            _ => {}
        }
    }
    out
}

/// Wurde `key` in diesem Frame neu gedrückt (kein Auto-Repeat)?
fn fresh_press(input: &egui::InputState, key: egui::Key) -> bool {
    input.events.iter().any(|e| {
        matches!(
            e,
            egui::Event::Key { key: k, pressed: true, repeat: false, .. } if *k == key
        )
    })
}
