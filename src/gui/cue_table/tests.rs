use super::*;
use crate::core::{CueType, GroupMode};

#[test]
fn cue_progress_clamps_to_unit_interval() {
    assert_eq!(cue_progress(Duration::ZERO, Duration::from_secs(10)), 0.0);
    assert_eq!(
        cue_progress(Duration::from_secs(5), Duration::from_secs(10)),
        0.5
    );
    assert_eq!(
        cue_progress(Duration::from_secs(20), Duration::from_secs(10)),
        1.0
    );
    // Unbekannte Dauer (Loops): kein Fortschritt.
    assert_eq!(cue_progress(Duration::from_secs(5), Duration::ZERO), 0.0);
}

#[test]
fn initial_edit_text_formats_times_as_timecode() {
    let mut cue = Cue::new("7", "Intro", CueType::Audio);
    cue.pre_wait = Duration::from_millis(1500);
    cue.duration = Duration::from_secs(12);
    cue.post_wait = Duration::ZERO;
    assert_eq!(initial_edit_text(EditField::Number, &cue), "7");
    assert_eq!(initial_edit_text(EditField::Name, &cue), "Intro");
    assert_eq!(initial_edit_text(EditField::PreWait, &cue), "00:01.500");
    assert_eq!(initial_edit_text(EditField::Duration, &cue), "00:12.000");
    assert_eq!(initial_edit_text(EditField::PostWait, &cue), "00:00.000");
}

#[test]
fn apply_cell_edit_updates_fields_and_keeps_invalid_times() {
    let mut list = CueList::new();
    let mut cue = Cue::new("1", "Alt", CueType::Audio);
    cue.pre_wait = Duration::from_secs(2);
    list.add(cue);
    let id = list.cues()[0].id;

    let widget_id = egui::Id::new("test");
    // Name + Nummer.
    apply_cell_edit(
        &mut list,
        &CellEdit {
            cue_id: id,
            field: EditField::Name,
            text: "Neu".to_string(),
            widget_id,
            focus_requested: false,
        },
    );
    apply_cell_edit(
        &mut list,
        &CellEdit {
            cue_id: id,
            field: EditField::Number,
            text: " 42 ".to_string(),
            widget_id,
            focus_requested: false,
        },
    );
    assert_eq!(list.cues()[0].name, "Neu");
    assert_eq!(list.cues()[0].number, "42");

    // Zeitfelder: gültig wird übernommen, ungültig verworfen.
    apply_cell_edit(
        &mut list,
        &CellEdit {
            cue_id: id,
            field: EditField::Duration,
            text: "01:04".to_string(),
            widget_id,
            focus_requested: false,
        },
    );
    assert_eq!(list.cues()[0].duration, Duration::from_secs(64));
    apply_cell_edit(
        &mut list,
        &CellEdit {
            cue_id: id,
            field: EditField::PreWait,
            text: "kaputt".to_string(),
            widget_id,
            focus_requested: false,
        },
    );
    assert_eq!(
        list.cues()[0].pre_wait,
        Duration::from_secs(2),
        "ungültige Zeit-Eingabe bleibt beim alten Wert"
    );

    // Unbekannte ID: kein Panic.
    apply_cell_edit(
        &mut list,
        &CellEdit {
            cue_id: Uuid::new_v4(),
            field: EditField::Name,
            text: "x".to_string(),
            widget_id,
            focus_requested: false,
        },
    );
}

#[test]
fn editable_field_at_picks_the_hit_cell() {
    let rects = [
        Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(60.0, 30.0),
        )),
        Some(egui::Rect::from_min_size(
            egui::pos2(60.0, 0.0),
            egui::vec2(200.0, 30.0),
        )),
        Some(egui::Rect::from_min_size(
            egui::pos2(260.0, 0.0),
            egui::vec2(84.0, 30.0),
        )),
        Some(egui::Rect::from_min_size(
            egui::pos2(344.0, 0.0),
            egui::vec2(84.0, 30.0),
        )),
        Some(egui::Rect::from_min_size(
            egui::pos2(428.0, 0.0),
            egui::vec2(84.0, 30.0),
        )),
    ];
    assert_eq!(
        editable_field_at(&rects, egui::pos2(10.0, 15.0)),
        Some(EditField::Number)
    );
    assert_eq!(
        editable_field_at(&rects, egui::pos2(100.0, 15.0)),
        Some(EditField::Name)
    );
    assert_eq!(
        editable_field_at(&rects, egui::pos2(300.0, 15.0)),
        Some(EditField::PreWait)
    );
    assert_eq!(
        editable_field_at(&rects, egui::pos2(400.0, 15.0)),
        Some(EditField::Duration)
    );
    assert_eq!(
        editable_field_at(&rects, egui::pos2(450.0, 15.0)),
        Some(EditField::PostWait)
    );
    // Außerhalb aller Zellen → kein Edit.
    assert_eq!(editable_field_at(&rects, egui::pos2(1000.0, 15.0)), None);
    // Versteckte Spalte (kein Rect) → kein Edit.
    let mut hidden_rects = rects;
    hidden_rects[EditField::Name as usize] = None;
    assert_eq!(
        editable_field_at(&hidden_rects, egui::pos2(100.0, 15.0)),
        None
    );
}

#[test]
fn column_spec_hides_and_sizes_columns() {
    let mut layout = CueColumnLayout::default();
    // Sichtbar + fest: initial + resizable (docs/TODO-offen.md Phase 3).
    assert!(is_resizable(&column_spec(col::STATUS, &layout)));
    assert!(is_resizable(&column_spec(col::DURATION, &layout)));
    // Name: remainder und NICHT resizable (füllt den Restplatz).
    assert!(!is_resizable(&column_spec(col::NAME, &layout)));
    // Versteckt: exact(0), nicht resizable.
    layout.hidden[col::TARGET] = true;
    assert!(!is_resizable(&column_spec(col::TARGET, &layout)));
}

/// Hilfsfunktion: Resizable-Flag einer Spalte lesen (egui_extras::Column
/// kapselt die Felder privat; hier über den Debug-Output).
fn is_resizable(column: &egui_extras::Column) -> bool {
    format!("{column:?}").contains("resizable: Some(true)")
}

/// Verschachtelte Gruppen: Zeilen in beliebiger Tiefe, eingeklappte
/// innere Gruppe verbirgt nur ihre eigenen Kinder.
#[test]
fn nested_group_rows_follow_depth_and_collapse() {
    let inner = Cue::new_group(
        "1.2",
        "inner",
        GroupMode::Timeline,
        vec![Cue::new("1.2.1", "enkel", CueType::Video)],
    );
    let mut outer = Cue::new_group(
        "1",
        "outer",
        GroupMode::Sequential,
        vec![Cue::new("1.1", "kind", CueType::Video), inner],
    );
    let rows_of = |g: &Cue| {
        let mut rows = Vec::new();
        push_child_rows(&mut rows, 0, &[], g);
        rows.iter().map(|r| r.path.clone()).collect::<Vec<_>>()
    };
    assert_eq!(rows_of(&outer), vec![vec![0], vec![1], vec![1, 0]]);

    let mut list = CueList::new();
    list.add(outer.clone());
    let enkel = RowRef {
        list_index: 0,
        path: vec![1, 0],
    };
    assert_eq!(enkel.depth(), 2);
    assert_eq!(enkel.cue(&list).unwrap().number, "1.2.1");

    outer.children[1].collapsed = true;
    assert_eq!(rows_of(&outer), vec![vec![0], vec![1]]);
}

#[test]
fn group_rows_are_detected_for_triangle() {
    // Deckt die Zeilenmodell-Logik ab: eingeklappte Gruppen ohne Kinder.
    let mut list = CueList::new();
    list.add(Cue::new_group(
        "1",
        "g",
        GroupMode::Timeline,
        vec![Cue::new("1.1", "kind", CueType::Audio)],
    ));
    list.add(Cue::new("2", "solo", CueType::Audio));
    // (Direkte rows-Logik ist in draw() – hier nur die Vorbedingung.)
    assert_eq!(list.cues()[0].cue_type, CueType::Group);
    assert!(!list.cues()[0].collapsed);
}
