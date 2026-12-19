use super::*;
use crate::engine::spawn_mock_engine;

/// Block M5: 60-Zeichen-Gerätename wird in der Kopfzeile gekürzt („…“),
/// der volle Name darf nicht gerendert werden (Spaltenbreite bleibt schmal).
#[test]
fn device_name_is_truncated_not_widening() {
    let ctx = egui::Context::default();
    crate::gui::icons::install(&ctx);
    let mut app = ShowApp::new(spawn_mock_engine());
    app.ui.workspace_settings_open = true;
    app.ui.workspace_settings_page = SettingsPage::Audio;
    let long_name = "A".repeat(60);
    app.audio_devices = Some(AudioDeviceList {
        devices: vec![crate::engine::audio_backend::OutputDevice {
            name: long_name.clone(),
            channels: 2,
            sample_rate: 48000,
        }],
        default_name: None,
    });
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run(raw.clone(), |ctx| app.draw_workspace(ctx));
    for _ in 0..2 {
        out = ctx.run(raw.clone(), |ctx| app.draw_workspace(ctx));
    }
    let has = |needle: &str| {
        out.shapes.iter().any(|shape| {
            matches!(shape.shape, egui::Shape::Text(ref t) if t.galley.job.text.contains(needle))
        })
    };
    assert!(!has(&long_name), "voller Name gerendert");
    assert!(has("…"), "gekürzter Name mit … erwartet");
}
