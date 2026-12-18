//! Tastatur-Aktionen wie in QLab: Panic/Pause/Load/Preview für die
//! Auswahl, Audition, Sequenz-Navigation, Felder direkt bearbeiten,
//! Umnummerieren, Cue/Playhead per Nummer, Load to Time.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::ShowApp;
use crate::core::{ContinueMode, Cue, CueStatus, CueType};
use crate::engine::EngineCommand;
use crate::gui::shortcuts::ShortcutAction;

/// Kleiner Eingabe-Dialog (⌘R, ⌘J, ⇧⌘J, ⌘T).
#[derive(Debug, Clone, PartialEq)]
pub struct QuickDialog {
    pub kind: QuickDialogKind,
    /// Haupteingabe (Nummer, Startnummer oder Zeit).
    pub text: String,
    /// Schrittweite (nur Umnummerieren).
    pub step: String,
    /// Fokus beim ersten Frame setzen.
    pub focus: bool,
}

/// Art des Eingabe-Dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickDialogKind {
    Renumber,
    SelectCue,
    PlayheadToCue,
    LoadToTime,
}

impl QuickDialogKind {
    fn title(self) -> &'static str {
        match self {
            QuickDialogKind::Renumber => "Renumber Selected Cues",
            QuickDialogKind::SelectCue => "Select Cue",
            QuickDialogKind::PlayheadToCue => "Move Playhead to Cue",
            QuickDialogKind::LoadToTime => "Load to Time",
        }
    }
}

/// Feld im Inspector, das beim nächsten Zeichnen den Fokus bekommt (O, T).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorFocus {
    Notes,
    Target,
}

/// Wie lange das zweite S als „zweimal" zählt, wenn die Panic-Zeit 0 ist.
const DOUBLE_TAP: Duration = Duration::from_millis(500);

impl ShowApp {
    /// Ausgewählte Cue-IDs in Listenreihenfolge (auch Gruppen-Kinder).
    fn selected_in_order(&self) -> Vec<Uuid> {
        let list = self.carts.active();
        let selection: HashSet<Uuid> = list.selection().iter().copied().collect();
        let mut out = Vec::new();
        let mut stack: Vec<&Cue> = list.cues().iter().rev().collect();
        while let Some(cue) = stack.pop() {
            if selection.contains(&cue.id) {
                out.push(cue.id);
            }
            stack.extend(cue.children.iter().rev());
        }
        out
    }

    /// Top-Level-Index des Cues (bzw. seiner Gruppe) in der aktiven Liste.
    fn top_index_of(&self, id: Uuid) -> Option<usize> {
        fn contains(cue: &Cue, id: Uuid) -> bool {
            cue.id == id || cue.children.iter().any(|c| contains(c, id))
        }
        self.carts
            .active()
            .cues()
            .iter()
            .position(|c| contains(c, id))
    }

    /// Laufende Cues der Auswahl (bei Gruppen deren laufende Inhalte).
    fn active_in_selection(&self) -> Vec<(Uuid, CueType)> {
        fn collect(cue: &Cue, out: &mut Vec<(Uuid, CueType)>) {
            if cue.status.is_active() {
                out.push((cue.id, cue.cue_type));
            }
            for child in &cue.children {
                collect(child, out);
            }
        }
        let mut out = Vec::new();
        for id in self.selected_in_order() {
            if let Some(cue) = self.carts.find_cue_any(id) {
                collect(cue, &mut out);
            }
        }
        out.sort_by_key(|(id, _)| *id);
        out.dedup_by_key(|(id, _)| *id);
        out
    }

    /// S: ausgewählte Cues über die Panic-Zeit ausblenden und stoppen;
    /// ein zweites S während des Ausblendens stoppt sie sofort hart.
    pub fn panic_selected(&mut self) {
        if let Some((ids, _)) = self.selected_panic.take() {
            self.hard_stop_cues(&ids);
            return;
        }
        let active = self.active_in_selection();
        if active.is_empty() {
            return;
        }
        let ids: Vec<Uuid> = active.iter().map(|(id, _)| *id).collect();
        if self.panic_duration.is_zero() {
            self.hard_stop_cues(&ids);
            // Zweites S kurz danach bleibt wirkungslos (schon gestoppt).
            return;
        }
        let commands = self.fade_out_commands(&active, false);
        self.dispatch(commands);
        self.selected_panic = Some((ids, Instant::now() + self.panic_duration.max(DOUBLE_TAP)));
        self.remote_dirty = true;
    }

    /// Ausgeblendete Auswahl nach Ablauf der Panic-Zeit stoppen.
    pub(super) fn finish_selected_panic(&mut self) {
        if self
            .selected_panic
            .as_ref()
            .is_some_and(|(_, deadline)| Instant::now() >= *deadline)
        {
            if let Some((ids, _)) = self.selected_panic.take() {
                self.hard_stop_cues(&ids);
            }
        }
    }

    fn hard_stop_cues(&mut self, ids: &[Uuid]) {
        let mut commands = Vec::new();
        for id in ids {
            commands.extend(self.carts.stop_running(*id));
        }
        self.dispatch(commands);
        self.remote_dirty = true;
    }

    /// P: ausgewählte Cues pausieren; sind alle schon pausiert, fortsetzen.
    pub fn pause_resume_selected(&mut self) {
        let ids: Vec<Uuid> = self.selected_in_order();
        let statuses: Vec<(Uuid, CueStatus)> = ids
            .iter()
            .filter_map(|id| self.carts.find_cue_any(*id).map(|c| (*id, c.status)))
            .filter(|(_, s)| s.is_active())
            .collect();
        if statuses.is_empty() {
            return;
        }
        let all_paused = statuses.iter().all(|(_, s)| *s == CueStatus::Paused);
        let mut commands = Vec::new();
        for (id, status) in statuses {
            if all_paused {
                commands.extend(self.carts.resume_running(id));
            } else if status != CueStatus::Paused {
                commands.extend(self.carts.pause_running(id));
            }
        }
        self.dispatch(commands);
        self.remote_dirty = true;
    }

    /// L: zuletzt ausgewählten Cue laden (startbereit halten) und den
    /// Playhead auf ihn setzen.
    pub fn load_selected(&mut self) {
        let Some(id) = self.carts.active().primary_selection() else {
            return;
        };
        if let Some(index) = self.top_index_of(id) {
            self.carts.set_cursor(index);
        }
        let path = self
            .carts
            .find_cue_any(id)
            .and_then(|c| c.target_path.clone());
        self.dispatch(vec![EngineCommand::Load { cue_id: id, path }]);
        self.remote_dirty = true;
    }

    /// V: ausgewählte Cues einzeln abspielen – Playhead bleibt, Auto-Continue
    /// und Auto-Follow lösen nicht aus (wie QLab-Preview).
    pub fn preview_selected(&mut self) {
        let ids = self.selected_in_order();
        let mut commands = Vec::new();
        for id in ids {
            let cmds = self.carts.active_mut().preview_id(id);
            if !cmds.is_empty() {
                self.previewing.insert(id);
            }
            commands.extend(cmds);
        }
        self.dispatch(commands);
        self.remote_dirty = true;
    }

    /// ⌥Space / ⌥V: GO bzw. Vorschau einmalig im Audition-Modus.
    pub fn audition_once(&mut self, preview: bool) {
        let previous = self.audition_mode;
        self.audition_mode = true;
        if preview {
            self.preview_selected();
        } else {
            self.go_now();
        }
        self.audition_mode = previous;
    }

    /// Läuft der Cue als Vorschau (ohne Ketten)?
    pub(super) fn is_previewing(&self, id: Uuid) -> bool {
        self.previewing.contains(&id)
    }

    /// `=` / `-`: Playhead zum Anfang der nächsten bzw. vorherigen Sequenz
    /// (Cues, die über Auto-Continue/-Follow verbunden sind, bilden eine).
    pub fn move_playhead_sequence(&mut self, forward: bool) {
        let cues = self.carts.active().cues();
        if cues.is_empty() {
            return;
        }
        let linked = |i: usize| cues[i].continue_mode != ContinueMode::Off;
        let mut i = self.carts.cursor().min(cues.len() - 1);
        if forward {
            while i + 1 < cues.len() && linked(i) {
                i += 1;
            }
            i = (i + 1).min(cues.len() - 1);
        } else {
            // Anfang der eigenen Sequenz, dann den der vorherigen.
            while i > 0 && linked(i - 1) {
                i -= 1;
            }
            if i > 0 {
                i -= 1;
                while i > 0 && linked(i - 1) {
                    i -= 1;
                }
            }
        }
        self.carts.set_cursor(i);
    }

    /// `>` / `<`: alle Gruppen auf- bzw. zuklappen.
    pub fn set_all_groups_collapsed(&mut self, collapsed: bool) {
        let list = self.carts.active_mut();
        for index in 0..list.len() {
            list.set_collapsed(index, collapsed);
        }
    }

    /// C: Continue-Modus der Auswahl durchschalten (Off → Auto-Continue →
    /// Auto-Follow → Off), ausgehend vom zuletzt ausgewählten Cue.
    pub fn cycle_continue_selected(&mut self) {
        let list = self.carts.active_mut();
        let Some(primary) = list.primary_selection() else {
            return;
        };
        let current = list
            .find_cue(primary)
            .map(|c| c.continue_mode)
            .unwrap_or_default();
        let all = ContinueMode::ALL;
        let next = all[(all.iter().position(|m| *m == current).unwrap_or(0) + 1) % all.len()];
        for id in list.selection().to_vec() {
            if let Some(cue) = list.find_cue_mut(id) {
                cue.continue_mode = next;
            }
        }
    }

    /// ⌘A: alle Cues der aktiven Liste auswählen.
    pub fn select_all(&mut self) {
        let list = self.carts.active_mut();
        let ids: Vec<Uuid> = list.cues().iter().map(|c| c.id).collect();
        let Some(first) = ids.first().copied() else {
            return;
        };
        list.select_id(Some(first));
        for id in ids.into_iter().skip(1) {
            list.toggle_select_id(id);
        }
    }

    /// ⇧⌘G: vorheriger Find-Treffer.
    pub fn find_previous(&mut self) {
        let list = self.carts.active_mut();
        super::cue_table::find_previous_hit(list, &mut self.ui.find);
    }

    /// N/Q/E/D/W: Feld des zuletzt ausgewählten Cues in der Liste bearbeiten.
    pub fn edit_selected_field(&mut self, ctx: &egui::Context, field: super::cue_table::EditField) {
        if let Some(id) = self.carts.active().primary_selection() {
            super::cue_table::request_cell_edit(ctx, id, field);
        }
    }

    /// O/T: Notizen bzw. Target im Inspector bearbeiten. T bei Medien-Cues
    /// öffnet direkt die Dateiauswahl (wie QLab).
    pub fn edit_selected_in_inspector(&mut self, focus: InspectorFocus) {
        let Some(id) = self.carts.active().primary_selection() else {
            return;
        };
        self.ui.inspector_visible = true;
        self.ui.inspector_tab = super::InspectorTab::Basics;
        let media = self.carts.find_cue_any(id).is_some_and(|c| {
            matches!(c.cue_type, CueType::Audio | CueType::Video | CueType::Image)
        });
        if focus == InspectorFocus::Target && media {
            if let Some(path) = crate::gui::inspector::pick_media_file() {
                if let Some(cue) = self.carts.active_mut().find_cue_mut(id) {
                    cue.target_path = Some(path);
                }
            }
            return;
        }
        self.inspector_focus = Some(focus);
    }

    /// Öffnet einen Eingabe-Dialog (⌘R, ⌘J, ⇧⌘J, ⌘T).
    pub fn open_quick_dialog(&mut self, kind: QuickDialogKind) {
        let text = match kind {
            QuickDialogKind::Renumber => self
                .selected_in_order()
                .first()
                .and_then(|id| self.carts.find_cue_any(*id))
                .map(|c| c.number.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "1".to_string()),
            QuickDialogKind::LoadToTime => "0:00".to_string(),
            _ => String::new(),
        };
        self.quick_dialog = Some(QuickDialog {
            kind,
            text,
            step: "1".to_string(),
            focus: true,
        });
    }

    /// Wendet den offenen Dialog an. `Err` = Eingabe ungültig (Dialog bleibt).
    pub fn apply_quick_dialog(&mut self) -> Result<(), String> {
        let Some(dialog) = self.quick_dialog.clone() else {
            return Ok(());
        };
        match dialog.kind {
            QuickDialogKind::Renumber => {
                let start: f64 = dialog
                    .text
                    .trim()
                    .replace(',', ".")
                    .parse()
                    .map_err(|_| "Start must be a number".to_string())?;
                let step: f64 = dialog
                    .step
                    .trim()
                    .replace(',', ".")
                    .parse()
                    .ok()
                    .filter(|s: &f64| *s > 0.0)
                    .ok_or_else(|| "Increment must be a positive number".to_string())?;
                self.renumber_selected(start, step);
            }
            QuickDialogKind::SelectCue => {
                let id = self
                    .cue_id_by_number(dialog.text.trim())
                    .ok_or_else(|| format!("No cue {}", dialog.text.trim()))?;
                self.carts.active_mut().select_id(Some(id));
            }
            QuickDialogKind::PlayheadToCue => {
                let id = self
                    .cue_id_by_number(dialog.text.trim())
                    .ok_or_else(|| format!("No cue {}", dialog.text.trim()))?;
                if let Some(index) = self.top_index_of(id) {
                    self.carts.set_cursor(index);
                }
            }
            QuickDialogKind::LoadToTime => {
                let at = crate::core::parse_timecode(&dialog.text)
                    .ok_or_else(|| "Time as MM:SS or HH:MM:SS".to_string())?;
                self.load_selected_to_time(at);
            }
        }
        self.quick_dialog = None;
        Ok(())
    }

    /// Cue (auch in Gruppen) mit dieser Nummer in der aktiven Liste.
    fn cue_id_by_number(&self, number: &str) -> Option<Uuid> {
        if number.is_empty() {
            return None;
        }
        let mut stack: Vec<&Cue> = self.carts.active().cues().iter().collect();
        while let Some(cue) = stack.pop() {
            if cue.number == number {
                return Some(cue.id);
            }
            stack.extend(cue.children.iter());
        }
        None
    }

    /// Nummeriert die Auswahl ab `start` in Schritten von `step` neu;
    /// Nummern anderer Cues werden übersprungen (keine Doppelten).
    pub fn renumber_selected(&mut self, start: f64, step: f64) {
        let ids = self.selected_in_order();
        if ids.is_empty() {
            return;
        }
        let selected: HashSet<Uuid> = ids.iter().copied().collect();
        let mut taken: HashSet<String> = HashSet::new();
        let mut stack: Vec<&Cue> = self.carts.active().cues().iter().collect();
        while let Some(cue) = stack.pop() {
            if !selected.contains(&cue.id) && !cue.number.is_empty() {
                taken.insert(cue.number.clone());
            }
            stack.extend(cue.children.iter());
        }
        let format = |n: f64| {
            let rounded = (n * 1000.0).round() / 1000.0;
            if rounded.fract() == 0.0 {
                format!("{}", rounded as i64)
            } else {
                format!("{rounded}")
            }
        };
        let mut n = start;
        let list = self.carts.active_mut();
        for id in ids {
            while taken.contains(&format(n)) {
                n += step;
            }
            let number = format(n);
            taken.insert(number.clone());
            if let Some(cue) = list.find_cue_mut(id) {
                cue.number = number;
            }
            n += step;
        }
    }

    /// ⌘T: ausgewählte Medien-Cues so laden, dass sie beim Start bei `at`
    /// beginnen; der Playhead geht auf den ersten.
    pub fn load_selected_to_time(&mut self, at: Duration) {
        let ids = self.selected_in_order();
        let Some(first) = ids.first().copied() else {
            return;
        };
        if let Some(index) = self.top_index_of(first) {
            self.carts.set_cursor(index);
        }
        let mut commands = Vec::new();
        for id in ids {
            let Some(cue) = self.carts.find_cue_any(id) else {
                continue;
            };
            if matches!(cue.cue_type, CueType::Audio | CueType::Video) {
                self.load_to.insert(id, at);
                commands.push(EngineCommand::Load {
                    cue_id: id,
                    path: cue.target_path.clone(),
                });
            }
        }
        // Vorlade-Menge mit der neuen Startposition neu senden.
        self.preload_sent.clear();
        self.dispatch(commands);
    }

    /// Startposition aus Load to Time (bis der Cue gestartet ist).
    pub fn loaded_to_time(&self, id: Uuid) -> Option<Duration> {
        self.load_to.get(&id).copied()
    }
}

/// Zeichnet den offenen Eingabe-Dialog.
pub fn draw_quick_dialog(ctx: &egui::Context, app: &mut ShowApp) {
    let Some(mut dialog) = app.quick_dialog.clone() else {
        return;
    };
    let mut close = false;
    let mut apply = false;
    let error_id = egui::Id::new("kuhplay/quick_dialog_error");
    egui::Window::new(dialog.kind.title())
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 120.0])
        .show(ctx, |ui| {
            let label = match dialog.kind {
                QuickDialogKind::Renumber => "Start with",
                QuickDialogKind::LoadToTime => "Time",
                _ => "Cue number",
            };
            egui::Grid::new("quick_dialog_grid").show(ui, |ui| {
                ui.label(label);
                let r = ui.add(egui::TextEdit::singleline(&mut dialog.text).desired_width(120.0));
                app.text_field_ids.insert(r.id);
                if dialog.focus {
                    r.request_focus();
                    dialog.focus = false;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    apply = true;
                }
                ui.end_row();
                if dialog.kind == QuickDialogKind::Renumber {
                    ui.label("Increment by");
                    let r =
                        ui.add(egui::TextEdit::singleline(&mut dialog.step).desired_width(120.0));
                    app.text_field_ids.insert(r.id);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        apply = true;
                    }
                    ui.end_row();
                }
            });
            if let Some(error) = ctx.data(|d| d.get_temp::<String>(error_id)) {
                ui.colored_label(crate::gui::theme::palette::PANIC, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    close = true;
                }
                if ui.button("OK").clicked() {
                    apply = true;
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                close = true;
            }
        });
    app.quick_dialog = Some(dialog);
    if close {
        app.quick_dialog = None;
        ctx.data_mut(|d| d.remove::<String>(error_id));
    } else if apply {
        match app.apply_quick_dialog() {
            Ok(()) => ctx.data_mut(|d| d.remove::<String>(error_id)),
            Err(error) => ctx.data_mut(|d| d.insert_temp(error_id, error)),
        }
    }
}

impl ShowApp {
    /// Namen der Tasten, auf denen Cue-Hotkey-Trigger liegen (alle Listen).
    pub(super) fn cue_hotkey_names(&self) -> HashSet<String> {
        let mut names = HashSet::new();
        for ci in 0..self.carts.cart_count() {
            let mut stack: Vec<&Cue> = self.carts.cart(ci).cues().iter().collect();
            while let Some(cue) = stack.pop() {
                for trigger in &cue.triggers {
                    if let crate::core::CueTrigger::Hotkey(name) = trigger {
                        names.insert(name.clone());
                    }
                }
                stack.extend(cue.children.iter());
            }
        }
        names
    }

    /// Führt eine der QLab-Tastaturaktionen aus (Tastatur und Menü).
    /// Bearbeiten geht nur im Edit-Modus.
    pub fn run_qlab_action(&mut self, action: ShortcutAction, ctx: &egui::Context) {
        use super::cue_table::EditField;
        use ShortcutAction as A;
        let editable = !self.show_mode;
        match action {
            A::PanicSelected => self.panic_selected(),
            A::PauseResumeSelected => self.pause_resume_selected(),
            A::LoadSelected => self.load_selected(),
            A::PreviewSelected => self.preview_selected(),
            A::AuditionGo => self.audition_once(false),
            A::AuditionPreview => self.audition_once(true),
            A::ToggleAudition => {
                let on = !self.audition_mode;
                self.set_audition_mode(on);
            }
            A::EditMode => self.set_show_mode(false),
            A::ShowMode => self.set_show_mode(true),
            A::NextSequence => self.move_playhead_sequence(true),
            A::PreviousSequence => self.move_playhead_sequence(false),
            A::ExpandGroups => self.set_all_groups_collapsed(false),
            A::CollapseGroups => self.set_all_groups_collapsed(true),
            A::Warnings => self.ui.status_window_open = true,
            A::SelectAll => self.select_all(),
            A::FindPrevious => {
                self.ui.find.open = true;
                self.find_previous();
            }
            A::SelectCue => self.open_quick_dialog(QuickDialogKind::SelectCue),
            A::PlayheadToCue => self.open_quick_dialog(QuickDialogKind::PlayheadToCue),
            A::LoadToTime => self.open_quick_dialog(QuickDialogKind::LoadToTime),
            _ if !editable => {}
            A::Renumber => self.open_quick_dialog(QuickDialogKind::Renumber),
            A::EditNumber => self.edit_selected_field(ctx, EditField::Number),
            A::EditName => self.edit_selected_field(ctx, EditField::Name),
            A::EditPreWait => self.edit_selected_field(ctx, EditField::PreWait),
            A::EditDuration => self.edit_selected_field(ctx, EditField::Duration),
            A::EditPostWait => self.edit_selected_field(ctx, EditField::PostWait),
            A::EditNotes => self.edit_selected_in_inspector(InspectorFocus::Notes),
            A::EditTarget => self.edit_selected_in_inspector(InspectorFocus::Target),
            A::CycleContinue => self.cycle_continue_selected(),
            _ => {}
        }
        self.remote_dirty = true;
    }
}
