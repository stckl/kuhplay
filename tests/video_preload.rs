//! Vorladen von Video-Cues (`EngineCommand::Load`): ffmpeg startet pausiert,
//! beim Play ist das erste Bild sofort da – kein Schwarz zwischen Video-Cues.
//! Braucht ffmpeg/ffprobe (sonst SKIP).

use std::collections::HashSet;
use std::time::{Duration, Instant};

use kuhplay::core::{LoopMode, Stage, StageGeometry, SurfaceGeometry};
use kuhplay::engine::{
    new_frame_store, new_opacity_store, new_route_frame_store, new_stage_frame_store,
    EngineCommand, EngineEvent, FrameStore, MediaEngine, RealMediaEngine, StageFrameStore,
};

/// 3-s-Testvideo (helles Testbild, 320×180) – `None` ohne ffmpeg.
fn test_video(dir: &std::path::Path) -> Option<String> {
    let path = dir.join("hell.mp4");
    let ok = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x180:rate=25:duration=3",
        ])
        .args(["-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .is_ok_and(|s| s.success());
    ok.then(|| path.display().to_string())
}

fn engine() -> (RealMediaEngine, FrameStore, StageFrameStore) {
    let frames = new_frame_store();
    let stages = new_stage_frame_store();
    let (tx, _rx) = crossbeam_channel::unbounded();
    let mut e = RealMediaEngine::new(
        frames.clone(),
        new_opacity_store(),
        stages.clone(),
        new_route_frame_store(),
        tx,
    );
    e.handle(EngineCommand::ConfigureStage {
        stage: Stage::new("Main", StageGeometry::new(320.0, 180.0)),
    })
    .unwrap();
    (e, frames, stages)
}

fn play(cue_id: uuid::Uuid, path: &str, pre_wait: Duration) -> EngineCommand {
    EngineCommand::Play {
        cue_id,
        path: Some(path.to_string()),
        duration: None,
        pre_wait,
        post_wait: Duration::ZERO,
        loop_mode: LoopMode::Once,
        slices: Vec::new(),
        route: None,
        timecode_in: None,
        stage: Some("Main".into()),
        layer: 1,
        surface: Some(SurfaceGeometry::fit()),
        in_point: None,
        out_point: None,
    }
}

/// Stage-Mitte dunkel (nichts zu sehen)?
fn stage_dark(stages: &StageFrameStore) -> bool {
    stages.lock().unwrap().get("Main").is_none_or(|s| {
        let i = (90 * 320 + 160) * 4;
        s.rgba[i..i + 3].iter().all(|&c| c < 8)
    })
}

fn tick_for(e: &mut RealMediaEngine, d: Duration) {
    let t = Instant::now();
    while t.elapsed() < d {
        e.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn preloaded_video_shows_its_first_frame_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = test_video(dir.path()) else {
        println!("SKIP: ffmpeg fehlt");
        return;
    };
    let (mut e, frames, stages) = engine();
    let cue = uuid::Uuid::new_v4();
    e.handle(EngineCommand::Load {
        cue_id: cue,
        path: Some(path.clone()),
    })
    .unwrap();
    tick_for(&mut e, Duration::from_secs(2)); // ffmpeg hat vorgestartet
    assert!(stage_dark(&stages), "vorgeladen, aber noch nicht sichtbar");

    let go = Instant::now();
    e.handle(play(cue, &path, Duration::ZERO)).unwrap();
    e.tick();
    assert!(
        frames.lock().unwrap().contains_key(&cue),
        "erstes Bild bereit"
    );
    assert!(
        !stage_dark(&stages),
        "Bild steht im ersten Tick auf der Stage"
    );
    assert!(
        go.elapsed() < Duration::from_millis(100),
        "{:?}",
        go.elapsed()
    );

    // Läuft weiter (neue Bilder kommen).
    let first = frames.lock().unwrap().get(&cue).cloned().unwrap();
    tick_for(&mut e, Duration::from_millis(300));
    let later = frames.lock().unwrap().get(&cue).cloned().unwrap();
    assert!(
        !std::sync::Arc::ptr_eq(&first, &later),
        "Video läuft weiter"
    );
}

#[test]
fn preloaded_video_stays_hidden_during_pre_wait() {
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = test_video(dir.path()) else {
        println!("SKIP: ffmpeg fehlt");
        return;
    };
    let (mut e, _frames, stages) = engine();
    let cue = uuid::Uuid::new_v4();
    e.handle(EngineCommand::Load {
        cue_id: cue,
        path: Some(path.clone()),
    })
    .unwrap();
    tick_for(&mut e, Duration::from_secs(2));
    e.handle(play(cue, &path, Duration::from_millis(800)))
        .unwrap();
    tick_for(&mut e, Duration::from_millis(400));
    assert!(stage_dark(&stages), "in der Pre-Wait noch nichts zu sehen");
    tick_for(&mut e, Duration::from_millis(800));
    assert!(!stage_dark(&stages), "nach der Pre-Wait sichtbar");
}

#[test]
fn load_cue_stays_preloaded_until_unload_standby_preload_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = test_video(dir.path()) else {
        println!("SKIP: ffmpeg fehlt");
        return;
    };
    let frames = new_frame_store();
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut e = RealMediaEngine::new(
        frames.clone(),
        new_opacity_store(),
        new_stage_frame_store(),
        new_route_frame_store(),
        tx,
    );
    let unloaded = |rx: &crossbeam_channel::Receiver<EngineEvent>| -> Vec<uuid::Uuid> {
        rx.try_iter()
            .filter_map(|ev| match ev {
                EngineEvent::Unloaded { cue_id } => Some(cue_id),
                _ => None,
            })
            .collect()
    };
    let (pinned, next1, next2) = (
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
    );
    // Load-Cue hält fest, Standby-Vorladen ersetzt nur sich selbst.
    e.handle(EngineCommand::Load {
        cue_id: pinned,
        path: Some(path.clone()),
    })
    .unwrap();
    e.handle(EngineCommand::PreloadNext {
        cue_id: next1,
        path: path.clone(),
    })
    .unwrap();
    assert!(
        unloaded(&rx).is_empty(),
        "Load-Cue bleibt beim Standby-Vorladen"
    );
    e.handle(EngineCommand::PreloadNext {
        cue_id: next2,
        path: path.clone(),
    })
    .unwrap();
    assert_eq!(unloaded(&rx), vec![next1], "alter Standby-Cue verdrängt");

    tick_for(&mut e, Duration::from_secs(2));
    assert!(
        frames.lock().unwrap().contains_key(&pinned),
        "erstes Bild bereit"
    );

    // Gezielt freigeben: Bild weg; dann alle übrigen.
    e.handle(EngineCommand::Unload {
        cue_id: Some(pinned),
    })
    .unwrap();
    assert_eq!(unloaded(&rx), vec![pinned]);
    assert!(!frames.lock().unwrap().contains_key(&pinned), "RAM frei");
    e.handle(EngineCommand::Unload { cue_id: None }).unwrap();
    assert_eq!(unloaded(&rx), vec![next2]);
    e.handle(EngineCommand::Unload { cue_id: None }).unwrap();
    assert!(unloaded(&rx).is_empty(), "nichts mehr vorgeladen");
}

/// Kurzer Ton (2 s Sinus) – `None` ohne ffmpeg.
fn test_audio(dir: &std::path::Path) -> Option<String> {
    let path = dir.join("ton.wav");
    let ok = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("sine=frequency=440:duration=2")
        .arg(&path)
        .status()
        .is_ok_and(|s| s.success());
    ok.then(|| path.display().to_string())
}

fn events_engine() -> (
    RealMediaEngine,
    FrameStore,
    crossbeam_channel::Receiver<EngineEvent>,
) {
    let frames = new_frame_store();
    let (tx, rx) = crossbeam_channel::unbounded();
    let e = RealMediaEngine::new(
        frames.clone(),
        new_opacity_store(),
        new_stage_frame_store(),
        new_route_frame_store(),
        tx,
    );
    (e, frames, rx)
}

fn item(cue_id: uuid::Uuid, path: &str) -> kuhplay::engine::PreloadItem {
    kuhplay::engine::PreloadItem {
        cue_id,
        path: path.to_string(),
        seek: Duration::ZERO,
        route: None,
    }
}

#[test]
fn preload_set_holds_several_videos_reports_ready_and_releases() {
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = test_video(dir.path()) else {
        println!("SKIP: ffmpeg fehlt");
        return;
    };
    let (mut e, frames, rx) = events_engine();
    let (a, b, c) = (
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
    );
    e.handle(EngineCommand::Preload {
        items: vec![item(a, &path), item(b, &path), item(c, &path)],
    })
    .unwrap();
    // `Loaded` erst, wenn das erste Bild wirklich bereitliegt.
    let mut loaded = HashSet::new();
    let t = Instant::now();
    while loaded.len() < 3 && t.elapsed() < Duration::from_secs(5) {
        e.tick();
        for ev in rx.try_iter() {
            if let EngineEvent::Loaded { cue_id } = ev {
                assert!(frames.lock().unwrap().contains_key(&cue_id), "Bild da");
                loaded.insert(cue_id);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(loaded, HashSet::from([a, b, c]), "alle drei startbereit");

    // Neue Menge ohne a: a wird freigegeben, b und c bleiben.
    e.handle(EngineCommand::Preload {
        items: vec![item(b, &path), item(c, &path)],
    })
    .unwrap();
    let unloaded: Vec<_> = rx
        .try_iter()
        .filter_map(|ev| match ev {
            EngineEvent::Unloaded { cue_id } => Some(cue_id),
            _ => None,
        })
        .collect();
    assert_eq!(unloaded, vec![a]);
    assert!(!frames.lock().unwrap().contains_key(&a), "Speicher frei");

    // b startet ohne Ladeverzögerung.
    let go = Instant::now();
    e.handle(play(b, &path, Duration::ZERO)).unwrap();
    e.tick();
    assert!(
        go.elapsed() < Duration::from_millis(100),
        "{:?}",
        go.elapsed()
    );
    assert!(frames.lock().unwrap().contains_key(&b));
}

#[test]
fn preloaded_audio_starts_from_its_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = test_audio(dir.path()) else {
        println!("SKIP: ffmpeg fehlt");
        return;
    };
    if kuhplay::engine::audio_backend::output_devices().is_empty() {
        println!("SKIP: kein Audio-Ausgang");
        return;
    }
    let (mut e, _frames, rx) = events_engine();
    let cue = uuid::Uuid::new_v4();
    e.handle(EngineCommand::Preload {
        items: vec![item(cue, &path)],
    })
    .unwrap();
    let t = Instant::now();
    let mut ready = false;
    while !ready && t.elapsed() < Duration::from_secs(3) {
        e.tick();
        ready = rx
            .try_iter()
            .any(|ev| matches!(ev, EngineEvent::Loaded { cue_id } if cue_id == cue));
        std::thread::sleep(Duration::from_millis(5));
    }
    if !ready {
        println!("SKIP: Audio-Gerät nicht nutzbar");
        return;
    }
    let go = Instant::now();
    e.handle(play(cue, &path, Duration::ZERO)).unwrap();
    e.tick();
    let started = go.elapsed();
    assert!(started < Duration::from_millis(20), "{started:?}");
    assert!(
        rx.try_iter()
            .any(|ev| matches!(ev, EngineEvent::Started { cue_id, .. } if cue_id == cue)),
        "im ersten Tick gestartet"
    );
}

#[test]
fn late_timecode_start_catches_up_without_reloading() {
    use kuhplay::core::{Fps, Timecode};
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = test_video(dir.path()) else {
        println!("SKIP: ffmpeg fehlt");
        return;
    };
    let (mut e, frames, rx) = events_engine();
    let cue = uuid::Uuid::new_v4();
    e.handle(EngineCommand::Preload {
        items: vec![item(cue, &path)],
    })
    .unwrap();
    tick_for(&mut e, Duration::from_secs(2));
    let start = Timecode::from_hmsf(1, 0, 0, 0, Fps::Fps25);
    let mut cmd = play(cue, &path, Duration::ZERO);
    if let EngineCommand::Play { timecode_in, .. } = &mut cmd {
        *timecode_in = Some(start);
    }
    let go = Instant::now();
    e.handle(cmd).unwrap();
    e.tick();
    assert!(frames.lock().unwrap().contains_key(&cue), "sofort Bild");
    // Der Trigger kam 4 Frames zu spät: der Timecode steht schon weiter.
    for _ in 0..10 {
        let late = Timecode::from_duration(go.elapsed(), Fps::Fps25).frames + 4;
        e.receive_timecode(start.add_frames(late));
        tick_for(&mut e, Duration::from_millis(40));
    }
    let events: Vec<EngineEvent> = rx.try_iter().collect();
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, EngineEvent::TimecodeJump { .. })),
        "weich aufgeholt, kein Neuladen"
    );
    assert!(events
        .iter()
        .any(|ev| matches!(ev, EngineEvent::Position { cue_id, .. } if *cue_id == cue)));
}
