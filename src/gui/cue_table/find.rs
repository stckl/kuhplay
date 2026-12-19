//! Suche in der Cue-Liste: Treffer, Weiter/Zurück, Find-Leiste.

use super::*;

/// Stabile Widget-ID der Find-Leiste (⌘F requested den Fokus darauf).
pub fn find_bar_id() -> egui::Id {
    egui::Id::new("kuhplay_find_bar")
}

/// Ein Find-Treffer: flacher Zeilen-Bezug (Top-Level oder Group-Kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindHit {
    /// Index in `CueList::cues()` (Top-Level; bei Kindern die Gruppe).
    pub list_index: usize,
    /// Index des Kindes in der Top-Level-Gruppe, unter dem der Treffer liegt
    /// (`None` = Top-Level-Cue; bei verschachtelten Gruppen der äußerste Index).
    pub child: Option<usize>,
    /// Cue-ID (für Selektion).
    pub id: Uuid,
}

/// Matcht ein Cue den Suchbegriff? Case-insensitive `contains` über
/// Q-Nummer, Name und Notes (docs/TODO-offen.md Phase 5). Leerer Begriff matcht
/// nichts (damit die Liste nicht komplett „leer markiert" wird).
pub fn cue_matches(cue: &Cue, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return false;
    }
    cue.number.to_lowercase().contains(&q)
        || cue.name.to_lowercase().contains(&q)
        || cue.notes.to_lowercase().contains(&q)
}

/// Alle Treffer in Anzeigereihenfolge (Top-Level + sichtbare Group-Kinder,
/// wie die Tabellenzeilen in [`draw`]).
pub fn find_hits(list: &CueList, query: &str) -> Vec<FindHit> {
    let mut hits = Vec::new();
    for (i, cue) in list.cues().iter().enumerate() {
        if cue_matches(cue, query) {
            hits.push(FindHit {
                list_index: i,
                child: None,
                id: cue.id,
            });
        }
        if cue.cue_type == CueType::Group && !cue.collapsed {
            for (c, child) in cue.children.iter().enumerate() {
                child_hits(child, i, c, query, &mut hits);
            }
        }
    }
    hits
}

/// Treffer in einem Gruppen-Kind und (aufgeklappt) seinen Kindern.
pub(super) fn child_hits(
    cue: &Cue,
    list_index: usize,
    child: usize,
    query: &str,
    hits: &mut Vec<FindHit>,
) {
    if cue_matches(cue, query) {
        hits.push(FindHit {
            list_index,
            child: Some(child),
            id: cue.id,
        });
    }
    if cue.cue_type == CueType::Group && !cue.collapsed {
        for grandchild in &cue.children {
            child_hits(grandchild, list_index, child, query, hits);
        }
    }
}

/// Nächster Treffer: Playhead (Cursor) + Selektion auf den Treffer setzen
/// (die Auto-Scroll-Logik in [`draw`] scrollt zur Cursor-Zeile). Wrappt
/// am Ende; bei geändertem Suchbegriff wird wieder vorne begonnen.
pub fn find_next_hit(list: &mut CueList, find: &mut FindState) {
    if find.query != find.query_prev {
        find.current = 0;
        find.query_prev = find.query.clone();
    }
    let hits = find_hits(list, &find.query);
    if hits.is_empty() {
        find.current = 0;
        return;
    }
    let idx = find.current % hits.len();
    let hit = hits[idx];
    list.set_cursor(hit.list_index);
    list.select_id(Some(hit.id));
    find.current += 1;
}

/// Vorheriger Find-Treffer (⇧⌘G): der vor dem zuletzt gezeigten.
pub fn find_previous_hit(list: &mut CueList, find: &mut FindState) {
    if find.query != find.query_prev {
        find.current = 0;
        find.query_prev = find.query.clone();
    }
    let hits = find_hits(list, &find.query);
    if hits.is_empty() {
        find.current = 0;
        return;
    }
    let n = hits.len();
    // `current` zeigt hinter den zuletzt gezeigten Treffer.
    let shown = (find.current + n - 1) % n;
    let idx = if find.current == 0 {
        n - 1
    } else {
        (shown + n - 1) % n
    };
    let hit = hits[idx];
    list.set_cursor(hit.list_index);
    list.select_id(Some(hit.id));
    find.current = idx + 1;
}

/// Zeichnet die Find-Leiste über der Cue-Liste (docs/TODO-offen.md Phase 5).
///
/// Enter = nächster Treffer (⌘G = Find Next; ⌘G landet in
/// `handle_hotkeys` auf derselben Funktion), Esc schließt die Leiste.
/// Die Textfeld-ID wird in `text_field_ids` registriert, damit das
/// Hotkey-Gate (Space/Esc/Panic) tippen in der Leiste nicht blockiert.
pub fn draw_find_bar(
    ui: &mut egui::Ui,
    list: &mut CueList,
    find: &mut FindState,
    text_field_ids: &mut std::collections::HashSet<egui::Id>,
) {
    // Key-Status VOR dem Widget lesen (ein TextEdit kann Enter konsumieren).
    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    egui::Frame::none()
        .inner_margin(egui::Margin::symmetric(0.0, 2.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                icons::draw(ui, Icon::MagnifyingGlass, 13.0, palette::TEXT);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut find.query)
                        .id(find_bar_id())
                        .hint_text("Find cue by number, name or notes…  (⌘F)")
                        .desired_width(280.0),
                );
                text_field_ids.insert(resp.id);
                if resp.has_focus() && enter {
                    find_next_hit(list, find);
                }
                if escape && (resp.has_focus() || resp.lost_focus()) {
                    find.open = false;
                }
                let q = find.query.trim();
                if !q.is_empty() {
                    let hits = find_hits(list, q);
                    let text = if hits.is_empty() {
                        "No matches".to_string()
                    } else {
                        format!("{}/{}", find.current.min(hits.len()), hits.len())
                    };
                    ui.label(RichText::new(text).weak().small());
                }
                let close = ui.add(
                    egui::Button::new(RichText::new("✕").small()).min_size(egui::vec2(20.0, 20.0)),
                );
                if close.clicked() {
                    find.open = false;
                }
                close.on_hover_text("Close find bar (Esc)");
            });
        });
}
