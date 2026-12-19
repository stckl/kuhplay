//! Seite Video: Stages-Tabelle, Geräte und Multi-Output-Assistent.

use super::*;

/// Reiter „Video Outputs (Stages)“: Tabelle Name, Auflösung, Devices,
/// Edit, Monitor, Löschen + „New Stage“-Menü.
pub(super) fn draw_stages_table(ui: &mut egui::Ui, app: &mut ShowApp) {
    let stages: Vec<crate::core::Stage> = app.stages.stages().to_vec();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(
                    "A stage is the picture cues play on. Its regions show on output routes.",
                )
                .color(theme::palette::TEXT_DIM),
            );
            ui.add_space(theme::size::SPACE_MEDIUM);
            for stage in stages {
                let devices: Vec<String> = stage
                    .regions
                    .iter()
                    .filter_map(|r| r.route)
                    .filter_map(|id| app.routes.find(id))
                    .map(|route| route.name.clone())
                    .collect();
                let in_use = app.carts.stage_in_use(&stage.name);
                let mut edit = false;
                let mut monitor = app.stage_windows.contains(&stage.name);
                let mut delete = false;
                egui::Frame::none()
                    .fill(theme::palette::RAISED)
                    .rounding(egui::Rounding::same(5.0))
                    .inner_margin(egui::Margin::same(theme::size::SPACE_MEDIUM))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        theme::form_grid(&format!("stage_row_{}", stage.id)).show(ui, |ui| {
                            theme::field_label(ui, "Name");
                            ui.label(&stage.name);
                            ui.end_row();
                            theme::field_label(ui, "Resolution");
                            ui.label(format!(
                                "{}x{}",
                                stage.geometry.width as u32, stage.geometry.height as u32
                            ));
                            ui.end_row();
                            theme::field_label(ui, "Devices");
                            ui.label(if devices.is_empty() {
                                "-".to_string()
                            } else {
                                devices.join(", ")
                            })
                            .on_hover_text("Output routes fed by this stage");
                            ui.end_row();
                            theme::field_label(ui, "Actions");
                            ui.horizontal(|ui| {
                                if ui.button("Edit").clicked() {
                                    edit = true;
                                }
                                if ui
                                    .selectable_label(monitor, "Monitor")
                                    .on_hover_text("Open the stage monitor window")
                                    .clicked()
                                {
                                    monitor = !monitor;
                                }
                                let delete_button =
                                    ui.add_enabled(!in_use, egui::Button::new("Delete"));
                                let clicked = delete_button.clicked();
                                delete_button.on_disabled_hover_text("Cues still use this stage");
                                delete = clicked;
                            });
                            ui.end_row();
                        });
                    });
                if edit {
                    app.stage_editor_open = Some(stage.id);
                }
                if monitor {
                    app.stage_windows.insert(stage.name.clone());
                } else {
                    app.stage_windows.remove(&stage.name);
                }
                if delete {
                    app.remove_stage(&stage.name);
                }
                ui.add_space(theme::size::SPACE_SMALL);
            }
            // „New Stage“ mit Menü (leer / mit Output / Multi-Output).
            egui::ComboBox::from_id_salt("new_stage_menu")
                .selected_text("+ New Stage")
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(false, "Empty Stage (1920x1080)")
                        .clicked()
                    {
                        app.add_empty_stage();
                    }
                    if ui.selectable_label(false, "Stage with Output").clicked() {
                        app.add_stage_with_output();
                    }
                    if ui.selectable_label(false, "Multi-Output Stage…").clicked() {
                        app.multi_output_wizard = Some(Default::default());
                    }
                });
        });
}

/// Reiter „Output Devices“: Name, Auflösung, Info (Hz) + Refresh +
/// Hinweis auf die Systemeinstellungen.
pub(super) fn draw_devices_page(ui: &mut egui::Ui, app: &mut ShowApp) {
    let mut refresh = false;
    ui.horizontal(|ui| {
        theme::section_label(ui, "Output Devices");
        if ui.button("Refresh").clicked() {
            refresh = true;
        }
    });
    ui.add_space(theme::size::SPACE_SMALL);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            theme::form_grid("devices_grid").show(ui, |ui| {
                for display in app.displays.iter().map(crate::core::DisplayRefInfo::from) {
                    let (w, h) = display.pixel_size();
                    theme::field_label(ui, &display.name);
                    ui.label(format!(
                        "{}x{} px ({}x{} pt)",
                        w, h, display.width, display.height
                    ));
                    ui.end_row();
                    theme::field_label(ui, "");
                    ui.label(format!(
                        "{}{}",
                        if display.frequency > 0.0 {
                            format!("{:.0} Hz", display.frequency)
                        } else {
                            "Hz unknown".to_string()
                        },
                        if display.scale_factor > 1.0 {
                            format!(", Retina x{}", display.scale_factor)
                        } else {
                            String::new()
                        }
                    ));
                    ui.end_row();
                }
            });
        });
    if refresh {
        app.refresh_displays();
    }
    config_hint(
        ui,
        "Arrange displays and change resolutions in the macOS System Settings (Displays).",
    );
}

/// Multi-Output-Assistent: Anzahl, Auflösung und Anordnung der Projektoren,
/// Overlap in Pixeln.
pub fn draw_multi_output_wizard(ctx: &egui::Context, app: &mut ShowApp) {
    let Some(wizard) = app.multi_output_wizard.clone() else {
        return;
    };
    let mut create = false;
    let mut cancel = false;
    let mut w = wizard.clone();
    let mut open = true;
    // Echtes OS-Fenster (in Headless-Tests: Overlay-Fallback).
    crate::gui::viewport_window::draw(
        ctx,
        &crate::gui::viewport_window::WindowSpec::new(
            "kuhplay-multi-output-wizard",
            "New Multi-Output Stage",
            [380.0, 320.0],
            [300.0, 240.0],
        )
        .show_mode_badge(app.show_mode)
        .resizable(false),
        &mut open,
        app,
        |_ctx, ui, _app| {
            ui.label(
                egui::RichText::new(
                    "Creates one output route per projector (left to right) and a stage \
                     whose regions share the picture with a soft edge overlap.",
                )
                .color(theme::palette::TEXT_DIM),
            );
            theme::form_grid("multi_output_wizard").show(ui, |ui| {
                theme::field_label(ui, "Layout");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut w.cols)
                            .range(1..=6)
                            .prefix("Cols "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut w.rows)
                            .range(1..=6)
                            .prefix("Rows "),
                    );
                });
                ui.end_row();
                theme::field_label(ui, "Resolution");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut w.width)
                            .range(16..=30000)
                            .prefix("W "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut w.height)
                            .range(16..=30000)
                            .prefix("H "),
                    );
                });
                ui.end_row();
                theme::field_label(ui, "Overlap");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut w.overlap_x)
                            .range(0..=2048)
                            .prefix("X "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut w.overlap_y)
                            .range(0..=2048)
                            .prefix("Y "),
                    );
                });
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.button("Create Stage").clicked() {
                    create = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        },
    );
    if create {
        app.add_multi_output_stage(&w);
        app.multi_output_wizard = None;
    } else if open && !cancel {
        app.multi_output_wizard = Some(w);
    } else {
        app.multi_output_wizard = None;
    }
}
