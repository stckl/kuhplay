//! Zentrale Tastenkürzel-Tabelle (docs/TODO-offen.md Phase 5).
//!
//! **Eine Quelle der Wahrheit:** Menüs zeigen ihre Kürzel über
//! [`menu_label`] aus dieser Tabelle an, [`ShowApp::handle_hotkeys`]
//! (in `app.rs`) liest ebenfalls daraus, und das „Keyboard
//! Shortcuts"-Fenster (Help-Menü) rendert die Tabelle 1:1. Menüanzeige
//! und Verhalten können so nie auseinanderlaufen.
//!
//! Belegung:
//!
//! * Space = GO, Esc = Panic All (2× Esc = harter Stopp), ⇧Esc = Vollbild-Ausgabe verlassen,
//!   `[` = Pause All, `]` = Resume All
//! * ⌘0 Group, ⌘1 Audio, ⌘3 Video, ⌘5 Text, ⌘6 Light, ⌘7 Fade, ⌘8 Network, ⌘9 MIDI
//! * ⌘I/⌘K/⌘L = Inspector/Toolbox/Lists & Carts, ⌘F = Find, ⌘G = Find Next
//! * ⌘N/⌘O/⌘S/⇧⌘S/⌘, /⌘Q = Datei-Menü
//! * wie QLab: S = Panic Selected (2× hart), P = Pause/Resume Selected,
//!   L = Load, V = Preview, ⌥Space/⌥V = Audition, ⇧⌘A = Always Audition,
//!   N/Q/O/T/E/D/W = Nummer/Name/Notizen/Target/Pre-Wait/Dauer/Post-Wait
//!   bearbeiten, C = Continue-Modus, F = Flag, ⌘A, ⇧⌘G, ⌘R = Umnummerieren,
//!   ⌘J/⇧⌘J = Cue auswählen/Playhead setzen, ⌘T = Load to Time, `=`/`-` =
//!   Sequenz vor/zurück, `>`/`<` = Gruppen auf/zu, ⌘B = Warnungen,
//!   ⇧⌘[/⇧⌘] = Edit/Show-Modus, Löschen nur mit ⌘⌫ (wie QLab)
//!
//! ⌘ wird auf Linux/Windows zu Ctrl: egui bildet `Modifiers::command`
//! plattformadaptiv ab, siehe `matches`.

use egui::{Key, Modifiers, RichText};

use crate::core::CueType;

/// Eine Aktion, die über ein Tastenkürzel ausgelöst werden kann.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    /// GO (nächster armed Cue).
    Go,
    /// Panic (Esc): ausblenden über die Panic-Zeit; zweites Esc = harter Stopp.
    PanicAll,
    /// Vollbild-Ausgabe verlassen (⇧Esc).
    CloseOutput,
    /// Pause All (`[`).
    PauseAll,
    /// Resume All (`]`).
    ResumeAll,
    /// Reset All (keine Standard-Taste – Menü-only, `key: None`).
    ResetAll,
    /// Playhead eine Zeile nach oben (nackte Pfeiltaste oder ⇧⌘↑).
    PlayheadUp,
    /// Playhead eine Zeile nach unten.
    PlayheadDown,
    /// Vorherigen Cue auswählen (⌘↑).
    SelectPrevious,
    /// Nächsten Cue auswählen (⌘↓).
    SelectNext,
    /// Selektierten Cue nach oben verschieben (⌥⌘↑).
    MoveCueUp,
    /// Selektierten Cue nach unten verschieben (⌥⌘↓).
    MoveCueDown,
    /// Neuen Cue des Typs erzeugen (⌘0–⌘9).
    NewCue(CueType),
    /// Inspector ein-/ausblenden (⌘I).
    ToggleInspector,
    /// Sidebar ein-/ausblenden (⌘L, „Lists / Carts & Active Cues").
    ToggleSidebar,
    /// Toolbox ein-/ausblenden (⌘K).
    ToggleToolbox,
    /// Neuer Show (⌘N).
    NewShow,
    /// Show öffnen (⌘O).
    OpenShow,
    /// Show speichern (⌘S).
    SaveShow,
    /// Show speichern unter… (⇧⌘S).
    SaveShowAs,
    /// Workspace Settings öffnen (⌘,).
    WorkspaceSettings,
    /// Programm beenden (⌘Q).
    Quit,
    /// Find-Leiste öffnen (⌘F).
    Find,
    /// Nächster Find-Treffer (⌘G; zusätzlich Enter in der Find-Leiste).
    FindNext,
    /// Selektierten Cue löschen – nur Edit-Mode (⌘⌫ sowie ⌫/Delete).
    DeleteCue,
    /// Selektion duplizieren (⇧⌘D).
    DuplicateCues,
    /// Nummern der ausgewählten Cues löschen (⌘D).
    DeleteCueNumbers,
    /// Flag der ausgewählten Cues umschalten (F).
    ToggleFlag,
    /// Selektion zu Group-Cue gruppieren (kein Standard-Kürzel,
    /// ⌘G ist Find Next – daher Menü-only, `key: None`).
    GroupCues,
    /// Ausgewählte Cues ausblenden und stoppen (S, zweimal = harter Stopp).
    PanicSelected,
    /// Ausgewählte Cues pausieren bzw. fortsetzen (P).
    PauseResumeSelected,
    /// Zuletzt ausgewählten Cue laden, Playhead dorthin (L).
    LoadSelected,
    /// Ausgewählte Cues einzeln abspielen, ohne Playhead und Ketten (V).
    PreviewSelected,
    /// GO im Audition-Modus (⌥Space).
    AuditionGo,
    /// Vorschau im Audition-Modus (⌥V).
    AuditionPreview,
    /// Always Audition an/aus (⇧⌘A).
    ToggleAudition,
    /// Edit-Modus (⇧⌘[).
    EditMode,
    /// Show-Modus (⇧⌘]).
    ShowMode,
    /// Cue-Nummer bearbeiten (N).
    EditNumber,
    /// Cue-Name bearbeiten (Q).
    EditName,
    /// Notizen bearbeiten (O).
    EditNotes,
    /// Target bearbeiten (T).
    EditTarget,
    /// Pre-Wait bearbeiten (E).
    EditPreWait,
    /// Dauer bearbeiten (D).
    EditDuration,
    /// Post-Wait bearbeiten (W).
    EditPostWait,
    /// Continue-Modus durchschalten (C).
    CycleContinue,
    /// Alle Cues auswählen (⌘A).
    SelectAll,
    /// Vorheriger Find-Treffer (⇧⌘G).
    FindPrevious,
    /// Ausgewählte Cues umnummerieren (⌘R).
    Renumber,
    /// Cue per Nummer auswählen (⌘J).
    SelectCue,
    /// Playhead per Nummer setzen (⇧⌘J).
    PlayheadToCue,
    /// Ausgewählte Cues auf eine Zeit laden (⌘T).
    LoadToTime,
    /// Playhead zur nächsten Sequenz (`=`).
    NextSequence,
    /// Playhead zur vorherigen Sequenz (`-`).
    PreviousSequence,
    /// Alle Gruppen aufklappen (`>`).
    ExpandGroups,
    /// Alle Gruppen zuklappen (`<`).
    CollapseGroups,
    /// Warnungen / Workspace Status (⌘B).
    Warnings,
}

impl ShortcutAction {
    /// Wird über das eingegebene Zeichen erkannt statt über die Taste
    /// (`=`, `-`, `>`, `<` liegen je nach Tastaturlayout auf anderen
    /// Tasten bzw. brauchen ⇧).
    pub fn typed_char(self) -> Option<&'static str> {
        match self {
            ShortcutAction::NextSequence => Some("="),
            ShortcutAction::PreviousSequence => Some("-"),
            ShortcutAction::ExpandGroups => Some(">"),
            ShortcutAction::CollapseGroups => Some("<"),
            _ => None,
        }
    }
}

/// Ein Tastenkürzel: Aktion + Taste + Modifikatoren + Menü-Label.
///
/// `key: None` = kein Standard-Kürzel (Eintrag erscheint nur im Menü und
/// im Shortcuts-Fenster mit „–“).
#[derive(Debug, Clone, Copy)]
pub struct Shortcut {
    /// Gruppe für das Shortcuts-Fenster (z. B. „Playback“).
    pub group: &'static str,
    /// Ausgelöste Aktion.
    pub action: ShortcutAction,
    /// Taste (`None` = kein Standard-Kürzel).
    pub key: Option<Key>,
    /// Modifikatoren (⌘ = `command`, plattformadaptiv Ctrl auf
    /// Linux/Windows; Vergleich in [`Shortcut::matches`]).
    pub modifiers: Modifiers,
    /// Anzeige-Label (Menü und Shortcuts-Fenster).
    pub label: &'static str,
}

/// Modifikatoren-Combination als const fn (für die statische Tabelle).
const fn mods(command: bool, alt: bool, shift: bool) -> Modifiers {
    Modifiers {
        alt,
        ctrl: false,
        shift,
        mac_cmd: false,
        command,
    }
}

/// Die zentrale Tabelle aller Tastenkürzel (Reihenfolge = Anzeige im
/// Shortcuts-Fenster, gruppiert über `group`).
pub const ALL: &[Shortcut] = &[
    // --- Playback -----------------------------------------------------
    Shortcut {
        group: "Playback",
        action: ShortcutAction::Go,
        key: Some(Key::Space),
        modifiers: mods(false, false, false),
        label: "GO",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::PanicAll,
        key: Some(Key::Escape),
        modifiers: mods(false, false, false),
        label: "Panic All",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::CloseOutput,
        key: Some(Key::Escape),
        modifiers: mods(false, false, true),
        label: "Leave Fullscreen Output",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::PauseAll,
        key: Some(Key::OpenBracket),
        modifiers: mods(false, false, false),
        label: "Pause All",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::ResumeAll,
        key: Some(Key::CloseBracket),
        modifiers: mods(false, false, false),
        label: "Resume All",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::ResetAll,
        key: Some(Key::R),
        modifiers: mods(true, true, false),
        label: "Reset All",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::PanicSelected,
        key: Some(Key::S),
        modifiers: mods(false, false, false),
        label: "Panic Selected (2× = Hard Stop)",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::PauseResumeSelected,
        key: Some(Key::P),
        modifiers: mods(false, false, false),
        label: "Pause/Resume Selected",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::LoadSelected,
        key: Some(Key::L),
        modifiers: mods(false, false, false),
        label: "Load Selected",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::PreviewSelected,
        key: Some(Key::V),
        modifiers: mods(false, false, false),
        label: "Preview Selected",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::AuditionGo,
        key: Some(Key::Space),
        modifiers: mods(false, true, false),
        label: "Audition GO",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::AuditionPreview,
        key: Some(Key::V),
        modifiers: mods(false, true, false),
        label: "Audition Preview Selected",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::ToggleAudition,
        key: Some(Key::A),
        modifiers: mods(true, false, true),
        label: "Always Audition",
    },
    Shortcut {
        group: "Playback",
        action: ShortcutAction::LoadToTime,
        key: Some(Key::T),
        modifiers: mods(true, false, false),
        label: "Load to Time…",
    },
    // --- Navigation ---------------------------------------------------
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::PlayheadUp,
        key: Some(Key::ArrowUp),
        modifiers: mods(false, false, false),
        label: "Playhead Up",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::PlayheadDown,
        key: Some(Key::ArrowDown),
        modifiers: mods(false, false, false),
        label: "Playhead Down",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::SelectPrevious,
        key: Some(Key::ArrowUp),
        modifiers: mods(true, false, false),
        label: "Select Previous Cue",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::PlayheadUp,
        key: Some(Key::ArrowUp),
        modifiers: mods(true, false, true),
        label: "Playhead Up",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::MoveCueUp,
        key: Some(Key::ArrowUp),
        modifiers: mods(true, true, false),
        label: "Move Cue Up",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::SelectNext,
        key: Some(Key::ArrowDown),
        modifiers: mods(true, false, false),
        label: "Select Next Cue",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::PlayheadDown,
        key: Some(Key::ArrowDown),
        modifiers: mods(true, false, true),
        label: "Playhead Down",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::MoveCueDown,
        key: Some(Key::ArrowDown),
        modifiers: mods(true, true, false),
        label: "Move Cue Down",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::NextSequence,
        key: Some(Key::Equals),
        modifiers: mods(false, false, false),
        label: "Playhead to Next Sequence",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::PreviousSequence,
        key: Some(Key::Minus),
        modifiers: mods(false, false, false),
        label: "Playhead to Previous Sequence",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::SelectCue,
        key: Some(Key::J),
        modifiers: mods(true, false, false),
        label: "Select Cue…",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::PlayheadToCue,
        key: Some(Key::J),
        modifiers: mods(true, false, true),
        label: "Move Playhead to Cue…",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::ExpandGroups,
        key: Some(Key::Period),
        modifiers: mods(false, false, true),
        label: "Expand All Groups",
    },
    Shortcut {
        group: "Navigation",
        action: ShortcutAction::CollapseGroups,
        key: Some(Key::Comma),
        modifiers: mods(false, false, true),
        label: "Collapse All Groups",
    },
    // --- Panels (View) -------------------------------------------------
    Shortcut {
        group: "Panels",
        action: ShortcutAction::ToggleInspector,
        key: Some(Key::I),
        modifiers: mods(true, false, false),
        label: "Inspector",
    },
    Shortcut {
        group: "Panels",
        action: ShortcutAction::ToggleToolbox,
        key: Some(Key::K),
        modifiers: mods(true, false, false),
        label: "Toolbox",
    },
    Shortcut {
        group: "Panels",
        action: ShortcutAction::ToggleSidebar,
        key: Some(Key::L),
        modifiers: mods(true, false, false),
        label: "Sidebar (Lists / Carts)",
    },
    Shortcut {
        group: "Panels",
        action: ShortcutAction::EditMode,
        key: Some(Key::OpenBracket),
        modifiers: mods(true, false, true),
        label: "Edit Mode",
    },
    Shortcut {
        group: "Panels",
        action: ShortcutAction::ShowMode,
        key: Some(Key::CloseBracket),
        modifiers: mods(true, false, true),
        label: "Show Mode",
    },
    Shortcut {
        group: "Panels",
        action: ShortcutAction::Warnings,
        key: Some(Key::B),
        modifiers: mods(true, false, false),
        label: "Warnings / Workspace Status",
    },
    // --- File ----------------------------------------------------------
    Shortcut {
        group: "File",
        action: ShortcutAction::NewShow,
        key: Some(Key::N),
        modifiers: mods(true, false, false),
        label: "New Show",
    },
    Shortcut {
        group: "File",
        action: ShortcutAction::OpenShow,
        key: Some(Key::O),
        modifiers: mods(true, false, false),
        label: "Open Show…",
    },
    Shortcut {
        group: "File",
        action: ShortcutAction::SaveShow,
        key: Some(Key::S),
        modifiers: mods(true, false, false),
        label: "Save Show",
    },
    Shortcut {
        group: "File",
        action: ShortcutAction::SaveShowAs,
        key: Some(Key::S),
        modifiers: mods(true, false, true),
        label: "Save Show As…",
    },
    Shortcut {
        group: "File",
        action: ShortcutAction::WorkspaceSettings,
        key: Some(Key::Comma),
        modifiers: mods(true, false, false),
        label: "Workspace Settings…",
    },
    Shortcut {
        group: "File",
        action: ShortcutAction::Quit,
        key: Some(Key::Q),
        modifiers: mods(true, false, false),
        label: "Quit",
    },
    // --- Edit ----------------------------------------------------------
    Shortcut {
        group: "Edit",
        action: ShortcutAction::Find,
        key: Some(Key::F),
        modifiers: mods(true, false, false),
        label: "Find…",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::FindNext,
        key: Some(Key::G),
        modifiers: mods(true, false, false),
        label: "Find Next",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::DeleteCue,
        key: Some(Key::Backspace),
        modifiers: mods(true, false, false),
        label: "Delete Cue",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::DuplicateCues,
        key: Some(Key::D),
        modifiers: mods(true, false, true),
        label: "Duplicate",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::DeleteCueNumbers,
        key: Some(Key::D),
        modifiers: mods(true, false, false),
        label: "Delete Cue Numbers",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::ToggleFlag,
        key: Some(Key::F),
        modifiers: mods(false, false, false),
        label: "Flag Cue",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::GroupCues,
        key: Some(Key::G),
        modifiers: mods(true, true, false),
        label: "Group Cues",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::SelectAll,
        key: Some(Key::A),
        modifiers: mods(true, false, false),
        label: "Select All",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::FindPrevious,
        key: Some(Key::G),
        modifiers: mods(true, false, true),
        label: "Find Previous",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::Renumber,
        key: Some(Key::R),
        modifiers: mods(true, false, false),
        label: "Renumber Selected Cues…",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::EditNumber,
        key: Some(Key::N),
        modifiers: mods(false, false, false),
        label: "Edit Cue Number",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::EditName,
        key: Some(Key::Q),
        modifiers: mods(false, false, false),
        label: "Edit Cue Name",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::EditNotes,
        key: Some(Key::O),
        modifiers: mods(false, false, false),
        label: "Edit Cue Notes",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::EditTarget,
        key: Some(Key::T),
        modifiers: mods(false, false, false),
        label: "Edit Cue Target",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::EditPreWait,
        key: Some(Key::E),
        modifiers: mods(false, false, false),
        label: "Edit Pre-Wait",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::EditDuration,
        key: Some(Key::D),
        modifiers: mods(false, false, false),
        label: "Edit Duration",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::EditPostWait,
        key: Some(Key::W),
        modifiers: mods(false, false, false),
        label: "Edit Post-Wait",
    },
    Shortcut {
        group: "Edit",
        action: ShortcutAction::CycleContinue,
        key: Some(Key::C),
        modifiers: mods(false, false, false),
        label: "Cycle Continue Mode",
    },
    // --- Cues (neue Cue-Typen; Cues-Menü: ⌘0–⌘9) ----------------
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Group),
        key: Some(Key::Num0),
        modifiers: mods(true, false, false),
        label: "New Group Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Audio),
        key: Some(Key::Num1),
        modifiers: mods(true, false, false),
        label: "New Audio Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Video),
        key: Some(Key::Num3),
        modifiers: mods(true, false, false),
        label: "New Video Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Fade),
        key: Some(Key::Num7),
        modifiers: mods(true, false, false),
        label: "New Fade Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Stop),
        key: None,
        modifiers: mods(true, false, false),
        label: "New Stop Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Script),
        key: None,
        modifiers: mods(true, false, false),
        label: "New Script Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Control),
        key: None,
        modifiers: mods(true, false, false),
        label: "New Control Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Html),
        key: None,
        modifiers: mods(true, false, false),
        label: "New HTML5 Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::SlideShow),
        key: None,
        modifiers: mods(true, false, false),
        label: "New Slideshow Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::HtmlData),
        key: None,
        modifiers: mods(true, false, false),
        label: "New HTML Data Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Text),
        key: Some(Key::Num5),
        modifiers: mods(true, false, false),
        label: "New Text Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Light),
        key: Some(Key::Num6),
        modifiers: mods(true, false, false),
        label: "New Light Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Network),
        key: Some(Key::Num8),
        modifiers: mods(true, false, false),
        label: "New Network Cue",
    },
    Shortcut {
        group: "Cues",
        action: ShortcutAction::NewCue(CueType::Midi),
        key: Some(Key::Num9),
        modifiers: mods(true, false, false),
        label: "New MIDI Cue",
    },
];

impl Shortcut {
    /// Passt dieses Kürzel auf das gedrückte `key` mit Modifikatoren `m`?
    /// Vergleicht nur command/alt/shift/ctrl – `command` ist in egui
    /// plattformadaptiv (⌘ auf macOS, Ctrl auf Linux/Windows).
    pub fn matches(&self, key: Key, m: &Modifiers) -> bool {
        self.key == Some(key)
            && m.command == self.modifiers.command
            && m.alt == self.modifiers.alt
            && m.shift == self.modifiers.shift
            && m.ctrl == self.modifiers.ctrl
    }

    /// Anzeige des Kürzels, z. B. „Shift+⌘S“, „Space“, „Backspace“, „Up“ („–“ bei `None`).
    pub fn display(&self) -> String {
        if let Some(text) = self.action.typed_char() {
            return text.to_string();
        }
        let Some(key) = self.key else {
            return "–".to_string();
        };
        let mut s = String::new();
        if self.modifiers.ctrl {
            s.push('⌃');
        }
        if self.modifiers.alt {
            s.push_str("Opt+");
        }
        if self.modifiers.shift {
            s.push_str("Shift+");
        }
        if self.modifiers.command {
            s.push('⌘');
        }
        s.push_str(&key_name(key));
        s
    }
}

/// Anzeigename einer Taste. Nur Symbole, die der UI-Font enthält (Test
/// `shortcut_labels_use_available_glyphs`) – sonst erscheinen Kästchen.
fn key_name(key: Key) -> String {
    match key {
        Key::Space => "Space".to_string(),
        Key::Escape => "Esc".to_string(),
        Key::Enter => "Enter".to_string(),
        Key::Backspace => "Backspace".to_string(),
        Key::Delete => "Delete".to_string(),
        Key::ArrowUp => "Up".to_string(),
        Key::ArrowDown => "Down".to_string(),
        Key::ArrowLeft => "Left".to_string(),
        Key::ArrowRight => "Right".to_string(),
        Key::Comma => ",".to_string(),
        Key::Period => ".".to_string(),
        Key::Equals => "=".to_string(),
        Key::Minus => "-".to_string(),
        Key::OpenBracket => "[".to_string(),
        Key::CloseBracket => "]".to_string(),
        Key::Num0 => "0".to_string(),
        Key::Num1 => "1".to_string(),
        Key::Num2 => "2".to_string(),
        Key::Num3 => "3".to_string(),
        Key::Num4 => "4".to_string(),
        Key::Num5 => "5".to_string(),
        Key::Num6 => "6".to_string(),
        Key::Num7 => "7".to_string(),
        Key::Num8 => "8".to_string(),
        Key::Num9 => "9".to_string(),
        k if (k as u8) >= (Key::A as u8) && (k as u8) <= (Key::Z as u8) => {
            let n = k as u8 - Key::A as u8;
            ((b'A' + n) as char).to_string()
        }
        other => format!("{other:?}"),
    }
}

/// Erstes Kürzel (mit Taste) zu einer Aktion – für die Menüanzeige.
pub fn shortcut_for(action: ShortcutAction) -> Option<&'static Shortcut> {
    ALL.iter().find(|s| s.action == action && s.key.is_some())
}

/// Menü-Label mit angehängtem Kürzel aus der Tabelle, z. B.
/// „Open Show…  ⌘O“ (zweispaltig; ohne Kürzel nur
/// das Label).
pub fn menu_label(label: &str, action: ShortcutAction) -> String {
    match shortcut_for(action).map(|s| s.display()) {
        Some(display) => format!("{label}  {display}"),
        None => label.to_string(),
    }
}

/// „Keyboard Shortcuts"-Fenster (Help-Menü, docs/TODO-offen.md Phase 5): rendert
/// die Tabelle gruppiert – dieselbe Quelle wie Menüs und `handle_hotkeys`.
pub fn draw_window(ctx: &egui::Context, open: &mut bool) {
    if !*open {
        return;
    }
    // Echtes OS-Fenster (in Headless-Tests: Overlay-Fallback).
    crate::gui::viewport_window::draw(
        ctx,
        &crate::gui::viewport_window::WindowSpec::new(
            "kuhplay-shortcuts",
            "Keyboard Shortcuts",
            [430.0, 660.0],
            [320.0, 240.0],
        ),
        open,
        &mut (),
        |_ctx, ui, _| {
            egui::ScrollArea::vertical().show(ui, draw_table);
        },
    );
}

/// Tabelle aller Tastenkürzel (Help-Fenster und Workspace Settings, Key Map).
pub fn draw_table(ui: &mut egui::Ui) {
    let mut group = "";
    for (n, sc) in ALL.iter().enumerate() {
        if sc.group != group {
            group = sc.group;
            ui.add_space(4.0);
            ui.label(RichText::new(group).strong().size(13.0));
            ui.separator();
        }
        // Eindeutige Grid-ID pro Zeile (sonst kollidieren die Widget-IDs und
        // egui stapelt die Zeilen übereinander).
        egui::Grid::new(ui.id().with(("sc_grid", n)))
            .num_columns(2)
            .spacing([24.0, 3.0])
            .show(ui, |ui| {
                ui.label(sc.label);
                ui.label(RichText::new(sc.display()).weak());
                ui.end_row();
            });
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new("⌘ = Command (macOS), Ctrl (Linux/Windows)")
            .weak()
            .small(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_has_label_and_group() {
        for sc in ALL {
            assert!(!sc.label.is_empty(), "Label fehlt bei {:?}", sc.action);
            assert!(!sc.group.is_empty(), "Gruppe fehlt bei {:?}", sc.action);
        }
    }

    #[test]
    fn key_modifier_combinations_are_unique() {
        // Dieselbe Taste+Modifikatoren darf nur eine Aktion auslösen –
        // sonst wäre die Tabelle uneindeutig.
        let mut seen = std::collections::HashSet::new();
        for sc in ALL {
            if let Some(key) = sc.key {
                let m = &sc.modifiers;
                let k = (key, m.command, m.alt, m.shift, m.ctrl);
                assert!(
                    seen.insert(k),
                    "doppeltes Kürzel: {} {:?}",
                    sc.display(),
                    sc.action
                );
            }
        }
    }

    #[test]
    fn display_renders_symbols() {
        assert_eq!(shortcut_for(ShortcutAction::Go).unwrap().display(), "Space");
        assert_eq!(
            shortcut_for(ShortcutAction::PanicAll).unwrap().display(),
            "Esc"
        );
        assert_eq!(
            shortcut_for(ShortcutAction::CloseOutput).unwrap().display(),
            "Shift+Esc"
        );
        assert_eq!(
            shortcut_for(ShortcutAction::OpenShow).unwrap().display(),
            "⌘O"
        );
        assert_eq!(
            shortcut_for(ShortcutAction::SaveShowAs).unwrap().display(),
            "Shift+⌘S"
        );
        assert_eq!(
            shortcut_for(ShortcutAction::PauseAll).unwrap().display(),
            "["
        );
        assert_eq!(
            shortcut_for(ShortcutAction::ResumeAll).unwrap().display(),
            "]"
        );
        assert_eq!(shortcut_for(ShortcutAction::Find).unwrap().display(), "⌘F");
        assert_eq!(
            shortcut_for(ShortcutAction::FindNext).unwrap().display(),
            "⌘G"
        );
        assert_eq!(
            shortcut_for(ShortcutAction::NewCue(CueType::Audio))
                .unwrap()
                .display(),
            "⌘1"
        );
        assert_eq!(
            shortcut_for(ShortcutAction::NewCue(CueType::Group))
                .unwrap()
                .display(),
            "⌘0"
        );
        // Reset All: F1.7 ⇧⌘R (Opt+⌘R in der Anzeige).
        let reset = ALL
            .iter()
            .find(|s| s.action == ShortcutAction::ResetAll)
            .unwrap();
        assert_eq!(reset.display(), "Opt+⌘R");
        assert!(shortcut_for(ShortcutAction::ResetAll).is_some());
    }

    #[test]
    fn matches_respects_exact_modifiers() {
        let go = shortcut_for(ShortcutAction::Go).unwrap();
        assert!(go.matches(Key::Space, &Modifiers::NONE));
        assert!(!go.matches(Key::Space, &Modifiers::COMMAND));
        assert!(!go.matches(Key::Enter, &Modifiers::NONE));
        let save_as = shortcut_for(ShortcutAction::SaveShowAs).unwrap();
        assert!(save_as.matches(
            Key::S,
            &Modifiers {
                command: true,
                shift: true,
                ..Modifiers::NONE
            }
        ));
        assert!(!save_as.matches(Key::S, &Modifiers::COMMAND));
        let move_up_alt = ALL
            .iter()
            .find(|s| s.action == ShortcutAction::MoveCueUp && s.modifiers.alt)
            .unwrap();
        assert!(move_up_alt.matches(
            Key::ArrowUp,
            &Modifiers {
                command: true,
                alt: true,
                ..Modifiers::NONE
            }
        ));
    }

    #[test]
    fn menu_label_appends_shortcut() {
        assert_eq!(
            menu_label("Open Show…", ShortcutAction::OpenShow),
            "Open Show…  ⌘O"
        );
        // Mit Standard-Kürzel (F1.7 ⇧⌘R) wird es ans Menü angehängt.
        assert_eq!(
            menu_label("Reset All", ShortcutAction::ResetAll),
            "Reset All  Opt+⌘R"
        );
        assert_eq!(
            menu_label("Group Cues", ShortcutAction::GroupCues),
            "Group Cues  Opt+⌘G"
        );
    }

    #[test]
    fn minimum_shortcut_set_is_covered() {
        // docs/TODO-offen.md Phase 5: Space=GO, Esc=Panic, ↑/↓=Playhead, ⌘-Zahlen,
        // Pause/Resume/Reset All, ⌘I/⌘K/⌘L, ⌘F, Delete, ⌘D, Group.
        for action in [
            ShortcutAction::Go,
            ShortcutAction::PanicAll,
            ShortcutAction::PlayheadUp,
            ShortcutAction::PlayheadDown,
            ShortcutAction::PauseAll,
            ShortcutAction::ResumeAll,
            ShortcutAction::ResetAll,
            ShortcutAction::ToggleInspector,
            ShortcutAction::ToggleToolbox,
            ShortcutAction::ToggleSidebar,
            ShortcutAction::Find,
            ShortcutAction::DeleteCue,
            ShortcutAction::DuplicateCues,
            ShortcutAction::GroupCues,
        ] {
            assert!(ALL.iter().any(|s| s.action == action), "fehlt: {action:?}");
        }
        // ⌘0, ⌘1, ⌘3 und ⌘5–⌘9 legen je einen festen Cue-Typ an, ⌘2 und ⌘4 bleiben
        // frei. Weitere Cue-Typen kommen über Toolbox und Menü.
        let mut digits: Vec<Key> = ALL
            .iter()
            .filter(|s| matches!(s.action, ShortcutAction::NewCue(_)))
            .filter_map(|s| s.key)
            .collect();
        digits.sort_by_key(|k| format!("{k:?}"));
        assert_eq!(digits.len(), 8, "genau acht ⌘-Ziffern für NewCue");
        assert!(
            digits.windows(2).all(|w| w[0] != w[1]),
            "jede ⌘-Ziffer nur einmal vergeben: {digits:?}"
        );
        for n in [0, 1, 3, 5, 6, 7, 8, 9] {
            let key = match n {
                0 => Key::Num0,
                1 => Key::Num1,
                3 => Key::Num3,
                5 => Key::Num5,
                6 => Key::Num6,
                7 => Key::Num7,
                8 => Key::Num8,
                _ => Key::Num9,
            };
            assert!(
                ALL.iter()
                    .any(|s| matches!(s.action, ShortcutAction::NewCue(_)) && s.key == Some(key)),
                "fehlende ⌘-Ziffer {n}"
            );
        }
    }
}
