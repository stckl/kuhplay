//! Tests der Cue-Liste: GO, Gruppen, Control-Cues, Drag & Drop, Status.

use super::*;
use crate::core::LoopMode;

fn audio(number: &str) -> Cue {
    Cue::new(number, number, CueType::Audio).with_target("/media/x.wav")
}

/// Liste: 1, G[2.1, 2.2, 2.3], 3 – liefert (Liste, IDs nach Nummer).
fn grouped() -> (CueList, std::collections::HashMap<&'static str, Uuid>) {
    let mut list = CueList::new();
    let kids = vec![
        Cue::new("2.1", "a", CueType::Wait),
        Cue::new("2.2", "b", CueType::Wait),
        Cue::new("2.3", "c", CueType::Wait),
    ];
    let mut ids = std::collections::HashMap::new();
    let one = Cue::new("1", "eins", CueType::Wait);
    let group = Cue::new_group("2", "Gruppe", GroupMode::Timeline, kids);
    let three = Cue::new("3", "drei", CueType::Wait);
    ids.insert("1", one.id);
    ids.insert("2", group.id);
    for c in &group.children {
        ids.insert(
            match c.number.as_str() {
                "2.1" => "2.1",
                "2.2" => "2.2",
                _ => "2.3",
            },
            c.id,
        );
    }
    ids.insert("3", three.id);
    list.add(one);
    list.add(group);
    list.add(three);
    (list, ids)
}

fn numbers(cues: &[Cue]) -> Vec<String> {
    cues.iter().map(|c| c.number.clone()).collect()
}

#[test]
fn drag_reorders_children_inside_a_group() {
    let (mut list, ids) = grouped();
    assert!(list.move_by_id(ids["2.1"], ids["2.3"], false), "nach unten");
    assert_eq!(numbers(&list.cues()[1].children), ["2.2", "2.3", "2.1"]);
    assert!(list.move_by_id(ids["2.1"], ids["2.2"], false), "nach oben");
    assert_eq!(numbers(&list.cues()[1].children), ["2.1", "2.2", "2.3"]);
}

#[test]
fn drag_moves_cues_out_of_and_into_groups() {
    let (mut list, ids) = grouped();
    // Kind auf oberste Ebene (vor Cue 3).
    assert!(list.move_by_id(ids["2.2"], ids["3"], false));
    assert_eq!(numbers(list.cues()), ["1", "2", "2.2", "3"]);
    assert_eq!(list.find_cue(ids["2.2"]).unwrap().parent_group, None);
    // Oberste Ebene an eine Stelle in der Gruppe (vor 2.3).
    assert!(list.move_by_id(ids["1"], ids["2.3"], false));
    assert_eq!(numbers(&list.cues()[0].children), ["2.1", "1", "2.3"]);
    assert_eq!(
        list.find_cue(ids["1"]).unwrap().parent_group,
        Some(ids["2"])
    );
    // Auf die Gruppen-Zeile = als letztes Kind hinein.
    assert!(list.move_by_id(ids["3"], ids["2"], true));
    assert_eq!(numbers(&list.cues()[0].children), ["2.1", "1", "2.3", "3"]);
}

#[test]
fn a_group_cannot_be_dropped_into_itself() {
    let (mut list, ids) = grouped();
    assert!(!list.move_by_id(ids["2"], ids["2.1"], false));
    assert!(!list.move_by_id(ids["2"], ids["2"], true));
    assert_eq!(numbers(list.cues()), ["1", "2", "3"]);
}

#[test]
fn drag_moves_a_multi_selection_together() {
    let (mut list, ids) = grouped();
    // 1 und 2.2 gemeinsam vor 3 ziehen.
    assert!(list.move_ids_by_id(&[ids["2.2"], ids["1"]], ids["3"], false));
    assert_eq!(numbers(list.cues()), ["2", "1", "2.2", "3"]);
    assert_eq!(numbers(&list.cues()[0].children), ["2.1", "2.3"]);
    assert_eq!(list.selection(), [ids["1"], ids["2.2"]]);
    // Beide gemeinsam in die Gruppe.
    assert!(list.move_ids_by_id(&[ids["1"], ids["2.2"]], ids["2"], true));
    assert_eq!(numbers(list.cues()), ["2", "3"]);
    assert_eq!(
        numbers(&list.cues()[0].children),
        ["2.1", "2.3", "1", "2.2"]
    );
    assert_eq!(
        list.find_cue(ids["1"]).unwrap().parent_group,
        Some(ids["2"])
    );
    // In derselben Liste nach unten: hinter das Ziel.
    assert!(list.move_ids_by_id(&[ids["2.1"], ids["2.3"]], ids["1"], false));
    assert_eq!(
        numbers(&list.cues()[0].children),
        ["1", "2.1", "2.3", "2.2"]
    );
}

#[test]
fn multi_drag_keeps_children_of_a_dragged_group_inside_it() {
    let (mut list, ids) = grouped();
    assert!(list.move_ids_by_id(&[ids["2"], ids["2.1"]], ids["1"], false));
    assert_eq!(numbers(list.cues()), ["2", "1", "3"]);
    assert_eq!(numbers(&list.cues()[0].children), ["2.1", "2.2", "2.3"]);
    // Ziel in der Auswahl bzw. in einer gezogenen Gruppe: abgelehnt.
    assert!(!list.move_ids_by_id(&[ids["1"], ids["3"]], ids["3"], false));
    assert!(!list.move_ids_by_id(&[ids["1"], ids["2"]], ids["2.2"], false));
    // Kein Gruppen-Ziel: nichts geht verloren.
    assert!(!list.move_ids_by_id(&[ids["1"]], ids["3"], true));
    assert_eq!(numbers(list.cues()), ["2", "1", "3"]);
}

/// GO des Bedieners: ein schon gespielter bzw. noch laufender Cue am
/// Playhead startet (neu); das `Stopped` der alten Instanz beendet den
/// neuen Lauf nicht. Nach einem Stop-Cue bleibt der Playhead stehen.
#[test]
fn operator_go_restarts_played_cues_and_stays_on_stop() {
    let mut list = CueList::new();
    let mut text = Cue::new("1", "Text", CueType::Wait);
    text.duration = Duration::from_secs(60);
    let text_id = text.id;
    list.add(text);
    list.add(Cue::new("2", "Blackout", CueType::Stop));
    list.add(audio("3"));
    let _ = list.go_operator().unwrap();
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
    // Zweiter Durchlauf, der Text läuft noch: GO startet ihn neu.
    list.set_cursor(0);
    let outcome = list.go_operator().unwrap();
    assert_eq!(outcome.index, 0);
    assert!(outcome
        .commands
        .contains(&EngineCommand::Stop { cue_id: text_id }));
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
    // Das späte Stopped der alten Instanz beendet den neuen Lauf nicht.
    list.set_status(text_id, CueStatus::Stopped).unwrap();
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
    // Stop-Cue: Playhead bleibt darauf, auch beim nächsten GO.
    let outcome = list.go_operator().unwrap();
    assert_eq!(outcome.index, 1);
    assert_eq!(list.cursor(), 1, "playhead stays on the stop cue");
    let outcome = list.go_operator().unwrap();
    assert_eq!(outcome.index, 1, "GO on stop just stops again");
    assert_eq!(list.cursor(), 1);
    assert_eq!(
        list.cues()[2].status,
        CueStatus::Standby,
        "cue after stop not started"
    );

    // Ein Control-Cue „Stop“ hält den Playhead nicht an.
    let mut list = CueList::new();
    list.add(Cue::new("1", "stop all", CueType::Control).with_control(ControlAction::Stop));
    list.add(audio("2"));
    let _ = list.go_operator().unwrap();
    assert_eq!(list.cursor(), 1, "control stop moves on");
}

/// Stop ohne Ziel beendet auch laufende Gruppen (die Engine kennt sie
/// nicht); Stop auf eine Gruppe stoppt deren Kinder.
#[test]
fn stop_control_cue_stops_running_groups() {
    let mut list = CueList::new();
    let group = Cue::new_group("1", "G", GroupMode::Sequential, vec![audio("1.1")]);
    list.add(group);
    list.add(Cue::new("2", "stop", CueType::Control).with_control(ControlAction::Stop));
    let _ = list.go().unwrap();
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
    let outcome = list.go().unwrap();
    assert!(outcome.commands.contains(&EngineCommand::StopAll));
    assert_eq!(list.cues()[0].status, CueStatus::Stopped, "group stopped");
    assert_eq!(list.cues()[0].children[0].status, CueStatus::Stopped);
    assert_eq!(
        list.cues()[1].status,
        CueStatus::Completed,
        "control cue itself done"
    );

    let mut list = CueList::new();
    list.add(Cue::new_group(
        "1",
        "G",
        GroupMode::Sequential,
        vec![audio("1.1")],
    ));
    list.add(
        Cue::new("2", "stop G", CueType::Control)
            .with_control(ControlAction::Stop)
            .with_control_target("1"),
    );
    let _ = list.go().unwrap();
    let child = list.cues()[0].children[0].id;
    let outcome = list.go().unwrap();
    assert!(
        outcome
            .commands
            .contains(&EngineCommand::Stop { cue_id: child }),
        "children of the target group are stopped: {:?}",
        outcome.commands
    );
    assert_eq!(list.cues()[0].status, CueStatus::Stopped);
}

#[test]
fn shift_range_selects_rows_inside_and_across_groups() {
    let (mut list, ids) = grouped();
    list.select_id(Some(ids["2.1"]));
    list.select_range_to(ids["2.3"]);
    assert_eq!(list.selection(), [ids["2.1"], ids["2.2"], ids["2.3"]]);
    list.select_id(Some(ids["1"]));
    list.select_range_to(ids["2.2"]);
    assert_eq!(
        list.selection(),
        [ids["1"], ids["2"], ids["2.1"], ids["2.2"]]
    );
}

#[test]
fn html_cue_sends_its_initial_data_right_after_start() {
    let mut list = CueList::new();
    let mut cue = Cue::new("1", "Zeitplan", CueType::Html)
        .with_html_source(crate::core::HtmlSource::inline("<html></html>"));
    cue.data_json_text = r#"{"speakers": []}"#.to_string();
    let id = cue.id;
    list.add(cue);
    let outcome = list.go().expect("GO");
    let kinds: Vec<&str> = outcome
        .commands
        .iter()
        .map(|c| match c {
            EngineCommand::PlayHtml { .. } => "play",
            EngineCommand::PushJson { target, .. } if target == &id => "data",
            _ => "other",
        })
        .collect();
    let play = kinds.iter().position(|k| *k == "play").expect("PlayHtml");
    let data = kinds.iter().position(|k| *k == "data").expect("PushJson");
    assert!(play < data, "Daten nach dem Start: {kinds:?}");
}

#[test]
fn go_triggers_next_standby_cue_and_advances_playhead() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));

    let outcome = list.go().expect("GO must trigger");
    assert_eq!(outcome.index, 0);
    assert_eq!(outcome.commands.len(), 1);
    assert!(matches!(outcome.commands[0], EngineCommand::Play { .. }));
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
    assert_eq!(list.cursor(), 1);
    assert_eq!(list.selected_index(), Some(0));

    let outcome = list.go().expect("second GO must trigger");
    assert_eq!(outcome.index, 1);
    assert!(list.go().is_none(), "stream exhausted");
}

#[test]
fn go_with_pre_wait_enters_pre_wait_state() {
    let mut list = CueList::new();
    list.add(audio("1").with_pre_wait(Duration::from_millis(500)));
    let _ = list.go().unwrap();
    assert_eq!(list.cues()[0].status, CueStatus::PreWait);
    // Engine-Started bewegt den Cue weiter nach Playing.
    let id = list.cues()[0].id;
    list.set_status(id, CueStatus::Playing).unwrap();
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
}

#[test]
fn next_free_number_is_highest_plus_one() {
    let mut list = CueList::new();
    assert_eq!(list.next_free_number(), 1, "leere Liste startet bei 1");
    list.add(audio("1"));
    list.add(audio("2"));
    list.add(audio("3"));
    assert_eq!(list.next_free_number(), 4);
    // Löschen erzeugt eine Lücke – die Nummer wird NICHT neu vergeben.
    list.remove(1).unwrap();
    assert_eq!(list.next_free_number(), 4);
    // Group-Kinder zählen mit („5.1" → 5).
    list.add(Cue::new_group(
        "5",
        "g",
        GroupMode::Timeline,
        vec![audio("5.1")],
    ));
    assert_eq!(list.next_free_number(), 6);
    // Nicht-numerische Nummern werden ignoriert.
    let mut list2 = CueList::new();
    list2.add(audio("A"));
    assert_eq!(list2.next_free_number(), 1);
}

#[test]
fn stop_cue_finishes_instantly() {
    let mut list = CueList::new();
    list.add(Cue::new("1", "Blackout", CueType::Stop));
    let outcome = list.go().expect("stop cue must trigger");
    assert_eq!(outcome.commands, vec![EngineCommand::StopAll]);
    assert_eq!(list.cues()[0].status, CueStatus::Completed);
}

#[test]
fn control_cue_reset_resets_the_whole_show() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    list.add(Cue::new("3", "Reset", CueType::Control).with_control(ControlAction::Reset));

    let _ = list.go().unwrap(); // "1" läuft
    assert_eq!(list.cues()[0].status, CueStatus::Playing);

    let _ = list.go().unwrap(); // "2" läuft
    let outcome = list.go().unwrap(); // Reset-Cue
    assert!(
        outcome.commands.is_empty(),
        "Reset erzeugt keine Engine-Commands"
    );
    assert_eq!(outcome.index, 2);
    assert_eq!(
        list.cues()[2].status,
        CueStatus::Completed,
        "Reset-Cue selbst abgeschlossen"
    );
    assert_eq!(list.cursor(), 0, "Playhead zurückgesetzt");
    assert!(list
        .cues()
        .iter()
        .all(|c| c.status == CueStatus::Standby || c.number == "3"));
}

#[test]
fn control_cue_goto_moves_playhead_to_target() {
    let mut list = CueList::new();
    list.add(
        Cue::new("1", "Jump to 3", CueType::Control)
            .with_control(ControlAction::GoTo)
            .with_control_target("3"),
    );
    list.add(audio("2"));
    list.add(audio("3"));

    let outcome = list.go().unwrap(); // GoTo-Cue (Sofort-Cue)
    assert!(outcome.commands.is_empty());
    assert_eq!(outcome.index, 0);
    assert_eq!(list.cues()[0].status, CueStatus::Completed);
    assert_eq!(list.cursor(), 2, "Playhead steht auf Ziel-Cue \"3\"");

    let outcome = list.go().unwrap();
    assert_eq!(
        outcome.index, 2,
        "nächster GO triggert das Ziel (überspringt \"2\")"
    );
}

/// Liste 1, 2 (Auto-Continue), 3 = Sprung auf 1 (`limit`), 4.
fn loop_list(limit: Option<u32>) -> CueList {
    let mut list = CueList::new();
    list.add(audio("1"));
    let mut two = audio("2");
    two.continue_mode = ContinueMode::AutoContinue;
    list.add(two);
    let mut jump = Cue::new("3", "Loop", CueType::Control)
        .with_control(ControlAction::Jump)
        .with_control_target("1");
    jump.jump_limit = limit;
    list.add(jump);
    list.add(audio("4"));
    list
}

/// Spielt Cue `number` zu Ende (Engine-Feedback) und liefert, was danach
/// gestartet wurde.
fn finish(list: &mut CueList, number: &str) -> Vec<EngineCommand> {
    let id = list.cues().iter().find(|c| c.number == number).unwrap().id;
    let _ = list.set_status(id, CueStatus::Playing);
    list.set_status_with_follow(id, CueStatus::Completed).1
}

fn started(commands: &[EngineCommand], list: &CueList) -> Vec<String> {
    commands
        .iter()
        .filter_map(|c| match c {
            EngineCommand::Play { cue_id, .. } => list
                .cues()
                .iter()
                .find(|q| q.id == *cue_id)
                .map(|q| q.number.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn jump_loops_count_times_then_continues() {
    let mut list = loop_list(Some(2));
    let jump = 2;
    for round in 1..=2 {
        // 1 per GO (erste Runde) bzw. vom Sprung gestartet.
        if round == 1 {
            list.go().unwrap();
        }
        finish(&mut list, "1");
        list.go().unwrap(); // 2
        let cmds = finish(&mut list, "2"); // Auto-Continue → Sprung → 1
        assert_eq!(started(&cmds, &list), vec!["1"], "Runde {round}");
        assert_eq!(list.cues()[jump].jump_done, round);
        assert_eq!(
            list.cues()[jump].jump_counter_label().unwrap(),
            format!("{round}/2")
        );
    }
    // Dritter Durchlauf: Zähler voll → kein Sprung, weiter mit 4.
    finish(&mut list, "1");
    list.go().unwrap();
    finish(&mut list, "2");
    assert_eq!(list.cues()[jump].status, CueStatus::Completed);
    assert_eq!(list.cues()[jump].jump_done, 2);
    assert_eq!(list.standby().map(|c| c.number.as_str()), Some("4"));
}

#[test]
fn endless_jump_keeps_counting() {
    let mut list = loop_list(None);
    list.go().unwrap();
    for round in 1..=7u32 {
        finish(&mut list, "1");
        list.go().unwrap();
        let cmds = finish(&mut list, "2");
        assert_eq!(started(&cmds, &list), vec!["1"]);
        assert_eq!(list.cues()[2].jump_done, round);
    }
    assert_eq!(list.cues()[2].jump_counter_label().unwrap(), "7/∞");
}

#[test]
fn jump_without_start_only_moves_playhead() {
    let mut list = loop_list(Some(1));
    list.cues_mut()[2].jump_start = false;
    list.go().unwrap();
    finish(&mut list, "1");
    list.go().unwrap();
    let cmds = finish(&mut list, "2");
    assert!(started(&cmds, &list).is_empty());
    assert_eq!(list.cursor(), 0, "Playhead steht auf dem Ziel");
    assert_eq!(list.cues()[0].status, CueStatus::Standby);
}

#[test]
fn counter_resets_by_cue_and_by_reset() {
    let mut list = loop_list(Some(1));
    list.add(
        Cue::new("5", "Reset Loop", CueType::Control)
            .with_control(ControlAction::ResetCounter)
            .with_control_target("3"),
    );
    list.go().unwrap();
    finish(&mut list, "1");
    list.go().unwrap();
    finish(&mut list, "2");
    assert_eq!(list.cues()[2].jump_done, 1);
    let reset = list.cues()[4].id;
    list.trigger_id(reset);
    assert_eq!(list.cues()[2].jump_done, 0, "Reset-Counter-Cue");
    list.cues_mut()[2].jump_done = 1;
    list.reset();
    assert_eq!(list.cues()[2].jump_done, 0, "Reset der Liste");
}

#[test]
fn control_cue_goto_with_unknown_target_errors() {
    let mut list = CueList::new();
    list.add(
        Cue::new("1", "Jump nowhere", CueType::Control)
            .with_control(ControlAction::GoTo)
            .with_control_target("99"),
    );
    let _ = list.go().unwrap();
    assert_eq!(list.cues()[0].status, CueStatus::Error);
}

#[test]
fn disarmed_cues_are_skipped_by_go() {
    let mut list = CueList::new();
    let mut disarmed = audio("1");
    disarmed.is_armed = false;
    list.add(disarmed);
    list.add(audio("2"));

    let outcome = list.go().expect("GO must skip disarmed cue");
    assert_eq!(outcome.index, 1);
    assert_eq!(list.cues()[0].status, CueStatus::Standby);
}

/// Play through + Repeat: läuft genau n Runden von selbst, das Kind
/// bleibt dabei in der Gruppe; nach Reset wieder volle n Runden.
#[test]
fn play_through_group_repeats_count_times_also_after_reset() {
    let mut list = CueList::new();
    let mut group = Cue::new_group("1", "Loop", GroupMode::Sequential, vec![audio("1.1")]);
    group.loop_mode = LoopMode::Count(3);
    list.add(group);
    list.add(audio("2"));

    for run in 0..2 {
        let _ = list.go().unwrap();
        let child = list.cues()[0].children[0].id;
        let mut starts = 1;
        for _ in 0..10 {
            let (_, commands) = list.set_status_with_follow(child, CueStatus::Completed);
            if commands.is_empty() {
                break;
            }
            starts += 1;
        }
        assert_eq!(starts, 3, "Lauf {run}: drei Runden");
        assert_eq!(list.cues()[0].status, CueStatus::Completed);
        assert_eq!(
            list.cues()[1].status,
            CueStatus::Standby,
            "Cue 2 bleibt stehen"
        );
        list.reset();
    }
}

/// Play through: Meldet die Engine bei einem Kind einen Fehler (z. B. Datei
/// fehlt), wird es gestoppt und übersprungen – die Gruppe läuft weiter statt
/// stehen zu bleiben (Live-Betrieb: nie „es passiert nichts").
#[test]
fn play_through_group_skips_child_on_error() {
    let mut list = CueList::new();
    let group = Cue::new_group(
        "1",
        "Pause",
        GroupMode::Sequential,
        vec![audio("1.1"), audio("1.2"), audio("1.3")],
    );
    list.add(group);
    let _ = list.go().unwrap();
    let kid = |list: &CueList, i: usize| list.cues()[0].children[i].id;

    let (_, commands) = list.set_status_with_follow(kid(&list, 0), CueStatus::Error);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, EngineCommand::Stop { cue_id } if *cue_id == kid(&list, 0))),
        "fehlerhaftes Kind wird gestoppt: {commands:?}"
    );
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, EngineCommand::Play { cue_id, .. } if *cue_id == kid(&list, 1))),
        "nächstes Kind startet: {commands:?}"
    );
    assert_eq!(list.cues()[0].children[1].status, CueStatus::Playing);

    let _ = list.set_status_with_follow(kid(&list, 1), CueStatus::Completed);
    let _ = list.set_status_with_follow(kid(&list, 2), CueStatus::Completed);
    assert_eq!(
        list.cues()[0].status,
        CueStatus::Completed,
        "Gruppe endet trotz Fehler"
    );
}

/// Endlos-Schleife mit einem kaputten Kind läuft weiter (Kind wird bei
/// jeder Runde erneut versucht); sind in einer Runde ALLE Kinder
/// fehlgeschlagen, endet die Gruppe statt endlos Fehler zu erzeugen.
#[test]
fn infinite_group_keeps_looping_past_errors_but_stops_if_all_fail() {
    let mut list = CueList::new();
    let mut group = Cue::new_group(
        "1",
        "Loop",
        GroupMode::Sequential,
        vec![audio("1.1"), audio("1.2")],
    );
    group.loop_mode = LoopMode::Infinite;
    list.add(group);
    let _ = list.go().unwrap();
    let kid = |list: &CueList, i: usize| list.cues()[0].children[i].id;

    for round in 0..3 {
        let _ = list.set_status_with_follow(kid(&list, 0), CueStatus::Error);
        let (_, commands) = list.set_status_with_follow(kid(&list, 1), CueStatus::Completed);
        assert!(
            commands.iter().any(
                |c| matches!(c, EngineCommand::Play { cue_id, .. } if *cue_id == kid(&list, 0))
            ),
            "Runde {round}: Schleife beginnt von vorn: {commands:?}"
        );
        assert_eq!(list.cues()[0].status, CueStatus::Playing);
    }

    let _ = list.set_status_with_follow(kid(&list, 0), CueStatus::Error);
    let (_, commands) = list.set_status_with_follow(kid(&list, 1), CueStatus::Error);
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, EngineCommand::Play { .. })),
        "alle Kinder kaputt: kein Neustart: {commands:?}"
    );
    assert_ne!(list.cues()[0].status, CueStatus::Playing, "Gruppe endet");
}

fn plays(commands: &[EngineCommand], id: Uuid) -> bool {
    commands
        .iter()
        .any(|c| matches!(c, EngineCommand::Play { cue_id, .. } if *cue_id == id))
}

/// Verschachtelte Gruppe: Sequential [A, G(Timeline)[B, C], D] – G startet
/// B und C gleichzeitig, D erst wenn B und C fertig sind.
#[test]
fn nested_timeline_group_runs_as_one_step_of_sequence() {
    let mut list = CueList::new();
    let inner = Cue::new_group(
        "2",
        "G",
        GroupMode::Timeline,
        vec![audio("2.1"), audio("2.2")],
    );
    list.add(Cue::new_group(
        "1",
        "Pause",
        GroupMode::Sequential,
        vec![audio("1.1"), inner, audio("1.3")],
    ));
    let go = list.go().unwrap();
    let top = |l: &CueList| l.cues()[0].clone();
    let (a, g, d) = {
        let t = top(&list);
        (t.children[0].id, t.children[1].id, t.children[2].id)
    };
    let (b, c) = {
        let t = top(&list);
        (t.children[1].children[0].id, t.children[1].children[1].id)
    };
    assert!(plays(&go.commands, a));

    let (_, cmds) = list.set_status_with_follow(a, CueStatus::Completed);
    assert!(
        plays(&cmds, b) && plays(&cmds, c),
        "B und C gleichzeitig: {cmds:?}"
    );
    assert!(!plays(&cmds, d));
    assert_eq!(list.find_cue(g).unwrap().status, CueStatus::Playing);

    let (_, cmds) = list.set_status_with_follow(b, CueStatus::Completed);
    assert!(!plays(&cmds, d), "C läuft noch");
    let (_, cmds) = list.set_status_with_follow(c, CueStatus::Completed);
    assert_eq!(list.find_cue(g).unwrap().status, CueStatus::Completed);
    assert!(plays(&cmds, d), "nach G folgt D: {cmds:?}");

    let _ = list.set_status_with_follow(d, CueStatus::Completed);
    assert_eq!(list.cues()[0].status, CueStatus::Completed);
}

/// Verschachtelte Sequential-Gruppe spielt ihre Kinder nacheinander.
#[test]
fn nested_sequential_group_plays_its_children_in_order() {
    let mut list = CueList::new();
    let inner = Cue::new_group(
        "2",
        "G",
        GroupMode::Sequential,
        vec![audio("2.1"), audio("2.2")],
    );
    list.add(Cue::new_group(
        "1",
        "Top",
        GroupMode::Sequential,
        vec![inner, audio("1.2")],
    ));
    let go = list.go().unwrap();
    let t = list.cues()[0].clone();
    let (x, y, last) = (
        t.children[0].children[0].id,
        t.children[0].children[1].id,
        t.children[1].id,
    );
    assert!(plays(&go.commands, x) && !plays(&go.commands, y));
    let (_, cmds) = list.set_status_with_follow(x, CueStatus::Completed);
    assert!(plays(&cmds, y) && !plays(&cmds, last));
    let (_, cmds) = list.set_status_with_follow(y, CueStatus::Completed);
    assert!(plays(&cmds, last), "{cmds:?}");
}

/// Stop der äußeren Gruppe stoppt auch die Enkel.
#[test]
fn stopping_outer_group_stops_nested_children() {
    let mut list = CueList::new();
    let inner = Cue::new_group(
        "2",
        "G",
        GroupMode::Timeline,
        vec![audio("2.1"), audio("2.2")],
    );
    list.add(Cue::new_group(
        "1",
        "Top",
        GroupMode::Sequential,
        vec![inner],
    ));
    let _ = list.go().unwrap();
    let t = list.cues()[0].clone();
    let (outer, b, c) = (
        t.id,
        t.children[0].children[0].id,
        t.children[0].children[1].id,
    );
    let cmds = list.stop_running(outer);
    for id in [b, c] {
        assert!(cmds
            .iter()
            .any(|x| matches!(x, EngineCommand::Stop { cue_id } if *cue_id == id)));
        assert_eq!(list.find_cue(id).unwrap().status, CueStatus::Stopped);
    }
}

/// Endlos-Schleife mit verschachtelter Gruppe: nach der Runde wird auch
/// die innere Gruppe neu gearmt und wieder gespielt.
#[test]
fn looping_outer_group_replays_nested_group() {
    let mut list = CueList::new();
    let inner = Cue::new_group(
        "2",
        "G",
        GroupMode::Timeline,
        vec![audio("2.1"), audio("2.2")],
    );
    let mut top = Cue::new_group(
        "1",
        "Loop",
        GroupMode::Sequential,
        vec![audio("1.1"), inner],
    );
    top.loop_mode = LoopMode::Infinite;
    list.add(top);
    let _ = list.go().unwrap();
    let t = list.cues()[0].clone();
    let (a, b, c) = (
        t.children[0].id,
        t.children[1].children[0].id,
        t.children[1].children[1].id,
    );
    for round in 0..3 {
        let _ = list.set_status_with_follow(a, CueStatus::Completed);
        let _ = list.set_status_with_follow(b, CueStatus::Completed);
        let (_, cmds) = list.set_status_with_follow(c, CueStatus::Completed);
        assert!(plays(&cmds, a), "Runde {round}: neu von vorn: {cmds:?}");
        assert_eq!(
            list.find_cue(b).unwrap().status,
            CueStatus::Standby,
            "Enkel neu gearmt"
        );
    }
}

/// Gruppe mit Fade-Out stoppen: Videos blenden aus, HTML-Cues bekommen ein
/// echtes Stop – damit ihre eigene Out-Animation (Trigger „out") sichtbar
/// ist statt mit dem Bild weggeblendet zu werden.
#[test]
fn group_fade_out_keeps_html_children_on_their_out_animation() {
    let mut list = CueList::new();
    let html = Cue::new("1.1", "Timetable", CueType::Html)
        .with_html_source(crate::core::HtmlSource::Inline("<p>x</p>".into()));
    let video = Cue::new("1.2", "Film", CueType::Video).with_target("/media/x.mp4");
    let mut group = Cue::new_group("1", "Pause", GroupMode::Timeline, vec![html, video]);
    group.group_fade_out = std::time::Duration::from_secs(2);
    list.add(group);
    let _ = list.go().unwrap();
    let t = list.cues()[0].clone();
    let (gid, hid, vid) = (t.id, t.children[0].id, t.children[1].id);
    let cmds = list.stop_running(gid);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, EngineCommand::Stop { cue_id } if *cue_id == hid)),
        "HTML: echtes Stop (Out-Animation): {cmds:?}"
    );
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, EngineCommand::Stop { cue_id } if *cue_id == vid)),
        "Video: blendet aus statt hartem Stop: {cmds:?}"
    );
}

/// Control-Cue „Stop" auf einen laufenden HTML-Cue schickt genau EIN Stop
/// – ein zweites bricht in der Engine die Out-Animation sofort ab.
#[test]
fn control_stop_sends_single_stop_for_running_html() {
    let mut list = CueList::new();
    list.add(
        Cue::new("1", "Titel", CueType::Html)
            .with_html_source(crate::core::HtmlSource::Inline("<p>x</p>".into())),
    );
    list.add(
        Cue::new("2", "Stop Titel", CueType::Control)
            .with_control(ControlAction::Stop)
            .with_control_target("1"),
    );
    let _ = list.go().unwrap();
    let html = list.cues()[0].id;
    let go = list.go().unwrap();
    let stops = go
        .commands
        .iter()
        .filter(|c| matches!(c, EngineCommand::Stop { cue_id } if *cue_id == html))
        .count();
    assert_eq!(stops, 1, "{:?}", go.commands);
}

fn html(number: &str, data: &str) -> Cue {
    Cue::new(number, number, CueType::Html)
        .with_html_source(crate::core::HtmlSource::Inline("<p>x</p>".into()))
        .with_data_json(data)
}

fn pushed(cmds: &[EngineCommand], id: Uuid) -> Option<serde_json::Value> {
    cmds.iter().find_map(|c| match c {
        EngineCommand::PushJson { target, payload } if *target == id => Some(payload.clone()),
        _ => None,
    })
}

/// Startdaten der Gruppe gehen an die HTML-Kinder, deren eigene Daten
/// ergänzen/überschreiben – auch über verschachtelte Gruppen hinweg.
#[test]
fn html_children_inherit_group_data() {
    let mut list = CueList::new();
    let inner = Cue::new_group(
        "1.2",
        "Split",
        GroupMode::Timeline,
        vec![html("1.2.1", r#"{"layout":"split"}"#)],
    );
    let mut group = Cue::new_group(
        "1",
        "Pause",
        GroupMode::Sequential,
        vec![html("1.1", r#"{"delay":1.6}"#), inner],
    );
    group.data_json_text = r#"{"section":"Pause","items":[1,2]}"#.into();
    list.add(group);
    let go = list.go().unwrap();
    let first = list.cues()[0].children[0].id;
    assert_eq!(
        pushed(&go.commands, first).unwrap(),
        serde_json::json!({"section":"Pause","items":[1,2],"delay":1.6})
    );
    let (_, cmds) = list.set_status_with_follow(first, CueStatus::Completed);
    let split = list.cues()[0].children[1].children[0].id;
    assert_eq!(
        pushed(&cmds, split).unwrap(),
        serde_json::json!({"section":"Pause","items":[1,2],"layout":"split"})
    );
}

/// Daten der Gruppe live ändern: Push an die laufenden HTML-Kinder (mit
/// ihren wirksamen Daten), nicht an wartende.
#[test]
fn live_data_pushes_reach_running_html_only() {
    let mut list = CueList::new();
    let mut group = Cue::new_group(
        "1",
        "Pause",
        GroupMode::Sequential,
        vec![html("1.1", r#"{"delay":1}"#), html("1.2", "")],
    );
    group.data_json_text = r#"{"t":"alt"}"#.into();
    list.add(group);
    let _ = list.go().unwrap();
    let (gid, a, b) = {
        let g = &list.cues()[0];
        (g.id, g.children[0].id, g.children[1].id)
    };
    list.find_cue_mut(gid).unwrap().data_json_text = r#"{"t":"neu"}"#.into();
    let cmds = list.live_data_pushes(gid);
    assert_eq!(
        pushed(&cmds, a).unwrap(),
        serde_json::json!({"t":"neu","delay":1})
    );
    assert!(pushed(&cmds, b).is_none(), "1.2 läuft noch nicht");
    assert_eq!(
        list.effective_data(b).unwrap(),
        serde_json::json!({"t":"neu"})
    );
}

/// Shuffle „new order each run" mischt nicht immer gleich, die
/// Standardeinstellung schon.
#[test]
fn shuffle_each_run_changes_order_default_keeps_it() {
    let order = |each_run: bool, group_id: Uuid| {
        let mut list = CueList::new();
        let kids = (1..=8).map(|i| audio(&format!("1.{i}"))).collect();
        let mut group = Cue::new_group("1", "Shuffle", GroupMode::Shuffle, kids);
        group.id = group_id;
        group.group_shuffle_each_run = each_run;
        list.add(group);
        let _ = list.go().unwrap();
        let group = &list.cues()[0];
        group
            .group_play_order
            .iter()
            .filter_map(|id| group.children.iter().find(|c| c.id == *id))
            .map(|c| c.number.clone())
            .collect::<Vec<_>>()
    };
    let id = Uuid::new_v4();
    assert_eq!(order(false, id), order(false, id), "reproduzierbar");
    let runs: std::collections::HashSet<_> = (0..6).map(|_| order(true, id)).collect();
    assert!(runs.len() > 1, "neu gemischt: {runs:?}");
}

#[test]
fn stop_all_running_marks_active_cues_stopped() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    let _ = list.go().unwrap();
    let _ = list.go().unwrap();
    list.stop_all_running();
    assert!(list.cues().iter().all(|c| c.status == CueStatus::Stopped));
    assert_eq!(list.running_count(), 0);
    // Reset erholt.
    list.reset();
    assert!(list.cues().iter().all(|c| c.status == CueStatus::Standby));
}

#[test]
fn set_status_rejects_invalid_transition() {
    let mut list = CueList::new();
    list.add(audio("1"));
    let id = list.cues()[0].id;
    let err = list.set_status(id, CueStatus::Paused).unwrap_err();
    assert!(matches!(err, ShowError::InvalidStateTransition { .. }));
    assert!(list.set_status(Uuid::new_v4(), CueStatus::Playing).is_err());
}

#[test]
fn cue_list_serde_roundtrip_with_name() {
    let mut list = CueList::with_name("Intro");
    list.add(audio("1").with_loop(LoopMode::Count(2)));
    let json = serde_json::to_string(&list).expect("serialize");
    let back: CueList = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back.name(), "Intro");
    assert_eq!(back.len(), 1);
    assert_eq!(back.cues()[0].loop_mode, LoopMode::Count(2));
}

#[test]
fn set_cursor_moves_playhead_and_clamps_to_end() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));

    list.set_cursor(1);
    assert_eq!(list.cursor(), 1);
    let outcome = list.go().unwrap();
    assert_eq!(outcome.index, 1, "GO triggert den Cue am Playhead");

    list.set_cursor(99);
    assert_eq!(list.cursor(), 2, "geklemmt auf len (hinter dem Ende)");
    assert!(list.go().is_none(), "Playhead am Ende → kein GO");

    list.set_cursor(0);
    assert_eq!(list.cursor(), 0);
}

#[test]
fn go_continues_in_order_after_playhead_was_set_back() {
    let mut list = CueList::new();
    for number in ["1", "2", "3", "4"] {
        list.add(audio(number));
    }
    list.go();
    list.go();
    list.go();
    for cue in &mut list.cues_mut()[..3] {
        cue.status = CueStatus::Completed;
    }

    list.set_cursor(0);
    let order: Vec<usize> = (0..4).filter_map(|_| list.go().map(|o| o.index)).collect();
    assert_eq!(order, [0, 1, 2, 3]);
}

#[test]
fn set_cursor_keeps_running_cues_and_cues_before_the_playhead() {
    let mut list = CueList::new();
    for number in ["1", "2", "3"] {
        list.add(audio(number));
    }
    list.cues_mut()[0].status = CueStatus::Completed;
    list.cues_mut()[2].status = CueStatus::Playing;

    list.set_cursor(1);
    assert_eq!(list.cues()[0].status, CueStatus::Completed);
    assert_eq!(list.cues()[2].status, CueStatus::Playing);
}

#[test]
fn go_starts_finished_cue_when_playhead_is_set_back_on_it() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    list.add(audio("3"));
    list.go();
    list.go();
    list.cues_mut()[0].status = CueStatus::Completed;
    list.cues_mut()[1].status = CueStatus::Stopped;

    list.set_cursor(0);
    assert_eq!(list.standby().map(|c| c.number.as_str()), Some("1"));
    assert_eq!(list.go().map(|o| o.index), Some(0));
}

#[test]
fn insert_shifts_playhead_and_selection_behind_insert_position() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    list.add(audio("3"));
    list.set_cursor(1);
    list.select(Some(1));

    // Einfügen an Position 2 (hinter Selektion/Playhead): nichts verschiebt sich.
    list.insert(2, audio("new"));
    assert_eq!(list.len(), 4);
    assert_eq!(list.cursor(), 1);
    assert_eq!(list.selected_index(), Some(1));

    // Einfügen an Position 1 (Playhead/Selektion zeigen darauf): beide rücken mit.
    list.insert(1, audio("new2"));
    assert_eq!(list.len(), 5);
    assert_eq!(list.cursor(), 2, "Playhead folgt dem verschobenen Cue");
    assert_eq!(list.selected_index(), Some(2));
    assert_eq!(list.cues()[1].number, "new2");

    // Einfügen ans Ende.
    list.insert(99, audio("tail"));
    assert_eq!(list.cues().last().unwrap().number, "tail");
}

#[test]
fn stop_running_stops_single_cue_and_returns_stop_command() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    let _ = list.go().unwrap();
    let _ = list.go().unwrap();
    assert_eq!(list.running_count(), 2);

    let id1 = list.cues()[0].id;
    let commands = list.stop_running(id1);
    assert_eq!(commands, vec![EngineCommand::Stop { cue_id: id1 }]);
    assert_eq!(list.cues()[0].status, CueStatus::Stopped);
    assert_eq!(
        list.cues()[1].status,
        CueStatus::Playing,
        "anderer Cue läuft weiter"
    );
    assert_eq!(list.running_count(), 1);

    // Engine-Feedback (Stopped-Event) ist idempotent – kein State-Fehler.
    list.set_status(id1, CueStatus::Stopped).unwrap();

    // Unbekannte ID → leere Commands, kein Panic.
    assert!(list.stop_running(Uuid::new_v4()).is_empty());
}

#[test]
fn stop_running_group_stops_children_recursively() {
    let mut list = CueList::new();
    let group = Cue::new_group(
        "1",
        "Scene",
        GroupMode::Timeline,
        vec![audio("1.1"), audio("1.2")],
    );
    let group_id = group.id;
    list.add(group);

    let _ = list.go().unwrap();
    assert_eq!(
        list.running_count(),
        1,
        "Gruppe zählt als ein laufender Cue"
    );

    let commands = list.stop_running(group_id);
    assert_eq!(commands.len(), 3, "Gruppe + 2 Kinder bekommen je ein Stop");
    assert!(commands.contains(&EngineCommand::Stop { cue_id: group_id }));
    let group = list.find_cue(group_id).unwrap();
    assert_eq!(group.status, CueStatus::Stopped);
    assert!(group
        .children
        .iter()
        .all(|c| c.status == CueStatus::Stopped));
    assert_eq!(list.running_count(), 0);
}

#[test]
fn pause_and_resume_running_roundtrip() {
    let mut list = CueList::new();
    list.add(audio("1"));
    let _ = list.go().unwrap();
    let id = list.cues()[0].id;

    let commands = list.pause_running(id);
    assert_eq!(commands, vec![EngineCommand::Pause { cue_id: id }]);
    assert_eq!(list.cues()[0].status, CueStatus::Paused);
    assert_eq!(
        list.running_count(),
        1,
        "pausiert zählt weiterhin als aktiv"
    );

    let commands = list.resume_running(id);
    assert_eq!(commands, vec![EngineCommand::Resume { cue_id: id }]);
    assert_eq!(list.cues()[0].status, CueStatus::Playing);

    // Pause im Standby → keine Commands, kein Zustandswechsel.
    let idle = audio("2");
    let idle_id = idle.id;
    list.add(idle);
    assert!(list.pause_running(idle_id).is_empty());
    assert!(list.resume_running(idle_id).is_empty());
    assert_eq!(list.cues()[1].status, CueStatus::Standby);
}

#[test]
fn go_dispatches_set_volume_when_cue_volume_differs_from_full() {
    let mut list = CueList::new();
    let mut quiet = audio("1");
    quiet.volume = 0.5;
    list.add(quiet);
    let id = list.cues()[0].id;

    let outcome = list.go().unwrap();
    assert_eq!(outcome.commands.len(), 2, "Play + SetVolume");
    assert!(matches!(outcome.commands[0], EngineCommand::Play { .. }));
    assert_eq!(
        outcome.commands[1],
        EngineCommand::SetVolume {
            cue_id: id,
            volume: 0.5
        }
    );

    // Volle Lautstärke → kein zusätzliches Command.
    let mut list = CueList::new();
    list.add(audio("1"));
    let outcome = list.go().unwrap();
    assert_eq!(outcome.commands.len(), 1);
}

#[test]
fn go_chained_follows_auto_continue_sequence() {
    // GO feuert nur den ersten Cue; Auto-Continue feuert
    // den Folge-Cue erst beim Abschluss (Completed) des laufenden Cues.
    let mut list = CueList::new();
    list.add(
        audio("1")
            .with_target("/media/a.wav")
            .with_continue_mode(ContinueMode::AutoContinue),
    );
    list.add(
        audio("2")
            .with_target("/media/b.wav")
            .with_continue_mode(ContinueMode::AutoContinue),
    );
    list.add(audio("3").with_target("/media/c.wav"));

    let outcome = list.go_chained().expect("GO triggert ersten Cue");
    assert_eq!(outcome.index, 0);
    assert_eq!(outcome.commands.len(), 1, "beim GO nur ein Cue");
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
    assert_eq!(list.cues()[1].status, CueStatus::Standby);

    // Cue 1 abgeschlossen → Auto-Continue feuert Cue 2.
    let id1 = list.cues()[0].id;
    let (result, commands) = list.set_status_with_follow(id1, CueStatus::Completed);
    result.unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(list.cues()[1].status, CueStatus::Playing);
    assert_eq!(list.cues()[2].status, CueStatus::Standby);

    // Cue 2 abgeschlossen → Auto-Continue feuert Cue 3.
    let id2 = list.cues()[1].id;
    let (_, commands) = list.set_status_with_follow(id2, CueStatus::Completed);
    assert_eq!(commands.len(), 1);
    assert_eq!(list.cues()[2].status, CueStatus::Playing);

    // Ohne Auto-Continue: nur der erste Cue, kein Weiterfeuern.
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    let outcome = list.go_chained().unwrap();
    assert_eq!(outcome.commands.len(), 1);
    let id1 = list.cues()[0].id;
    let (_, commands) = list.set_status_with_follow(id1, CueStatus::Completed);
    assert!(commands.is_empty());
    assert_eq!(list.cues()[1].status, CueStatus::Standby);
}

#[test]
fn auto_follow_fires_next_cue_when_cue_starts() {
    // Auto-Follow feuert den Folge-Cue, sobald der Cue STARTET.
    let mut list = CueList::new();
    list.add(audio("1").with_continue_mode(ContinueMode::AutoFollow));
    list.add(audio("2"));

    // Auto-Follow feuert synchron in go(), sobald der Cue Playing ist
    // (Review B6/B7: das spätere Engine-Started-Event ist keine Änderung mehr).
    let outcome = list.go().unwrap();
    let id1 = list.cues()[0].id;
    assert!(
        outcome
            .commands
            .iter()
            .any(|c| matches!(c, EngineCommand::Play { cue_id, .. } if *cue_id != id1)),
        "Auto-Follow triggert Cue 2 direkt in go()"
    );
    assert_eq!(list.cues()[1].status, CueStatus::Playing);
    assert_eq!(list.cursor(), 2);

    // Wiederholtes Playing (Engine-Started-Event) → kein Doppel-Feuern.
    let (result, commands) = list.set_status_with_follow(id1, CueStatus::Playing);
    result.unwrap();
    assert!(
        commands.is_empty(),
        "kein Doppel-Feuern beim wiederholten Start"
    );

    // Beim Abschluss (Completed) feuert Auto-Follow NICHT mehr.
    let (_, commands) = list.set_status_with_follow(id1, CueStatus::Completed);
    assert!(commands.is_empty(), "kein Doppel-Feuern beim Abschluss");

    // Cue ohne Auto-Follow → keine Commands beim Start.
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    let _ = list.go().unwrap();
    let id1 = list.cues()[0].id;
    let (_, commands) = list.set_status_with_follow(id1, CueStatus::Playing);
    assert!(commands.is_empty());
    assert_eq!(list.cues()[1].status, CueStatus::Standby);
}

#[test]
fn standby_mut_edits_notes_of_next_cue() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    list.set_cursor(1);
    let notes = &mut list.standby_mut().expect("Cue 2 steht bereit").notes;
    notes.push_str("Bitte Mikro checken");
    assert_eq!(list.cues()[1].notes, "Bitte Mikro checken");
}

#[test]
fn pause_all_and_resume_all_return_commands_for_every_running_cue() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    list.add(audio("3"));
    let _ = list.go().unwrap();
    let _ = list.go().unwrap();
    // Zwei laufen, einer steht bereit.
    let commands = list.pause_all_running();
    assert_eq!(commands.len(), 2);
    assert!(commands
        .iter()
        .all(|c| matches!(c, EngineCommand::Pause { .. })));
    assert_eq!(list.running_count(), 2, "pausiert zählt als aktiv");
    assert!(list
        .cues()
        .iter()
        .take(2)
        .all(|c| c.status == CueStatus::Paused));

    let commands = list.resume_all_running();
    assert_eq!(commands.len(), 2);
    assert!(commands
        .iter()
        .all(|c| matches!(c, EngineCommand::Resume { .. })));
    assert!(list
        .cues()
        .iter()
        .take(2)
        .all(|c| c.status == CueStatus::Playing));
}

// ------------------------------------------------------------------
// Phase 3 (docs/TODO-offen.md): UUID-Selektion, Duplicate, Group, Move, Collapse
// ------------------------------------------------------------------

#[test]
fn selection_is_uuid_based_and_supports_children() {
    let mut list = CueList::new();
    list.add(audio("1"));
    let group = Cue::new_group("2", "g", GroupMode::Timeline, vec![audio("2.1")]);
    let child_id = group.children[0].id;
    list.add(group);
    list.add(audio("3"));

    // Einfachauswahl per Index (Top-Level).
    list.select(Some(2));
    assert_eq!(list.selected_index(), Some(2));
    assert_eq!(list.selection_len(), 1);

    // Group-Kind selektierbar (docs/TODO-offen.md Item 7, UUID-Selektion).
    list.select_id(Some(child_id));
    assert!(list.is_selected(child_id));
    assert_eq!(list.selected().unwrap().number, "2.1");
    // selected_index zeigt auf die Eltern-Gruppe.
    assert_eq!(list.selected_index(), Some(1));
    // selected_mut editiert das Kind.
    list.selected_mut().unwrap().name = "renamed".to_string();
    assert_eq!(list.cues()[1].children[0].name, "renamed");

    // Selektion überlebt Verschieben (UUID, kein Index-Fixup nötig).
    list.move_up(2); // „3" und Gruppe tauschen → Gruppe jetzt Index 2
    assert!(list.is_selected(child_id));
    assert_eq!(list.selected_index(), Some(2), "Eltern-Gruppe mitgewandert");
}

#[test]
fn cmd_and_shift_click_build_multi_selection() {
    let mut list = CueList::new();
    for i in 1..=5 {
        list.add(audio(&i.to_string()));
    }
    let id = |list: &CueList, i: usize| list.cues()[i].id;

    list.select_id(Some(id(&list, 1)));
    list.toggle_select_id(id(&list, 3));
    assert_eq!(list.selection_len(), 2);
    assert!(list.is_selected(id(&list, 1)));
    assert!(list.is_selected(id(&list, 3)));
    assert_eq!(list.primary_selection(), Some(id(&list, 3)));

    // ⌘-Klick auf bereits selektierten Cue entfernt ihn wieder.
    list.toggle_select_id(id(&list, 1));
    assert_eq!(list.selection_len(), 1);

    // ⇧-Klick: Bereich Anker (3) bis 4 → 3 und 4 selektiert.
    list.select_id(Some(id(&list, 3)));
    list.select_range_to(id(&list, 4));
    assert_eq!(list.selection_len(), 2);
    assert!(list.is_selected(id(&list, 3)) && list.is_selected(id(&list, 4)));

    // ⇧-Klick rückwärts (Anker 4, Ziel 1) selektiert 1..=4.
    list.select_id(Some(id(&list, 4)));
    list.select_range_to(id(&list, 1));
    assert_eq!(list.selection_len(), 4);

    // Unbekannte ID wird nicht selektiert.
    list.toggle_select_id(Uuid::new_v4());
    assert_eq!(list.selection_len(), 4);
}

#[test]
fn remove_by_id_removes_toplevel_and_child() {
    let mut list = CueList::new();
    list.add(audio("1"));
    let group = Cue::new_group("2", "g", GroupMode::Timeline, vec![audio("2.1")]);
    let child_id = group.children[0].id;
    list.add(group);

    // Kind entfernen.
    assert!(list.remove_by_id(child_id));
    assert_eq!(list.cues()[1].children.len(), 0);
    assert!(!list.remove_by_id(child_id), "zweites Mal: nicht gefunden");

    // Top-Level entfernen; Selektion verliert die ID.
    let id1 = list.cues()[0].id;
    list.select_id(Some(id1));
    assert!(list.remove_by_id(id1));
    assert_eq!(list.len(), 1);
    assert_eq!(list.selection_len(), 0);
    assert!(!list.remove_by_id(Uuid::new_v4()));
}

#[test]
fn duplicate_creates_deep_copy_with_fresh_ids_and_unique_number() {
    let mut list = CueList::new();
    list.add(audio("1"));
    let group = Cue::new_group(
        "2",
        "g",
        GroupMode::Timeline,
        vec![audio("2.1").with_target("/media/a.wav")],
    );
    list.add(group);

    let new_index = list.duplicate(1).expect("Gruppe duplizierbar");
    assert_eq!(new_index, 2);
    assert_eq!(list.len(), 3);

    let orig = &list.cues()[1];
    let copy = &list.cues()[2];
    assert_ne!(orig.id, copy.id, "frische ID");
    assert_ne!(
        orig.children[0].id, copy.children[0].id,
        "Kinder bekommen ebenfalls frische IDs"
    );
    assert_eq!(copy.number, "3", "nächste freie Nummer");
    assert_eq!(copy.name, orig.name);
    assert_eq!(
        copy.children[0].target_path,
        Some("/media/a.wav".to_string())
    );
    assert_eq!(copy.status, CueStatus::Standby);
    // Kopie ist selektiert.
    assert_eq!(list.primary_selection(), Some(copy.id));
}

#[test]
fn duplicate_ids_duplicates_whole_selection_in_order() {
    let mut list = CueList::new();
    for i in 1..=4 {
        list.add(audio(&i.to_string()));
    }
    let ids = vec![list.cues()[0].id, list.cues()[2].id];
    let copies = list.duplicate_ids(&ids);
    assert_eq!(list.len(), 6);
    assert_eq!(copies.len(), 2);
    // Kopien landen jeweils rechts neben dem Original (absteigend
    // dupliziert → „1"-Kopie bekommt die höhere Nummer).
    assert_eq!(list.cues()[1].number, "6");
    assert_eq!(list.cues()[4].number, "5");
    // Selektion = die Kopien (in List-Reihenfolge).
    assert_eq!(list.selection(), copies.as_slice());
}

#[test]
fn group_ids_wraps_selection_into_a_new_group() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(audio("2"));
    list.add(audio("3"));
    list.add(audio("4"));

    let group_id = list
        .group_ids(&[list.cues()[1].id, list.cues()[2].id])
        .expect("Gruppierung möglich");
    assert_eq!(list.len(), 3, "2 Cues in die Gruppe gewandert");
    let group = &list.cues()[1];
    assert_eq!(group.id, group_id);
    assert_eq!(group.cue_type, CueType::Group);
    assert_eq!(group.children.len(), 2);
    assert_eq!(group.children[0].number, "2");
    assert_eq!(group.children[1].number, "3");
    assert_eq!(group.number, "5", "Gruppe bekommt nächste freie Nummer");
    // Reihenfolge: 1, Gruppe, 4.
    assert_eq!(list.cues()[0].number, "1");
    assert_eq!(list.cues()[2].number, "4");
    // Gruppe ist selektiert.
    assert_eq!(list.primary_selection(), Some(group_id));
    // GO triggert die Gruppe.
    let _ = list.go().unwrap();
    let _ = list.go().unwrap();
    assert_eq!(list.cues()[1].status, CueStatus::Playing);
}

#[test]
fn move_to_reorders_and_playhead_follows() {
    let mut list = CueList::new();
    for i in 1..=4 {
        list.add(audio(&i.to_string()));
    }
    list.set_cursor(3);

    // „1" (Index 0) auf Index 2 verschieben → [2, 3, 1, 4].
    list.move_to(0, 2);
    let numbers: Vec<&str> = list.cues().iter().map(|c| c.number.as_str()).collect();
    assert_eq!(numbers, vec!["2", "3", "1", "4"]);
    assert_eq!(list.cursor(), 3, "Playhead folgt ‚4‘ (bleibt derselbe Cue)");

    // Playhead auf den verschobenen Cue: folgt mit.
    list.set_cursor(2); // „1"
    list.move_to(2, 0);
    let numbers: Vec<&str> = list.cues().iter().map(|c| c.number.as_str()).collect();
    assert_eq!(numbers, vec!["1", "2", "3", "4"]);
    assert_eq!(list.cursor(), 0, "Playhead folgt dem verschobenen Cue");
}

#[test]
fn move_into_group_appends_cue_as_last_child() {
    let mut list = CueList::new();
    list.add(audio("1"));
    list.add(Cue::new_group(
        "2",
        "g",
        GroupMode::Timeline,
        vec![audio("2.1")],
    ));
    list.add(audio("3"));

    assert!(list.move_into_group(2, 1), "‚3‘ in Gruppe ‚2‘ legen");
    assert_eq!(list.len(), 2, "Top-Level geschrumpft");
    let group = &list.cues()[1];
    assert_eq!(group.children.len(), 2);
    assert_eq!(group.children[1].number, "3", "als letztes Kind angehängt");
    // Selektion = verschobenes Kind.
    assert_eq!(list.selected().unwrap().number, "3");

    // Nicht-Gruppe als Ziel → abgelehnt.
    assert!(!list.move_into_group(0, 0));
    // Selbst hineinlegen → abgelehnt.
    assert!(!list.move_into_group(1, 1));
}

#[test]
fn group_collapse_is_stored_on_the_group_cue() {
    let mut list = CueList::new();
    list.add(Cue::new_group(
        "1",
        "g",
        GroupMode::Timeline,
        vec![audio("1.1")],
    ));
    assert!(!list.is_collapsed(0));
    list.set_collapsed(0, true);
    assert!(list.is_collapsed(0));
    // Nur Gruppen kollabierbar.
    list.add(audio("2"));
    list.set_collapsed(1, true);
    assert!(!list.is_collapsed(1));
    // Serde: collapsed ist abwärtskompatibel (Default false).
    let json = serde_json::to_string(&list).unwrap();
    let back: CueList = serde_json::from_str(&json).unwrap();
    assert!(back.is_collapsed(0));
    let old_json = json.replace(",\"collapsed\":true", "");
    let back_old: CueList = serde_json::from_str(&old_json).unwrap();
    assert!(!back_old.is_collapsed(0), "fehlendes Feld → Default");
}

#[test]
fn wait_cue_triggers_engine_wait_command() {
    let mut list = CueList::new();
    let mut wait = Cue::new("1", "Pause", CueType::Wait);
    wait.duration = Duration::from_millis(1500);
    wait.pre_wait = Duration::from_millis(200);
    list.add(wait);

    let outcome = list.go().expect("GO must trigger the wait cue");
    assert_eq!(outcome.commands.len(), 1);
    assert!(
        matches!(&outcome.commands[0], EngineCommand::Wait { duration, pre_wait, .. }
            if *duration == Duration::from_millis(1500) && *pre_wait == Duration::from_millis(200)),
        "wait cue must produce EngineCommand::Wait with its durations"
    );
    // Pre-Wait > 0 → Status PreWait (wie normale Playbacks).
    assert_eq!(list.cues()[0].status, CueStatus::PreWait);
}

#[test]
fn memo_cue_completes_instantly_without_command() {
    let mut list = CueList::new();
    list.add(Cue::new("1", "Memo", CueType::Memo));

    let outcome = list.go().expect("GO must trigger the memo cue");
    assert!(
        outcome.commands.is_empty(),
        "memo cue produces no engine command"
    );
    assert_eq!(
        list.cues()[0].status,
        CueStatus::Completed,
        "memo cue is completed immediately"
    );
}

#[test]
fn text_cue_triggers_play_html_with_generated_inline_html() {
    let mut list = CueList::new();
    let mut cue = Cue::new("1", "Titel", CueType::Text);
    cue.stage = Some("Stage 1".to_string());
    cue.layer = 3;
    cue.text_content = Some(crate::core::TextContent {
        text: "Hallo <Welt>".to_string(),
        ..Default::default()
    });
    list.add(cue);

    let outcome = list.go().expect("GO must trigger the text cue");
    assert_eq!(outcome.commands.len(), 1);
    match &outcome.commands[0] {
        EngineCommand::PlayHtml {
            source,
            stage,
            layer,
            ..
        } => {
            assert_eq!(stage.as_deref(), Some("Stage 1"));
            assert_eq!(*layer, 3);
            match source {
                crate::core::HtmlSource::Inline(html) => {
                    assert!(html.contains("Hallo &lt;Welt&gt;"));
                }
                other => panic!("expected inline html, got {other:?}"),
            }
        }
        other => panic!("expected PlayHtml, got {other:?}"),
    }
    assert_eq!(list.cues()[0].status, CueStatus::Playing);
}

#[test]
fn text_cue_without_content_goes_to_error_not_panic() {
    let mut list = CueList::new();
    list.add(Cue::new("1", "leer", CueType::Text));
    let outcome = list.go().expect("GO must trigger");
    assert!(outcome.commands.is_empty());
    assert_eq!(list.cues()[0].status, CueStatus::Error);
}

#[test]
fn wait_and_memo_serde_roundtrip_and_legacy() {
    // Alte Shows kennen Wait/Memo nicht – Serde muss abwärtskompatibel sein.
    let mut wait = Cue::new("1", "w", CueType::Wait);
    wait.duration = Duration::from_secs(2);
    let json = serde_json::to_string(&wait).unwrap();
    assert!(json.contains("\"Wait\""));
    let back: Cue = serde_json::from_str(&json).unwrap();
    assert_eq!(back.cue_type, CueType::Wait);
    assert_eq!(back.duration, Duration::from_secs(2));

    assert_eq!(CueType::Wait.label(), "Wait");
    assert_eq!(CueType::Memo.label(), "Memo");
    assert_eq!(CueType::Text.label(), "Text");
    assert!(CueType::ALL.contains(&CueType::Wait));
    assert!(CueType::ALL.contains(&CueType::Memo));
    assert!(CueType::ALL.contains(&CueType::Text));

    // Text-Cue: text_content ist abwärtskompatibel (fehlt in alten Shows).
    let mut text = Cue::new("2", "t", CueType::Text);
    text.text_content = Some(crate::core::TextContent::default());
    let json = serde_json::to_string(&text).unwrap();
    let back: Cue = serde_json::from_str(&json).unwrap();
    assert!(back.text_content.is_some());
    let old_json = json.replace(",\"text_content\":{\"text\":\"\",\"font_size\":64.0,\"color\":[255,255,255],\"bg_color\":null,\"align\":\"Left\",\"valign\":\"Top\"}", "");
    let back_old: Cue = serde_json::from_str(&old_json).unwrap();
    assert!(back_old.text_content.is_none(), "fehlendes Feld → None");
}
