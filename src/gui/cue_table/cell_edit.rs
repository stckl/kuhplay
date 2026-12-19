//! Inline-Zellen-Editor: Felder, Starttext, Übernahme, Treffer-Test.

use super::*;

/// Inline-Edit-Feld einer Zelle (Doppelklick, docs/TODO-offen.md Phase 3).
/// Inline bearbeitbares Feld einer Cue-Zeile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditField {
    Number,
    Name,
    PreWait,
    Duration,
    PostWait,
}

/// Anzahl der inline-editierbaren Felder (Index in `cell_rects`).
pub(super) const EDIT_FIELD_COUNT: usize = 5;

/// Editierbare Felder in `cell_rects`-Reihenfolge.
pub(super) const EDIT_FIELDS: [EditField; EDIT_FIELD_COUNT] = [
    EditField::Number,
    EditField::Name,
    EditField::PreWait,
    EditField::Duration,
    EditField::PostWait,
];

/// Zustand einer laufenden Zellen-Editor-Session (egui temp data).
#[derive(Debug, Clone)]
pub(super) struct CellEdit {
    /// Editierter Cue (auch Group-Kind möglich).
    pub(super) cue_id: Uuid,
    /// Editiertes Feld.
    pub(super) field: EditField,
    /// Text-Puffer.
    pub(super) text: String,
    /// Widget-ID des TextEdit (Fokus + Esc-Gate, siehe `cell_edit_active_id`).
    pub(super) widget_id: egui::Id,
    /// Fokus noch nicht erhalten – pro Frame erneut anfordern.
    pub(super) focus_requested: bool,
}

/// Rendert den Zellen-Editor, wenn diese Zelle editiert wird.
/// Rückgabe: `true`, wenn der Editor gerendert wurde (Zelle ist im Edit).
pub(super) fn render_cell_editor(
    ui: &mut egui::Ui,
    edit: &mut Option<CellEdit>,
    commit_edit: &mut Option<CellEdit>,
    cancel_edit: &mut bool,
    cue_id: Uuid,
    field: EditField,
) -> bool {
    let Some(e) = edit.as_mut() else {
        return false;
    };
    if e.cue_id != cue_id || e.field != field {
        return false;
    }
    let monospace = matches!(
        field,
        EditField::PreWait | EditField::Duration | EditField::PostWait
    );
    let response = ui.add(
        egui::TextEdit::singleline(&mut e.text)
            .id(e.widget_id)
            .desired_width(f32::INFINITY)
            .font(if monospace {
                egui::TextStyle::Monospace
            } else {
                egui::TextStyle::Body
            }),
    );
    // Enter oder Fokusverlust (Klick daneben) übernimmt, Esc bricht ab.
    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if enter || (!esc && response.lost_focus()) {
        *commit_edit = Some(e.clone());
    } else if esc {
        *cancel_edit = true;
    }
    true
}

/// Start-Text eines Zellen-Editors (aktueller Wert, Zeiten als
/// Timecode `MM:SS.mmm`).
pub(super) fn initial_edit_text(field: EditField, cue: &Cue) -> String {
    match field {
        EditField::Number => cue.number.clone(),
        EditField::Name => cue.name.clone(),
        EditField::PreWait => format_timecode(cue.pre_wait),
        EditField::Duration => format_timecode(cue.duration),
        EditField::PostWait => format_timecode(cue.post_wait),
    }
}

/// Wendet einen abgeschlossenen Zellen-Edit an (Enter/Fokusverlust).
/// Ungültige Zeit-Eingaben werden verworfen (alter Wert bleibt).
pub(super) fn apply_cell_edit(cue_list: &mut CueList, edit: &CellEdit) {
    let Some(cue) = cue_list.find_cue_mut(edit.cue_id) else {
        return;
    };
    match edit.field {
        EditField::Number => {
            let text = edit.text.trim();
            if !text.is_empty() {
                cue.number = text.to_string();
            }
        }
        EditField::Name => cue.name = edit.text.clone(),
        EditField::PreWait => {
            if let Some(d) = parse_timecode(&edit.text) {
                cue.pre_wait = d;
            }
        }
        EditField::Duration => {
            if let Some(d) = parse_timecode(&edit.text) {
                cue.duration = d;
            }
        }
        EditField::PostWait => {
            if let Some(d) = parse_timecode(&edit.text) {
                cue.post_wait = d;
            }
        }
    }
}

/// Welche editierbare Zelle liegt an `pos`? (erste passende Spalte)
pub(super) fn editable_field_at(
    rects: &[Option<egui::Rect>; EDIT_FIELD_COUNT],
    pos: egui::Pos2,
) -> Option<EditField> {
    EDIT_FIELDS
        .iter()
        .find(|f| rects[**f as usize].is_some_and(|r| r.contains(pos)))
        .copied()
}
