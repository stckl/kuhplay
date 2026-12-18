//! Vorladen: die nächsten GOs ab dem Playhead (mit Gruppen-Kindern und
//! Auto-Continue-Ketten), Keep Preloaded, Load-Cues, gleich fällige Trigger,
//! Obergrenzen – und dass alles andere wieder freigegeben wird.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use kuhplay::core::{
    ContinueMode, ControlAction, Cue, CueList, CueTrigger, CueType, Fps, MediaSlice, PreloadMode,
    Timecode,
};
use kuhplay::engine::spawn_mock_engine;
use kuhplay::gui::app::{PRELOAD_GOS, PRELOAD_MAX_VIDEO};
use kuhplay::gui::ShowApp;
use uuid::Uuid;

fn audio(number: &str) -> Cue {
    let mut cue = Cue::new(number, "Audio", CueType::Audio);
    cue.target_path = Some(format!("/test/{number}.wav"));
    cue.duration = Duration::from_secs(60);
    cue
}

fn video(number: &str) -> Cue {
    let mut cue = Cue::new(number, "Video", CueType::Video);
    cue.target_path = Some(format!("/test/{number}.mp4"));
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

fn wanted(app: &ShowApp) -> HashSet<Uuid> {
    app.wanted_preloads().iter().map(|i| i.cue_id).collect()
}

fn id(app: &ShowApp, number: &str) -> Uuid {
    app.carts
        .active()
        .cues()
        .iter()
        .find(|c| c.number == number)
        .map(|c| c.id)
        .unwrap()
}

/// Engine-Events abholen, bis `done` gilt (Mock läuft in eigenem Thread).
fn settle(app: &mut ShowApp, done: impl Fn(&ShowApp) -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) {
        app.update_preloads();
        app.poll_engine_events();
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn next_gos_are_preloaded_with_group_children() {
    let mut group = Cue::new("2", "Group", CueType::Group);
    group.children.push(video("2.1"));
    group.children.push(audio("2.2"));
    let mut off = audio("2.3");
    off.is_armed = false;
    group.children.push(off);
    let mut disarmed = audio("3");
    disarmed.is_armed = false;
    let app = app_with(vec![
        audio("1"),
        group,
        disarmed,
        audio("4"),
        audio("5"),
        audio("6"),
    ]);
    assert_eq!(PRELOAD_GOS, 3);
    let got = wanted(&app);
    let kids: Vec<Uuid> = app.carts.active().cues()[1]
        .children
        .iter()
        .map(|c| c.id)
        .collect();
    assert!(got.contains(&id(&app, "1")));
    assert!(got.contains(&kids[0]) && got.contains(&kids[1]), "Gruppe");
    assert!(!got.contains(&kids[2]), "disarmtes Kind nicht");
    assert!(!got.contains(&id(&app, "3")), "disarmt");
    assert!(got.contains(&id(&app, "4")), "drittes GO");
    assert!(!got.contains(&id(&app, "5")), "nur 3 GOs");
}

#[test]
fn auto_continue_chain_counts_as_one_go_and_window_follows_playhead() {
    let mut first = audio("1");
    first.continue_mode = ContinueMode::AutoContinue;
    let mut app = app_with(vec![first, audio("2"), audio("3"), audio("4"), audio("5")]);
    let got = wanted(&app);
    for n in ["1", "2", "3", "4"] {
        assert!(got.contains(&id(&app, n)), "{n}");
    }
    assert!(!got.contains(&id(&app, "5")));

    app.carts.set_cursor(3);
    let got = wanted(&app);
    assert!(!got.contains(&id(&app, "1")), "hinter dem Playhead frei");
    assert!(got.contains(&id(&app, "4")) && got.contains(&id(&app, "5")));
}

#[test]
fn start_position_and_routing_match_the_play() {
    let mut cue = audio("1");
    cue.slices.push(MediaSlice::new(
        Duration::from_secs(12),
        Duration::from_secs(20),
        1,
    ));
    let app = app_with(vec![cue]);
    let items = app.wanted_preloads();
    assert_eq!(
        items[0].seek,
        Duration::from_secs(12),
        "ab der ersten Slice"
    );
    assert_eq!(items[0].path, "/test/1.wav");
}

#[test]
fn video_count_is_capped() {
    let mut group = Cue::new("1", "Wall", CueType::Group);
    for i in 0..(PRELOAD_MAX_VIDEO + 3) {
        group.children.push(video(&format!("1.{i}")));
    }
    let app = app_with(vec![group, audio("2")]);
    let items = app.wanted_preloads();
    let videos = items.iter().filter(|i| i.path.ends_with(".mp4")).count();
    assert_eq!(videos, PRELOAD_MAX_VIDEO);
    assert!(
        items.iter().any(|i| i.path == "/test/2.wav"),
        "Audio hat eigene Grenze"
    );
}

#[test]
fn preload_always_holds_cues_anywhere_in_the_list() {
    let mut far = video("9");
    far.preload = PreloadMode::Always;
    let mut cues: Vec<Cue> = (1..=8).map(|n| audio(&n.to_string())).collect();
    cues.push(far);
    let app = app_with(cues);
    assert!(wanted(&app).contains(&id(&app, "9")));
}

#[test]
fn load_cue_pins_its_target_until_it_started() {
    let mut app = app_with(vec![
        Cue::new("1", "Load", CueType::Control)
            .with_control(ControlAction::Load)
            .with_control_target("8"),
        audio("2"),
        audio("3"),
        audio("4"),
        audio("5"),
        audio("6"),
        audio("7"),
        audio("8"),
    ]);
    let target = id(&app, "8");
    assert!(!wanted(&app).contains(&target));
    app.go_now();
    assert!(wanted(&app).contains(&target), "vom Load-Cue gehalten");
    settle(&mut app, |a| !a.is_preloading(target));
    assert!(!app.is_preloading(target), "startbereit gemeldet");

    // Starten: festhalten endet (QLab-Verhalten).
    app.carts.set_cursor(7);
    app.go_now();
    settle(&mut app, |a| {
        !a.wanted_preloads().iter().any(|i| i.cue_id == target)
    });
    assert!(!wanted(&app).contains(&target));
}

#[test]
fn timecode_trigger_due_soon_is_preloaded() {
    let tc = |s: u64| Timecode::from_hmsf(1, 0, s, 0, Fps::Fps25);
    let mut soon = audio("10");
    soon.triggers.push(CueTrigger::Timecode(tc(8)));
    let mut later = audio("11");
    later.triggers.push(CueTrigger::Timecode(tc(40)));
    let mut cues: Vec<Cue> = (1..=6).map(|n| audio(&n.to_string())).collect();
    cues.push(soon);
    cues.push(later);
    let mut app = app_with(cues);
    assert!(
        !wanted(&app).contains(&id(&app, "10")),
        "ohne laufenden Timecode"
    );
    app.receive_timecode(tc(0));
    let got = wanted(&app);
    assert!(got.contains(&id(&app, "10")), "in 8 s fällig");
    assert!(!got.contains(&id(&app, "11")), "erst in 40 s");
}

#[test]
fn preload_set_is_reported_loaded_and_released() {
    let mut app = app_with((1..=6).map(|n| audio(&n.to_string())).collect());
    let first = id(&app, "1");
    settle(&mut app, |a| {
        !a.is_preloading(first) && a.wanted_preloads().len() == 3
    });
    assert!(!app.is_preloading(first));
    // Playhead weiter: Cue 1 wird freigegeben, 4 nachgeladen.
    app.carts.set_cursor(3);
    let fourth = id(&app, "4");
    settle(&mut app, |a| !a.is_preloading(fourth));
    assert!(!wanted(&app).contains(&first));
}

#[test]
fn stopped_timecode_keeps_the_next_trigger_ready() {
    let tc = |m: u64| Timecode::from_hmsf(1, m, 0, 0, Fps::Fps25);
    let mut next = audio("10");
    next.triggers.push(CueTrigger::Timecode(tc(5)));
    let mut same = video("11");
    same.triggers.push(CueTrigger::Timecode(tc(5)));
    let mut after = audio("12");
    after.triggers.push(CueTrigger::Timecode(tc(6)));
    let mut cues: Vec<Cue> = (1..=6).map(|n| audio(&n.to_string())).collect();
    cues.extend([next, same, after]);
    let mut app = app_with(cues);
    app.receive_timecode(tc(0));
    std::thread::sleep(Duration::from_millis(1100)); // Timecode steht
    let (_, running) = app.timecode_reference().unwrap();
    assert!(!running);
    let got = wanted(&app);
    assert!(
        got.contains(&id(&app, "10")) && got.contains(&id(&app, "11")),
        "nächster Zeitpunkt"
    );
    assert!(!got.contains(&id(&app, "12")), "übernächster nicht");
}

#[test]
fn follow_generator_preloads_from_the_generator_position() {
    let tc = |m: u64| Timecode::from_hmsf(1, m, 0, 0, Fps::Fps25);
    let mut cue = audio("10");
    cue.triggers.push(CueTrigger::Timecode(tc(2)));
    let mut cues: Vec<Cue> = (1..=6).map(|n| audio(&n.to_string())).collect();
    cues.push(cue);
    let mut app = app_with(cues);
    assert!(
        !wanted(&app).contains(&id(&app, "10")),
        "kein Timecode bekannt"
    );
    let mut cfg = app.timecode.clone();
    cfg.follow_generator = true;
    cfg.gen_start = tc(0);
    app.set_timecode_config(cfg);
    assert!(
        wanted(&app).contains(&id(&app, "10")),
        "Generator steht bei 01:00"
    );
}

#[test]
fn preload_off_is_skipped_but_a_load_cue_still_loads_it() {
    let mut off = video("2");
    off.preload = PreloadMode::Off;
    let mut group = Cue::new("3", "Group", CueType::Group);
    group.preload = PreloadMode::Off;
    group.children.push(audio("3.1"));
    let mut tc_off = audio("10");
    tc_off.preload = PreloadMode::Off;
    tc_off
        .triggers
        .push(CueTrigger::Timecode(Timecode::from_hmsf(
            1,
            0,
            5,
            0,
            Fps::Fps25,
        )));
    let mut app = app_with(vec![
        audio("1"),
        off,
        group,
        audio("4"),
        Cue::new("5", "Load", CueType::Control)
            .with_control(ControlAction::Load)
            .with_control_target("2"),
        tc_off,
    ]);
    app.receive_timecode(Timecode::from_hmsf(1, 0, 0, 0, Fps::Fps25));
    let kid = app.carts.active().cues()[2].children[0].id;
    let got = wanted(&app);
    assert!(got.contains(&id(&app, "1")));
    assert!(!got.contains(&id(&app, "2")), "Off");
    assert!(!got.contains(&kid), "Gruppe Off samt Inhalt");
    assert!(!got.contains(&id(&app, "10")), "Off auch bei Timecode");

    app.carts.set_cursor(4);
    app.go_now(); // Load-Cue auf 2
    assert!(
        wanted(&app).contains(&id(&app, "2")),
        "Load-Cue lädt trotzdem"
    );
}

#[test]
fn preload_mode_is_saved_only_when_not_auto() {
    let mut cue = audio("1");
    let json = serde_json::to_string(&cue).unwrap();
    assert!(!json.contains("\"preload\""), "Auto wird nicht gespeichert");
    cue.preload = PreloadMode::Off;
    let json = serde_json::to_string(&cue).unwrap();
    assert!(json.contains("\"preload\":\"off\""), "{json}");
    let back: Cue = serde_json::from_str(&json).unwrap();
    assert_eq!(back.preload, PreloadMode::Off);
}
