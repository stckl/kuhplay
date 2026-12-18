//! Tastatur wie QLab 5: Auswahl-Aktionen (S/P/L/V), Audition, Modi,
//! Felder bearbeiten, Sequenzen, Gruppen, Umnummerieren, Dialoge, Load to
//! Time – und Vorrang der Cue-Hotkeys.

use std::time::Duration;

use kuhplay::core::{CartManager, ContinueMode, Cue, CueList, CueStatus, CueTrigger, CueType};
use kuhplay::engine::spawn_mock_engine;
use kuhplay::gui::app::QuickDialogKind;
use kuhplay::gui::cue_table::{self, EditField};
use kuhplay::gui::state::{CueColumnLayout, FindState};
use kuhplay::gui::ShowApp;
use uuid::Uuid;

fn audio(number: &str) -> Cue {
    let mut cue = Cue::new(number, format!("Cue {number}"), CueType::Audio);
    cue.target_path = Some(format!("/test/{number}.wav"));
    cue.duration = Duration::from_secs(60);
    cue
}

fn app_with(cues: Vec<Cue>) -> ShowApp {
    let mut app = ShowApp::new(spawn_mock_engine());
    let mut list = CueList::new();
    for cue in cues {
        list.add(cue);
    }
    *app.carts.active_mut() = list;
    app
}

fn id(app: &ShowApp, number: &str) -> Uuid {
    let mut stack: Vec<&Cue> = app.carts.active().cues().iter().collect();
    while let Some(c) = stack.pop() {
        if c.number == number {
            return c.id;
        }
        stack.extend(c.children.iter());
    }
    panic!("no cue {number}")
}

fn status(app: &ShowApp, number: &str) -> CueStatus {
    app.carts.find_cue_any(id(app, number)).unwrap().status
}

fn raw(events: Vec<egui::Event>, time: f64, modifiers: egui::Modifiers) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        time: Some(time),
        events,
        modifiers,
        ..Default::default()
    }
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn release(k: egui::Key) -> egui::Event {
    egui::Event::Key {
        key: k,
        physical_key: Some(k),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Eine Taste (mit Modifiern) durch `handle_hotkeys` schicken.
fn press(app: &mut ShowApp, ctx: &egui::Context, k: egui::Key, m: egui::Modifiers, t: f64) {
    let _ = ctx.run(raw(vec![key(k, m)], t, m), |ctx| app.handle_hotkeys(ctx));
    let _ = ctx.run(
        raw(vec![release(k)], t + 0.01, egui::Modifiers::NONE),
        |ctx| app.handle_hotkeys(ctx),
    );
}

/// Ein getipptes Zeichen (`=`, `-`, `>`, `<`) durch `handle_hotkeys`.
fn typed(app: &mut ShowApp, ctx: &egui::Context, text: &str, t: f64) {
    let events = vec![egui::Event::Text(text.to_string())];
    let _ = ctx.run(raw(events, t, egui::Modifiers::NONE), |ctx| {
        app.handle_hotkeys(ctx)
    });
}

const NONE: egui::Modifiers = egui::Modifiers::NONE;
const CMD: egui::Modifiers = egui::Modifiers::COMMAND;
fn shift_cmd() -> egui::Modifiers {
    egui::Modifiers {
        command: true,
        shift: true,
        ..Default::default()
    }
}
fn alt() -> egui::Modifiers {
    egui::Modifiers {
        alt: true,
        ..Default::default()
    }
}

fn settle(app: &mut ShowApp) {
    for _ in 0..20 {
        app.poll_engine_events();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Zwei laufende Audio-Cues (1 und 2), Cue 3 wartet.
fn two_running() -> ShowApp {
    let mut app = app_with(vec![audio("1"), audio("2"), audio("3")]);
    app.go_now();
    app.go_now();
    settle(&mut app);
    assert_eq!(app.carts.running_count(), 2);
    app
}

#[test]
fn s_panics_only_the_selection_and_twice_hard_stops() {
    let ctx = egui::Context::default();
    let mut app = two_running();
    app.panic_duration = Duration::from_secs(30);
    app.carts.select_id(Some(id(&app, "1")));
    press(&mut app, &ctx, egui::Key::S, NONE, 1.0);
    settle(&mut app);
    assert!(status(&app, "1").is_active(), "blendet erst aus");
    press(&mut app, &ctx, egui::Key::S, NONE, 1.2);
    settle(&mut app);
    assert!(!status(&app, "1").is_active(), "zweites S = harter Stopp");
    assert!(
        status(&app, "2").is_active(),
        "nicht ausgewählt: läuft weiter"
    );
}

#[test]
fn s_without_panic_time_stops_at_once() {
    let ctx = egui::Context::default();
    let mut app = two_running();
    app.panic_duration = Duration::ZERO;
    app.carts.select_id(Some(id(&app, "2")));
    press(&mut app, &ctx, egui::Key::S, NONE, 1.0);
    settle(&mut app);
    assert!(!status(&app, "2").is_active());
    assert!(status(&app, "1").is_active());
}

#[test]
fn p_pauses_and_resumes_the_selection() {
    let ctx = egui::Context::default();
    let mut app = two_running();
    app.carts.select_id(Some(id(&app, "1")));
    press(&mut app, &ctx, egui::Key::P, NONE, 1.0);
    settle(&mut app);
    assert_eq!(status(&app, "1"), CueStatus::Paused);
    assert_eq!(status(&app, "2"), CueStatus::Playing);
    press(&mut app, &ctx, egui::Key::P, NONE, 1.2);
    settle(&mut app);
    assert_eq!(status(&app, "1"), CueStatus::Playing);
}

#[test]
fn l_loads_the_selection_and_moves_the_playhead() {
    let ctx = egui::Context::default();
    let cues: Vec<Cue> = (1..=8).map(|n| audio(&n.to_string())).collect();
    let mut app = app_with(cues);
    let target = id(&app, "7");
    app.carts.select_id(Some(target));
    press(&mut app, &ctx, egui::Key::L, NONE, 1.0);
    assert_eq!(app.carts.cursor(), 6, "Playhead auf dem geladenen Cue");
    app.carts.set_cursor(0);
    assert!(
        app.wanted_preloads().iter().any(|i| i.cue_id == target),
        "bleibt geladen, auch wenn der Playhead weiterzieht"
    );
}

#[test]
fn v_previews_without_playhead_or_chain() {
    let ctx = egui::Context::default();
    let mut first = audio("1");
    first.continue_mode = ContinueMode::AutoContinue;
    let mut app = app_with(vec![audio("0"), first, audio("2")]);
    app.carts.select_id(Some(id(&app, "1")));
    press(&mut app, &ctx, egui::Key::V, NONE, 1.0);
    settle(&mut app);
    assert!(status(&app, "1").is_active(), "Vorschau läuft");
    assert!(
        !status(&app, "2").is_active(),
        "Auto-Continue löst nicht aus"
    );
    assert_eq!(app.carts.cursor(), 0, "Playhead bleibt");
}

#[test]
fn audition_keys_and_modes() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1"), audio("2")]);
    press(&mut app, &ctx, egui::Key::Space, alt(), 1.0);
    settle(&mut app);
    assert!(status(&app, "1").is_active(), "⌥Space = Audition GO");
    assert!(!app.audition_mode, "nur für dieses GO");

    press(&mut app, &ctx, egui::Key::A, shift_cmd(), 1.2);
    assert!(app.audition_mode, "⇧⌘A = Always Audition an");
    press(&mut app, &ctx, egui::Key::A, shift_cmd(), 1.4);
    assert!(!app.audition_mode);

    press(&mut app, &ctx, egui::Key::CloseBracket, shift_cmd(), 1.6);
    assert!(app.show_mode, "⇧⌘] = Show-Modus");
    press(&mut app, &ctx, egui::Key::OpenBracket, shift_cmd(), 1.8);
    assert!(!app.show_mode, "⇧⌘[ = Edit-Modus");
}

#[test]
fn delete_needs_command_like_qlab() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1"), audio("2")]);
    app.carts.select_id(Some(id(&app, "1")));
    press(&mut app, &ctx, egui::Key::Backspace, NONE, 1.0);
    assert_eq!(app.carts.active().len(), 2);
    press(&mut app, &ctx, egui::Key::Backspace, CMD, 1.2);
    assert_eq!(app.carts.active().len(), 1);
}

#[test]
fn c_cycles_continue_mode_of_the_selection() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1"), audio("2")]);
    app.carts.select_id(Some(id(&app, "1")));
    let mode = |app: &ShowApp| app.carts.find_cue_any(id(app, "1")).unwrap().continue_mode;
    press(&mut app, &ctx, egui::Key::C, NONE, 1.0);
    assert_eq!(mode(&app), ContinueMode::AutoContinue);
    press(&mut app, &ctx, egui::Key::C, NONE, 1.2);
    assert_eq!(mode(&app), ContinueMode::AutoFollow);
    press(&mut app, &ctx, egui::Key::C, NONE, 1.4);
    assert_eq!(mode(&app), ContinueMode::Off);
    app.set_show_mode(true);
    press(&mut app, &ctx, egui::Key::C, NONE, 1.6);
    assert_eq!(
        mode(&app),
        ContinueMode::Off,
        "Show-Modus: nicht bearbeiten"
    );
}

#[test]
fn cue_hotkey_wins_over_single_letter_shortcut() {
    let ctx = egui::Context::default();
    let mut hot = audio("2");
    hot.triggers.push(CueTrigger::Hotkey("C".to_string()));
    let mut app = app_with(vec![audio("1"), hot]);
    app.carts.select_id(Some(id(&app, "1")));
    press(&mut app, &ctx, egui::Key::C, NONE, 1.0);
    settle(&mut app);
    assert!(status(&app, "2").is_active(), "Cue-Hotkey feuert");
    let mode = app.carts.find_cue_any(id(&app, "1")).unwrap().continue_mode;
    assert_eq!(mode, ContinueMode::Off, "C schaltet nicht zusätzlich um");
}

#[test]
fn sequences_and_groups_by_typed_characters() {
    let ctx = egui::Context::default();
    let mut a = audio("1");
    a.continue_mode = ContinueMode::AutoContinue;
    let mut b = audio("2");
    b.continue_mode = ContinueMode::AutoFollow;
    let mut group = Cue::new("5", "Group", CueType::Group);
    group.children.push(audio("5.1"));
    let mut app = app_with(vec![a, b, audio("3"), audio("4"), group]);
    typed(&mut app, &ctx, "=", 1.0);
    assert_eq!(
        app.carts.cursor(),
        3,
        "1→2→3 ist eine Sequenz, nächste ist 4"
    );
    typed(&mut app, &ctx, "-", 1.1);
    assert_eq!(app.carts.cursor(), 0, "zurück zum Anfang der Sequenz davor");

    typed(&mut app, &ctx, "<", 1.2);
    assert!(app.carts.active().is_collapsed(4), "< klappt zu");
    typed(&mut app, &ctx, ">", 1.3);
    assert!(!app.carts.active().is_collapsed(4), "> klappt auf");
}

#[test]
fn select_all_and_renumber() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1"), audio("2"), audio("3"), audio("10")]);
    press(&mut app, &ctx, egui::Key::A, CMD, 1.0);
    assert_eq!(app.carts.active().selection().len(), 4);

    // Nur 1–3 umnummerieren: ab 9 in 1er-Schritten, 10 ist belegt.
    app.carts.select_id(Some(id(&app, "1")));
    let (two, three) = (id(&app, "2"), id(&app, "3"));
    app.carts.active_mut().toggle_select_id(two);
    app.carts.active_mut().toggle_select_id(three);
    press(&mut app, &ctx, egui::Key::R, CMD, 1.2);
    let dialog = app.quick_dialog.as_mut().expect("⌘R öffnet den Dialog");
    assert_eq!(dialog.kind, QuickDialogKind::Renumber);
    dialog.text = "9".to_string();
    dialog.step = "1".to_string();
    app.apply_quick_dialog().unwrap();
    let numbers: Vec<String> = app
        .carts
        .active()
        .cues()
        .iter()
        .map(|c| c.number.clone())
        .collect();
    assert_eq!(numbers, vec!["9", "11", "12", "10"]);
}

#[test]
fn select_cue_and_playhead_to_cue_dialogs() {
    let ctx = egui::Context::default();
    let mut group = Cue::new("3", "Group", CueType::Group);
    group.children.push(audio("3.5"));
    let mut app = app_with(vec![audio("1"), audio("2"), group]);
    press(&mut app, &ctx, egui::Key::J, CMD, 1.0);
    app.quick_dialog.as_mut().unwrap().text = "3.5".to_string();
    app.apply_quick_dialog().unwrap();
    assert_eq!(
        app.carts.active().primary_selection(),
        Some(id(&app, "3.5"))
    );

    press(&mut app, &ctx, egui::Key::J, shift_cmd(), 1.2);
    let dialog = app.quick_dialog.as_mut().unwrap();
    assert_eq!(dialog.kind, QuickDialogKind::PlayheadToCue);
    dialog.text = "nope".to_string();
    assert!(app.apply_quick_dialog().is_err(), "unbekannte Nummer");
    app.quick_dialog.as_mut().unwrap().text = "2".to_string();
    app.apply_quick_dialog().unwrap();
    assert_eq!(app.carts.cursor(), 1);
    assert!(app.quick_dialog.is_none());
}

#[test]
fn load_to_time_starts_the_cue_there() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1"), audio("2")]);
    let cue = id(&app, "2");
    app.carts.select_id(Some(cue));
    press(&mut app, &ctx, egui::Key::T, CMD, 1.0);
    app.quick_dialog.as_mut().unwrap().text = "0:30".to_string();
    app.apply_quick_dialog().unwrap();
    assert_eq!(app.carts.cursor(), 1);
    assert_eq!(app.loaded_to_time(cue), Some(Duration::from_secs(30)));
    let item = app
        .wanted_preloads()
        .into_iter()
        .find(|i| i.cue_id == cue)
        .unwrap();
    assert_eq!(item.seek, Duration::from_secs(30), "ab dort vorgeladen");
    app.go_now();
    assert_eq!(app.loaded_to_time(cue), None, "einmalig beim Start");
    settle(&mut app);
    assert!(status(&app, "2").is_active());
}

#[test]
fn find_previous_walks_back() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1"), audio("2"), audio("3")]);
    app.ui.find.query = "Cue".to_string();
    app.find_next();
    app.find_next();
    app.find_next();
    assert_eq!(app.carts.active().primary_selection(), Some(id(&app, "3")));
    press(&mut app, &ctx, egui::Key::G, shift_cmd(), 1.0);
    assert_eq!(app.carts.active().primary_selection(), Some(id(&app, "2")));
    press(&mut app, &ctx, egui::Key::G, shift_cmd(), 1.2);
    assert_eq!(app.carts.active().primary_selection(), Some(id(&app, "1")));
}

#[test]
fn warnings_opens_workspace_status() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1")]);
    press(&mut app, &ctx, egui::Key::B, CMD, 1.0);
    assert!(app.ui.status_window_open);
}

/// Zeichnet die Cue-Tabelle der App (wie in `ShowApp::update`).
fn render(ctx: &egui::Context, carts: &mut CartManager, events: Vec<egui::Event>, t: f64) {
    kuhplay::gui::icons::install(ctx);
    let _ = ctx.run(raw(events, t, egui::Modifiers::NONE), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut columns = CueColumnLayout::default();
            let _ = cue_table::draw(
                ui,
                carts.active_mut(),
                true,
                &std::collections::HashMap::new(),
                &mut columns,
                &FindState::default(),
            );
        });
    });
}

#[test]
fn q_opens_the_name_editor_like_a_double_click() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1"), audio("2")]);
    app.carts.select_id(Some(id(&app, "2")));
    render(&ctx, &mut app.carts, vec![], 1.0);
    press(&mut app, &ctx, egui::Key::Q, NONE, 1.1);
    render(&ctx, &mut app.carts, vec![], 1.2);
    render(&ctx, &mut app.carts, vec![], 1.3);
    render(
        &ctx,
        &mut app.carts,
        vec![egui::Event::Text("X".to_string())],
        1.4,
    );
    render(&ctx, &mut app.carts, vec![key(egui::Key::Enter, NONE)], 1.5);
    assert_eq!(
        app.carts.find_cue_any(id(&app, "2")).unwrap().name,
        "Cue 2X"
    );
}

#[test]
fn direct_cell_edit_request_works_for_every_field() {
    let ctx = egui::Context::default();
    let mut app = app_with(vec![audio("1")]);
    let cue = id(&app, "1");
    render(&ctx, &mut app.carts, vec![], 1.0);
    cue_table::request_cell_edit(&ctx, cue, EditField::PreWait);
    render(&ctx, &mut app.carts, vec![], 1.1);
    render(&ctx, &mut app.carts, vec![], 1.2);
    // Feld enthält „00:00.000“: löschen, dann neuen Wert tippen.
    for _ in 0..12 {
        render(
            &ctx,
            &mut app.carts,
            vec![key(egui::Key::Backspace, NONE)],
            1.3,
        );
    }
    render(
        &ctx,
        &mut app.carts,
        vec![egui::Event::Text("2.5".to_string())],
        1.4,
    );
    render(&ctx, &mut app.carts, vec![key(egui::Key::Enter, NONE)], 1.5);
    assert_eq!(
        app.carts.find_cue_any(cue).unwrap().pre_wait,
        Duration::from_millis(2500)
    );
}
