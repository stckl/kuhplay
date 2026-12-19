//! [`CueList`]: lineare Cue-Liste mit Playhead, GO-Logik und Group-Kaskadierung.
//!
//! Die Liste kennt weder UI noch Engine – sie erzeugt lediglich
//! [`EngineCommand`]s ([`GoOutcome`]), die der Aufrufer an die Engine sendet.
//!
//! ## Playhead-Modell
//!
//! * `cursor` zeigt auf das *nächste* Standby-Cue (ab dort wird gesucht).
//! * [`CueList::go`] triggert das nächste armed Standby-Cue ab `cursor` und
//!   rückt den Playhead automatisch weiter.
//! * **Sequential/Loop/Shuffle-Gruppen** splicen ihre Kinder an die Cursor-
//!   Position in die Liste ein (jedes GO triggert das nächste Kind).
//! * **Simultaneous/Timeline-Gruppen** triggern alle armed Kinder in einem GO.
//! * **Control-Cues** wirken auf die Liste selbst (Start/Stop/Pause/Load/
//!   Reset/Devamp/GoTo/Arm/Disarm) und sind Sofort-Cues.

/// Maximale Verschachtelung von Control-Cue-Aktionen (Zyklus-Guard, Review G0).
const MAX_CONTROL_DEPTH: u32 = 32;

thread_local! {
    /// Rekursionstiefe laufender Control-Cue-Aktionen (Zyklus-Erkennung).
    static CONTROL_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

mod control;
mod editing;
mod go;
mod running;
mod selection;
mod status;

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::cue::{fresh_seed, shuffle_deterministic};
use crate::core::error::{ShowError, ShowResult};
use crate::core::slideshow::SlideNav;
use crate::core::Timecode;
use crate::core::{ContinueMode, ControlAction, Cue, CueStatus, CueType, GroupMode};
use crate::engine::EngineCommand;

fn default_cart_name() -> String {
    "Cart 1".to_string()
}

/// Ausgangszustand eines GO: Index des getriggerten Cues + erzeugte Commands.
#[derive(Debug, Clone)]
pub struct GoOutcome {
    /// Index des getriggerten (Top-Level-)Cues in der Liste.
    pub index: usize,
    /// Engine-Commands, die an die Playback-Engine gesendet werden sollen.
    pub commands: Vec<EngineCommand>,
}

/// Wohin ein per Drag & Drop gezogener Cue relativ zur Zielzeile kommt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPlace {
    /// Direkt vor die Zielzeile (in deren Liste).
    Before,
    /// Direkt hinter die Zielzeile (in deren Liste).
    After,
    /// In die Ziel-Gruppe, als letzte Kinder.
    Into,
    /// In die Ziel-Gruppe, als erste Kinder.
    IntoFirst,
}

/// Lineare Cue-Liste mit Playhead und GO-Trigger (Command-Pattern).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CueList {
    cues: Vec<Cue>,
    /// Selektion: UUIDs der selektierten Cues (inkl. Group-Kinder,
    /// docs/TODO-offen.md Phase 3 Item 7). Reihenfolge = Klick-Reihenfolge; die
    /// „primäre" Selektion (Inspector) ist der zuletzt geklickte Cue.
    /// UUID-basiert: Selektion überlebt Einfügen/Löschen/Verschieben.
    #[serde(default)]
    selection: Vec<Uuid>,
    /// Anker für ⇧-Klick (Bereichsauswahl); wird bei jedem Klick gesetzt.
    #[serde(default)]
    selection_anchor: Option<Uuid>,
    /// Playhead: Index des nächsten zu triggernden Cues.
    cursor: usize,
    /// Name des Carts (für [`crate::core::CartManager`]).
    #[serde(default = "default_cart_name")]
    name: String,
    /// Per GO neu gestartete Cues: Das `Stopped` der alten Instanz kommt von
    /// der Engine erst danach und darf den neuen Lauf nicht beenden.
    #[serde(skip)]
    restarted: std::collections::HashSet<Uuid>,
}

impl Default for CueList {
    fn default() -> Self {
        Self {
            cues: Vec::new(),
            selection: Vec::new(),
            selection_anchor: None,
            cursor: 0,
            name: default_cart_name(),
            restarted: Default::default(),
        }
    }
}

impl CueList {
    /// Neue, leere Cue-Liste.
    pub fn new() -> Self {
        Self::default()
    }

    /// Neue, leere Cue-Liste mit Namen (Cart).
    pub fn with_name(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// Name des Carts.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Hängt einen Cue an.
    pub fn add(&mut self, cue: Cue) {
        self.cues.push(cue);
    }

    /// Fügt einen Cue an `index` ein (geklemmt auf `0..=len`).
    /// Der Playhead wird verschoben, wenn er auf oder hinter der
    /// Einfügeposition liegt (zeigt dann weiter auf denselben Cue).
    /// Die Selektion ist UUID-basiert und braucht keine Korrektur.
    pub fn insert(&mut self, index: usize, cue: Cue) {
        let index = index.min(self.cues.len());
        self.cues.insert(index, cue);
        if self.cursor >= index {
            self.cursor += 1;
        }
    }

    /// Fügt `cue` an einer Drop-Position ein: vor/hinter die Zielzeile (in
    /// deren Liste – oberste Ebene oder Gruppe) bzw. als letztes/erstes Kind
    /// in die Ziel-Gruppe. Ohne (bekanntes) Ziel ans Ende der Liste.
    pub fn insert_at(&mut self, target: Option<(Uuid, DropPlace)>, mut cue: Cue) {
        if let Some((t, place)) = target {
            let into = matches!(place, DropPlace::Into | DropPlace::IntoFirst);
            if into {
                if let Some(group) = self
                    .find_cue_mut(t)
                    .filter(|c| c.cue_type == CueType::Group)
                {
                    cue.parent_group = Some(t);
                    let at = if place == DropPlace::IntoFirst {
                        0
                    } else {
                        group.children.len()
                    };
                    group.children.insert(at, cue);
                    return;
                }
            }
            if let Some((parent, i)) = locate(&self.cues, t) {
                let at = i + usize::from(place != DropPlace::Before);
                match parent {
                    None => self.insert(at, cue),
                    Some(group_id) => {
                        if let Some(group) = self.find_cue_mut(group_id) {
                            cue.parent_group = Some(group_id);
                            group.children.insert(at.min(group.children.len()), cue);
                        }
                    }
                }
                return;
            }
        }
        let end = self.cues.len();
        self.insert(end, cue);
    }

    /// Entfernt einen Cue (Top-Level) anhand seines Index.
    pub fn remove(&mut self, index: usize) -> ShowResult<()> {
        if index >= self.cues.len() {
            return Err(ShowError::CueNotFound(format!("index {index}")));
        }
        let removed_id = self.cues[index].id;
        self.cues.remove(index);
        // Playhead hinter dem entfernten Cue korrigieren; die Selektion
        // verliert die entfernte ID (UUIDs sonst stabil).
        if self.cursor > index {
            self.cursor -= 1;
        }
        self.selection.retain(|id| *id != removed_id);
        if self.selection_anchor == Some(removed_id) {
            self.selection_anchor = None;
        }
        Ok(())
    }

    /// Entfernt einen Cue anhand seiner ID – Top-Level-Cue oder Group-Kind
    /// (docs/TODO-offen.md Phase 3 Item 7: Kinder sind selektierbar/löschbar).
    /// Rückgabe: `true`, wenn ein Cue entfernt wurde.
    pub fn remove_by_id(&mut self, id: Uuid) -> bool {
        if let Some(index) = self.index_of_id(id) {
            let _ = self.remove(index);
            return true;
        }
        // Group-Kind: aus der Kinder-Liste der Eltern-Gruppe entfernen.
        for cue in &mut self.cues {
            if let Some(pos) = cue.children.iter().position(|c| c.id == id) {
                cue.children.remove(pos);
                self.selection.retain(|sid| *sid != id);
                if self.selection_anchor == Some(id) {
                    self.selection_anchor = None;
                }
                return true;
            }
        }
        false
    }

    /// Nächste freie Q-Nummer (höchste vorhandene Nummer + 1).
    ///
    /// Rekursive Suche über alle Cues (inkl. Group-Kinder); die führenden
    /// Ziffern der Nummer werden verglichen („5.1" zählt als 5). Nicht-
    /// numerische Nummern werden ignoriert. Bei leerer Liste → 1. Anders
    /// als `len() + 1` entstehen so auch nach Löschen keine doppelten
    /// Nummern (dieselbe Nummer wird nie zweimal vergeben).
    pub fn next_free_number(&self) -> u32 {
        fn leading_number(number: &str) -> Option<u32> {
            let digits: String = number.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                None
            } else {
                digits.parse().ok()
            }
        }
        fn scan(cues: &[Cue], max: &mut u32) {
            for cue in cues {
                if let Some(n) = leading_number(&cue.number) {
                    *max = (*max).max(n);
                }
                scan(&cue.children, max);
            }
        }
        let mut max = 0;
        scan(&self.cues, &mut max);
        max.saturating_add(1)
    }

    /// Anzahl der Top-Level-Cues.
    pub fn len(&self) -> usize {
        self.cues.len()
    }

    /// `true`, wenn die Liste leer ist.
    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    /// Alle Top-Level-Cues (nur lesend).
    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }

    /// Alle Top-Level-Cues (mutabel, z. B. für UI-Editing).
    pub fn cues_mut(&mut self) -> &mut Vec<Cue> {
        &mut self.cues
    }

    /// Playhead-Position (Index des nächsten Cues).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Setzt den Playhead direkt (Operator-Eingriff: Klick auf die Cue-Nummer
    /// oder Pfeiltasten in der UI). Wird auf `0..=len` geklemmt – `len`
    /// bedeutet „Playhead hinter dem letzten Cue" (GO triggert nichts).
    ///
    /// Beendete Cues ab dem Playhead werden wieder bereit: GO läuft von hier in
    /// Listenreihenfolge weiter und springt nicht über schon gespielte Cues.
    /// Laufende Cues bleiben unberührt.
    pub fn set_cursor(&mut self, index: usize) {
        self.cursor = index.min(self.cues.len());
        for cue in self.cues.iter_mut().skip(self.cursor) {
            if matches!(
                cue.status,
                CueStatus::Completed | CueStatus::Stopped | CueStatus::Error
            ) {
                cue.reset_status_recursive();
            }
        }
    }

    /// Anzahl aktiver Cues (Pre-Wait/Playing/Paused/Post-Wait).
    pub fn running_count(&self) -> usize {
        self.cues.iter().filter(|c| c.status.is_active()).count()
    }

    /// Nächster Standby-Cue ab dem Playhead (für "Next:"-Anzeige).
    pub fn standby(&self) -> Option<&Cue> {
        self.cues
            .iter()
            .skip(self.cursor)
            .find(|c| c.is_armed && c.status == CueStatus::Standby)
    }

    /// Nächster Standby-Cue ab dem Playhead (mutabel, z. B. für das
    /// Notes-Feld im Masthead).
    pub fn standby_mut(&mut self) -> Option<&mut Cue> {
        self.cues
            .iter_mut()
            .skip(self.cursor)
            .find(|c| c.is_armed && c.status == CueStatus::Standby)
    }

    // ------------------------------------------------------------------
    // Selektion (UUID-basiert, Mehrfachauswahl; docs/TODO-offen.md Phase 3)
    // ------------------------------------------------------------------
}

/// Fade eines Gruppen-Kinds für Fade-In/-Out der Gruppe. Eigene Fade-ID: das
/// `Finished` dazu gehört zu keinem Cue der Liste.
pub(crate) fn group_fade(
    target: Uuid,
    from: Option<f32>,
    volume: f32,
    opacity: f32,
    duration: Duration,
    stop_when_done: bool,
) -> EngineCommand {
    EngineCommand::Fade {
        cue_id: Uuid::new_v4(),
        target_cue: Some(target),
        from,
        volume: Some(volume),
        opacity: Some(opacity),
        duration,
        curve: crate::core::FadeCurve::Decibel,
        stop_when_done,
    }
}

/// Triggert ein Gruppen-Kind. Rückgabe: `true`, wenn es läuft (bzw. im
/// Pre-Wait ist); Sofort-Cues und ungültige Kinder sind gleich fertig bzw. Error.
/// `inherited`: Daten der Eltern-Gruppen (siehe [`CueList::effective_data`]) –
/// HTML-Kinder bekommen sie, ergänzt um ihre eigenen Startdaten.
fn trigger_child(
    child: &mut Cue,
    inherited: Option<&serde_json::Value>,
    commands: &mut Vec<EngineCommand>,
) -> bool {
    // Verschachtelte Gruppe: startet ihre eigenen Kinder (Timeline: alle,
    // Sequential/Shuffle: das erste) und gilt als ein Schritt der Eltern-Gruppe.
    if child.cue_type == CueType::Group {
        let merged = merge_data(inherited.cloned(), &child.data_json_text);
        return start_nested_group(child, merged.as_ref(), commands);
    }
    if child.validate_trigger().is_err() {
        // Ungültige Konfiguration → Kind geht in Error (kein Panic).
        let _ = child.transition_status(CueStatus::Error);
        return false;
    }
    match child.build_trigger_command() {
        // Sofort-Cues (Stop/JSON/Network/MIDI/DMX) innerhalb
        // einer Gruppe gelten direkt als abgeschlossen.
        Some(
            cmd @ (EngineCommand::StopAll
            | EngineCommand::PushJson { .. }
            | EngineCommand::SendNetwork { .. }
            | EngineCommand::SendMidi { .. }
            | EngineCommand::SendDmx { .. }
            | EngineCommand::SendHttpPost { .. }),
        ) => {
            let _ = child.transition_status(CueStatus::Completed);
            commands.push(cmd);
            false
        }
        Some(cmd) => {
            let next = if child.pre_wait > Duration::ZERO {
                CueStatus::PreWait
            } else {
                CueStatus::Playing
            };
            let _ = child.transition_status(next);
            commands.push(cmd);
            push_volume_command(child, commands);
            push_initial_html_data(child, inherited, commands);
            true
        }
        None => {
            let _ = child.transition_status(CueStatus::Completed);
            false
        }
    }
}

/// IDs der laufenden HTML-Cues unter `cue` (inkl. `cue` selbst).
fn collect_running_html(cue: &Cue, out: &mut Vec<Uuid>) {
    if cue.cue_type == CueType::Html && cue.status.is_active() {
        out.push(cue.id);
    }
    for child in &cue.children {
        collect_running_html(child, out);
    }
}

/// IDs aller HTML-/Text-Cues unter `cue` (inkl. verschachtelter Gruppen).
fn collect_animated_ids(cue: &Cue, out: &mut Vec<Uuid>) {
    if matches!(cue.cue_type, CueType::Html | CueType::Text) {
        out.push(cue.id);
    }
    for child in &cue.children {
        collect_animated_ids(child, out);
    }
}

/// Startet eine Gruppe, die selbst Kind einer Gruppe ist. Rückgabe wie
/// [`trigger_child`]: `true`, solange die Gruppe läuft (sonst sofort fertig).
/// Weiter geht es über die Fertig-Meldungen der Kinder
/// ([`CueList::advance_group`]).
fn start_nested_group(
    group: &mut Cue,
    inherited: Option<&serde_json::Value>,
    commands: &mut Vec<EngineCommand>,
) -> bool {
    let group_id = group.id;
    group.group_iterations_done = 0;
    let running = match group.group_mode {
        GroupMode::Timeline => {
            let mut any_running = false;
            for child in &mut group.children {
                if !child.is_armed || child.status != CueStatus::Standby {
                    continue;
                }
                child.parent_group = Some(group_id);
                any_running |= trigger_child(child, inherited, commands);
            }
            any_running
        }
        GroupMode::Sequential | GroupMode::Shuffle => {
            group.group_play_order = play_order(group, 0);
            let mut started = false;
            for id in group.group_play_order.clone() {
                let Some(child) = group.children.iter_mut().find(|c| c.id == id) else {
                    continue;
                };
                if !child.is_armed || child.status != CueStatus::Standby {
                    continue;
                }
                child.parent_group = Some(group_id);
                if trigger_child(child, inherited, commands) {
                    started = true;
                    break;
                }
            }
            started
        }
    };
    let _ = group.transition_status(if running {
        CueStatus::Playing
    } else {
        CueStatus::Completed
    });
    running
}

/// Abspielreihenfolge einer Sequential/Shuffle-Gruppe für Durchgang `pass`:
/// List-Reihenfolge bzw. gemischt. Feste Shuffle-ID → jeder Durchgang hat
/// seine eigene, aber reproduzierbare Reihenfolge (der erste entspricht
/// [`Cue::shuffled_children`]); „new order each run" würfelt frei.
fn play_order(group: &Cue, pass: u32) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = group.children.iter().map(|c| c.id).collect();
    if group.group_mode == GroupMode::Shuffle {
        let seed = if group.group_shuffle_each_run {
            fresh_seed()
        } else {
            group
                .shuffle_seed()
                .wrapping_add(u64::from(pass).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        };
        shuffle_deterministic(&mut ids, seed);
    }
    ids
}

/// HTML-Cue mit Startdaten (`data_json_text`): Daten direkt nach dem Start
/// mitschicken – die Engine stellt sie nach dem Laden zu, vor dem Trigger
/// „in", die Seite ist also gleich befüllt. Ungültiges JSON meldet die
/// Problemanzeige; hier wird es übergangen.
fn push_initial_html_data(
    cue: &Cue,
    inherited: Option<&serde_json::Value>,
    commands: &mut Vec<EngineCommand>,
) {
    if cue.cue_type != CueType::Html {
        return;
    }
    if let Some(payload) = merge_data(inherited.cloned(), &cue.data_json_text) {
        commands.push(EngineCommand::PushJson {
            target: cue.id,
            payload,
        });
    }
}

/// Startdaten zusammenführen: `own` (JSON-Text eines Cues) ergänzt bzw.
/// überschreibt die geerbten Daten (oberste Ebene der Objekte). Leerer oder
/// ungültiger Text ändert nichts.
pub(crate) fn merge_data(
    inherited: Option<serde_json::Value>,
    own: &str,
) -> Option<serde_json::Value> {
    let own = (!own.trim().is_empty())
        .then(|| serde_json::from_str::<serde_json::Value>(own).ok())
        .flatten();
    match (inherited, own) {
        (Some(serde_json::Value::Object(mut base)), Some(serde_json::Value::Object(add))) => {
            base.extend(add);
            Some(serde_json::Value::Object(base))
        }
        (_, Some(own)) => Some(own),
        (base, None) => base,
    }
}

/// Hängt ein `SetVolume`-Command an, wenn die Cue-Lautstärke ≠ 1.0 ist
/// (Audio/Video-Cues). Die Engine setzt die Lautstärke unmittelbar nach
/// dem `Play`-Command – so startet das Medium mit korrektem Pegel.
fn push_volume_command(cue: &Cue, commands: &mut Vec<EngineCommand>) {
    if matches!(cue.cue_type, CueType::Audio | CueType::Video)
        && (cue.volume - 1.0).abs() > f32::EPSILON
    {
        commands.push(EngineCommand::SetVolume {
            cue_id: cue.id,
            volume: cue.volume.clamp(0.0, 1.0),
        });
    }
}

/// Vergibt einem ( geklonten ) Cue und allen Kindern frische UUIDs
/// („Duplicate": Kopien dürfen nie dieselbe ID teilen – sonst würde
/// Engine-Feedback/Selektion auf Original und Kopie wirken).
fn reassign_ids(cue: &mut Cue) {
    cue.id = Uuid::new_v4();
    for child in &mut cue.children {
        reassign_ids(child);
    }
}

/// Fundort eines Cues: (Gruppe – `None` = oberste Ebene, Index darin).
fn locate(cues: &[Cue], id: Uuid) -> Option<(Option<Uuid>, usize)> {
    fn walk(cues: &[Cue], parent: Option<Uuid>, id: Uuid) -> Option<(Option<Uuid>, usize)> {
        for (i, cue) in cues.iter().enumerate() {
            if cue.id == id {
                return Some((parent, i));
            }
            if let Some(found) = walk(&cue.children, Some(cue.id), id) {
                return Some(found);
            }
        }
        None
    }
    walk(cues, None, id)
}

/// Nimmt einen Cue (beliebige Tiefe) aus der Liste.
fn take(cues: &mut Vec<Cue>, id: Uuid) -> Option<Cue> {
    if let Some(i) = cues.iter().position(|c| c.id == id) {
        return Some(cues.remove(i));
    }
    cues.iter_mut().find_map(|c| take(&mut c.children, id))
}

/// Alle IDs (beliebige Tiefe) in List-Reihenfolge (Eltern vor Kindern).
fn document_order(cues: &[Cue], out: &mut Vec<Uuid>) {
    for cue in cues {
        out.push(cue.id);
        document_order(&cue.children, out);
    }
}

/// Enthält `cues` (beliebige Tiefe) die ID?
fn contains_id(cues: &[Cue], id: Uuid) -> bool {
    cues.iter()
        .any(|c| c.id == id || contains_id(&c.children, id))
}

#[cfg(test)]
mod tests;
