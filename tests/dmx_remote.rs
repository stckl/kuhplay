//! DMX-Fernsteuerung: Aktionen in der App, Speichern mit der Show und
//! echter Empfang über UDP (Art-Net/sACN an localhost).

use std::time::{Duration, Instant};

use kuhplay::core::light::{artnet_packet, sacn_packet, DMX_CHANNELS};
use kuhplay::core::{ControlAction, Cue, CueList, CueType, DmxAction, DmxProtocol};
use kuhplay::engine::spawn_mock_engine;
use kuhplay::gui::ShowApp;
use kuhplay::remote::dmx_in::DmxInput;

fn app_with_rows(n: usize) -> ShowApp {
    let mut app = ShowApp::new(spawn_mock_engine());
    let mut list = CueList::new();
    for i in 1..=n {
        let mut cue = Cue::new(i.to_string(), "Audio", CueType::Audio);
        cue.target_path = Some("/test/audio.wav".to_string());
        cue.duration = Duration::from_secs(60);
        list.add(cue);
    }
    *app.carts.active_mut() = list;
    app
}

#[test]
fn go_row_plays_that_row_and_the_list_continues_after_it() {
    let mut app = app_with_rows(5);
    app.apply_dmx_action(DmxAction::GoRow(2));
    app.poll_engine_events();
    assert!(
        app.carts.active().cues()[2].status.is_active(),
        "Zeile 3 läuft"
    );
    assert_eq!(app.carts.cursor(), 3, "nächstes GO = Zeile 4");
    // Nicht vorhandene Zeile: nichts passiert.
    app.apply_dmx_action(DmxAction::GoRow(40));
    assert_eq!(app.carts.cursor(), 3);
}

#[test]
fn playhead_row_and_counter_reset() {
    let mut app = app_with_rows(3);
    app.apply_dmx_action(DmxAction::SetPlayheadRow(1));
    assert_eq!(app.carts.cursor(), 1);
    app.apply_dmx_action(DmxAction::SetPlayheadRow(99));
    assert_eq!(app.carts.cursor(), 1, "Zeile fehlt: Playhead bleibt");
    let mut jump = Cue::new("9", "Loop", CueType::Control)
        .with_control(ControlAction::Jump)
        .with_control_target("1");
    jump.jump_done = 3;
    app.carts.active_mut().add(jump);
    app.apply_dmx_action(DmxAction::ResetCounters);
    assert_eq!(app.carts.active().cues()[3].jump_done, 0);
}

#[test]
fn dmx_settings_are_saved_with_the_show() {
    let mut app = ShowApp::new(spawn_mock_engine());
    app.dmx_remote.protocol = DmxProtocol::ArtNet;
    app.dmx_remote.universe = 3;
    app.dmx_remote.address = 201;
    app.dmx_remote.rows = 20;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dmx.kuhplay");
    app.save_show(&path);
    let mut other = ShowApp::new(spawn_mock_engine());
    other.load_show(&path).unwrap();
    assert_eq!(other.dmx_remote, app.dmx_remote);
}

fn receive(input: &DmxInput, send: impl Fn()) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        send();
        if let Some(frame) = input.drain().pop() {
            return frame.data;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("kein DMX-Paket empfangen");
}

#[test]
fn receives_artnet_and_sacn_over_udp() {
    let mut state = [0u8; DMX_CHANNELS];
    state[0] = 42;
    state[100] = 255;
    let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();

    // Ungewöhnliche Universes, damit fremder Verkehr im Netz nicht stört.
    let art = DmxInput::start(DmxProtocol::ArtNet, 0x7ABC, || {}).unwrap();
    let packet = artnet_packet(0x7ABC, &state, 0);
    let data = receive(&art, || {
        sender.send_to(&packet, "127.0.0.1:6454").unwrap();
    });
    assert_eq!((data[0], data[100]), (42, 255));
    drop(art);

    let sacn = DmxInput::start(DmxProtocol::Sacn, 61234, || {}).unwrap();
    let packet = sacn_packet(61234, &state, 0, &[1u8; 16], "test");
    let data = receive(&sacn, || {
        sender.send_to(&packet, "127.0.0.1:5568").unwrap();
    });
    assert_eq!((data[0], data[100]), (42, 255));
}
