//! Domain Data Model: Cue-Typen, [`CueList`], Carts, Fehler.
//!
//! Dieser Layer kennt weder UI noch konkrete Media-Backends. Er definiert das
//! Vokabular der Show und die Regeln für Cue-Lebenszyklen (State-Pattern).
//!
//! ## Module
//!
//! * [`cue`]: [`Cue`], [`CueType`], [`CueStatus`]-State-Machine, [`GroupMode`],
//!   [`LoopMode`], Control-Cues ([`ControlAction`]).
//! * [`cue_list`]: [`CueList`] – Playhead, GO-Logik, Group-Kaskadierung.
//! * [`cart`]: [`CartManager`] – mehrere unabhängige Cue-Listen (Carts).
//! * [`audio`]: Fade-Parameter/-Kurven (linear/dB), [`AudioRoute`], [`MediaSlice`].
//! * [`timecode`]: [`Timecode`]/[`Fps`] – Grundlage für Timecode-Chasing.
//! * [`stage`]: [`Stage`]/[`StageGeometry`]/[`Crop`] – Video-Ausgabeflächen
//!   mit Regionen und Layern.
//! * [`video_routing`]: [`OutputRoute`]/[`Region`]/[`RouteManager`] –
//!   Stage → Region → Output Route → Device.
//! * [`html`]: [`HtmlSource`] – Quelle eines HTML5-Cues (Datei/URL/Inline).
//! * [`slideshow`]: [`SlideShow`]/[`Slide`]/[`SlideNav`] – Diashow-Cues.
//! * [`error`] – [`ShowError`].
//!
//! ## Erweiterung
//!
//! * **Neue Cue-Typen:** [`CueType`] erweitern und den Match-Zweig in
//!   [`Cue::build_trigger_command`] ergänzen – UI und Engine bleiben unangetastet.
//! * **Pre-/Post-Wait-Scheduler:** Ein Timer-Thread, der nach Ablauf der
//!   Wartezeiten automatisch `CueList::go()` auslöst.
//! * **Undo/Redo:** Alle Mutationen als wiederholbare Commands kapseln.
//! * **Persistenz:** `Cue`, `CueList` und `CartManager` sind `serde`-fähig.

pub mod audio;
pub mod cart;
pub mod clock_trigger;
pub mod companion;
pub mod cue;
pub mod cue_list;
pub mod dmx_remote;
pub mod error;
pub mod html;
pub mod html_template;
pub mod light;
pub mod midi;
pub mod network;
pub mod screen;
pub mod show;
pub mod slideshow;
pub mod stage;
pub mod text;
pub mod timecode;
pub mod timecode_io;
pub mod video_routing;

/// Serde-Hilfsmodul: `Option<Duration>` aus Millisekunden lesen (nur noch
/// für das veraltete In/Out alter Shows, siehe `Cue::migrate_in_out`).
pub(crate) mod option_duration_ms {
    use serde::{Deserialize, Deserializer};
    use std::time::Duration;

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
        Ok(Option::<u64>::deserialize(d)?.map(Duration::from_millis))
    }
}

/// Serde-Hilfsmodul: `Duration` als Millisekunden (JSON-lesbar).
pub(crate) mod duration_ms {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(d.as_millis() as u64)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        Ok(Duration::from_millis(u64::deserialize(d)?))
    }
}

pub use audio::{
    db_to_linear, linear_to_db, linear_to_db_clamped, AudioChannel, AudioPatch, AudioRoute,
    ChannelOutput, FadeCurve, FadeParam, MediaSlice, AUDIO_CHANNEL_COUNT, DB_FLOOR,
};
pub use cart::CartManager;
pub use companion::{CompanionAction, CompanionTrigger, COMPANION_DEFAULT_PORT};
pub use cue::{
    cue_type_for_file, format_timecode, parse_timecode, ContinueMode, ControlAction, Cue,
    CueStatus, CueTrigger, CueType, GroupMode, LoopMode, PreloadMode, CUE_COLORS,
};
pub use cue_list::{CueList, DropPlace, GoOutcome};
pub use dmx_remote::{DmxAction, DmxMapper, DmxProtocol, DmxRemoteConfig};
pub use error::{ShowError, ShowResult};
pub use html::{HtmlSource, HtmlSourceKind};
pub use light::{LightMessage, LightProtocol, ARTNET_PORT, DMX_CHANNELS, SACN_PORT};
pub use midi::{MidiMessage, MidiMessageKind};
pub use network::{NetworkMessage, NetworkProtocol};
pub use screen::{
    screen_color_for_index, DisplayGeometry, Screen, ScreenManager, ScreenRotation,
    TestPatternKind, TestPatternSpec, SCREEN_COLOR_PALETTE,
};
pub use show::{ModeLayouts, OutputMode, PanelLayout, ShowDocument, DEFAULT_PANIC_DURATION_MS};
pub use slideshow::{Slide, SlideNav, SlideShow, SlideTransition};
pub use stage::{
    BlendCurve, BlendMode, Crop, EdgeSide, GeometryMode, HardEdge, KeyFillRoutes, Stage,
    StageGeometry, StageManager, StagePlacement, SurfaceGeometry,
};
pub use text::{TextAlign, TextContent, TextVAlign};
pub use timecode::{Fps, Timecode};
pub use timecode_io::{TimecodeClock, TimecodeConfig, TimecodeGenAction, TimecodeInput};
pub use video_routing::{
    default_routes_for_displays, edge_factor, region_letter, regions_for_routes_proportional,
    regions_in_reading_order, DeviceArea, DeviceRef, DisplayRefInfo, EdgeBlend, OutputRoute,
    Region, RouteManager, RouteScaling,
};
