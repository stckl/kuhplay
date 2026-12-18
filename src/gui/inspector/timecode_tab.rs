//! Inspector-Tab „Timecode" (Timecode-Cue): Trigger-Zeitcode
//! (`HH:MM:SS:FF`) + Bildrate. Der Cue feuert, wenn der externe Timecode
//! (OSC `/kuhplay/timecode "01:00:00:00" 25`, später LTC/MTC) den Trigger
//! erreicht. Manuelles GO verhält sich wie ein Wait-Cue mit `duration`.

use egui::RichText;

use crate::core::{CueType, Fps, Timecode};

use super::theme;
use crate::gui::app::ShowApp;

/// Tab „Timecode" (Timecode-Cue): Trigger-Zeitcode + FPS.
pub fn draw_timecode(ui: &mut egui::Ui, app: &mut ShowApp) {
    let Some(cue) = app.carts.selected_mut() else {
        ui.label(RichText::new("No cue selected").weak());
        return;
    };
    if cue.cue_type != CueType::Timecode {
        ui.label(RichText::new("Timecode only for timecode cues").weak());
        return;
    }
    if cue.tc_trigger.is_none() {
        cue.tc_trigger = Some(Timecode::default());
    }
    let Some(tc) = &mut cue.tc_trigger else {
        return;
    };

    theme::form_grid("inspector_timecode_grid").show(ui, |ui| {
        theme::field_label(ui, "Trigger");
        // Anzeige HH:MM:SS:FF als vier DragValues (bei Drop-Frame werden
        // übersprungene Nummern auf die nächste gültige gesetzt).
        let fps = tc.fps.frames_per_second();
        let (mut h, mut m, mut s, mut f) = tc.to_hmsf();
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut h)
                    .speed(1.0)
                    .range(0..=23)
                    .prefix("h"),
            );
            ui.label(":");
            ui.add(
                egui::DragValue::new(&mut m)
                    .speed(1.0)
                    .range(0..=59)
                    .prefix("m"),
            );
            ui.label(":");
            ui.add(
                egui::DragValue::new(&mut s)
                    .speed(1.0)
                    .range(0..=59)
                    .prefix("s"),
            );
            ui.label(if tc.fps.is_drop() { ";" } else { ":" });
            ui.add(
                egui::DragValue::new(&mut f)
                    .speed(1.0)
                    .range(0..=fps - 1)
                    .prefix("f"),
            );
        });
        *tc = Timecode::from_hmsf(h, m, s, f, tc.fps);
        ui.end_row();

        theme::field_label(ui, "FPS");
        let mut fps_sel = tc.fps;
        egui::ComboBox::from_id_salt("timecode_fps_combo")
            .selected_text(fps_sel.label())
            .show_ui(ui, |ui| {
                for v in Fps::ALL {
                    ui.selectable_value(&mut fps_sel, v, v.label());
                }
            });
        if fps_sel != tc.fps {
            *tc = tc.with_fps(fps_sel);
        }
        ui.end_row();

        theme::field_label(ui, "Trigger at");
        ui.label(
            RichText::new(format!("{tc}"))
                .monospace()
                .color(theme::palette::TEXT),
        );
        ui.end_row();
    });

    ui.add_space(theme::size::SPACE_SMALL);
    ui.label(
        RichText::new(
            "Fires when incoming timecode reaches the trigger. Input e.g. OSC: \
             /kuhplay/timecode \"01:00:00:00\" 25, or LTC/MTC (Settings → Timecode). \
             Manual GO acts like a Wait cue with the cue's duration.",
        )
        .small()
        .color(theme::palette::TEXT_DIM),
    );
    if cue.tc_trigger.is_none() {
        ui.label(
            RichText::new("No trigger set (cue would be broken)").color(theme::palette::ERROR),
        );
    }
}
