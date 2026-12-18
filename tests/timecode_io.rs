//! Timecode: Generator per Steuer-Cue, Chasing von Cues mit
//! Timecode-Trigger, Rücksprung, Follow-Generator, Speichern.

use std::time::Duration;

use kuhplay::core::timecode_io::chase_commands;
use kuhplay::core::{
    CartManager, ControlAction, Cue, CueList, CueStatus, CueTrigger, CueType, Fps, Timecode,
    TimecodeGenAction,
};
use kuhplay::engine::{spawn_mock_engine, EngineCommand};
use kuhplay::gui::ShowApp;
use uuid::Uuid;

fn tc(h: u64, m: u64, s: u64, f: u64) -> Timecode {
    Timecode::from_hmsf(h, m, s, f, Fps::Fps25)
}

fn audio(number: &str) -> Cue {
    let mut cue = Cue::new(number, "Audio", CueType::Audio);
    cue.target_path = Some("/test/audio.wav".to_string());
    cue.duration = Duration::from_secs(600);
    cue
}

#[test]
fn control_cues_drive_the_generator() {
    let mut app = ShowApp::new(spawn_mock_engine());
    let mut list = CueList::new();
    list.add(
        Cue::new("1", "TC start", CueType::Control).with_control(ControlAction::TimecodeStart),
    );
    let mut set =
        Cue::new("2", "TC set", CueType::Control).with_control(ControlAction::TimecodeSet);
    set.timecode_value = Some(tc(3, 0, 0, 0));
    list.add(set);
    list.add(Cue::new("3", "TC stop", CueType::Control).with_control(ControlAction::TimecodeStop));
    list.add(
        Cue::new("4", "TC reset", CueType::Control).with_control(ControlAction::TimecodeReset),
    );
    *app.carts.active_mut() = list;

    app.go_now();
    assert!(app.generator_timecode().1, "läuft nach Timecode Start");
    app.go_now();
    let (value, running) = app.generator_timecode();
    assert!(running);
    assert!(
        value.frames - tc(3, 0, 0, 0).frames < 5,
        "steht bei 03:00:00:00: {value}"
    );
    app.go_now();
    assert!(!app.generator_timecode().1, "steht nach Timecode Stop");
    app.go_now();
    assert_eq!(app.generator_timecode().0, app.timecode.gen_start, "Reset");
}

#[test]
fn timecode_set_without_value_is_an_error() {
    let mut list = CueList::new();
    list.add(Cue::new("1", "TC set", CueType::Control).with_control(ControlAction::TimecodeSet));
    let outcome = list.go().unwrap();
    assert!(outcome.commands.is_empty());
    assert_eq!(list.cues()[0].status, CueStatus::Error);
}

#[test]
fn chasing_ties_media_and_fades_to_the_timecode() {
    let mut carts = CartManager::new();
    let mut video = audio("1");
    video.pre_wait = Duration::from_secs(1);
    let id = video.id;
    carts.active_mut().add(video);
    let start = tc(3, 0, 0, 0);
    let now = tc(3, 0, 1, 23);
    let mut commands = vec![
        EngineCommand::Play {
            cue_id: id,
            path: None,
            duration: None,
            pre_wait: Duration::from_secs(1),
            post_wait: Duration::ZERO,
            loop_mode: Default::default(),
            slices: Vec::new(),
            route: None,
            timecode_in: None,
            stage: None,
            layer: 0,
            surface: None,
            in_point: None,
            out_point: None,
        },
        EngineCommand::Fade {
            cue_id: Uuid::new_v4(),
            target_cue: None,
            from: None,
            volume: Some(0.0),
            opacity: None,
            duration: Duration::from_secs(5),
            curve: Default::default(),
            stop_when_done: false,
        },
    ];
    chase_commands(&mut commands, start, now, &carts);
    match &commands[0] {
        EngineCommand::Play { timecode_in, .. } => {
            assert_eq!(*timecode_in, Some(tc(3, 0, 1, 0)), "Start + Pre-Wait")
        }
        other => panic!("{other:?}"),
    }
    match &commands[1] {
        EngineCommand::Fade { duration, .. } => {
            assert_eq!(
                *duration,
                Duration::from_millis(5000 - 1920),
                "Rest des Fades"
            )
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn timecode_trigger_fires_late_and_rewind_rearms() {
    let mut app = ShowApp::new(spawn_mock_engine());
    let mut cue = audio("1");
    cue.triggers.push(CueTrigger::Timecode(tc(3, 0, 0, 0)));
    *app.carts.active_mut() = {
        let mut list = CueList::new();
        list.add(cue);
        list
    };
    app.receive_timecode(tc(2, 59, 59, 0));
    app.poll_engine_events();
    assert_eq!(app.carts.active().cues()[0].status, CueStatus::Standby);
    // Timecode springt mitten hinein: Cue startet (und chased).
    app.receive_timecode(tc(3, 0, 1, 23));
    app.poll_engine_events();
    assert!(app.carts.active().cues()[0].status.is_active());
    // Zurück vor den Trigger: Cue stoppt und steht wieder bereit.
    app.receive_timecode(tc(2, 59, 50, 0));
    app.poll_engine_events();
    assert_eq!(app.carts.active().cues()[0].status, CueStatus::Standby);
    app.receive_timecode(tc(3, 0, 0, 2));
    app.poll_engine_events();
    assert!(
        app.carts.active().cues()[0].status.is_active(),
        "feuert erneut"
    );
}

#[test]
fn cues_follow_the_generator_when_enabled() {
    let mut app = ShowApp::new(spawn_mock_engine());
    let mut cfg = app.timecode.clone();
    cfg.follow_generator = true;
    cfg.gen_start = tc(1, 0, 0, 0);
    app.set_timecode_config(cfg);
    let mut cue = audio("1");
    cue.triggers.push(CueTrigger::Timecode(tc(1, 0, 0, 0)));
    let id = cue.id;
    let mut list = CueList::new();
    list.add(cue);
    *app.carts.active_mut() = list;
    app.timecode_action(TimecodeGenAction::Start);
    let ctx = egui::Context::default();
    let _ = ctx.run(egui::RawInput::default(), |ctx| app.poll_timecode(ctx));
    app.poll_engine_events();
    let (tc_in, source, _) = app.incoming_timecode().unwrap();
    assert!(tc_in.frames >= tc(1, 0, 0, 0).frames);
    assert_eq!(source.unwrap().label(), "GEN");
    let status = app.carts.find_cue_any(id).unwrap().status;
    assert!(status.is_active(), "{status:?}");
}

#[test]
fn timecode_settings_are_saved_with_the_show() {
    let mut app = ShowApp::new(spawn_mock_engine());
    let mut cfg = app.timecode.clone();
    cfg.input = kuhplay::core::TimecodeInput::Mtc;
    cfg.gen_fps = Fps::Fps30;
    cfg.ltc_out_channel = 8;
    cfg.follow_generator = true;
    app.set_timecode_config(cfg.clone());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tc.kuhplay");
    app.save_show(&path);
    let mut other = ShowApp::new(spawn_mock_engine());
    other.load_show(&path).unwrap();
    assert_eq!(other.timecode, cfg);
    assert_eq!(other.generator_timecode().0.fps, Fps::Fps30);
}
