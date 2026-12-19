//! „Workspace Settings"-Fenster (Workspace → Workspace Settings).
//!
//! Eigenes [`egui::Window`] mit linker Navigationsliste (General, Audio,
//! Video, Network, MIDI, Key Map). Die Stages/Screens-Verwaltung
//! lebt auf der Seite „Video" – der Screen-Editor
//! ([`super::screen_editor`]) ist hierher aus der Sidebar gewandert
//! (docs/TODO-offen.md Phase 1). Network und MIDI zeigen die aktuelle
//! Konfiguration nur an, geändert wird sie über Umgebungsvariablen.
//!
//! Geöffnet wird das Fenster über das Zahnrad im Footer bzw. das Menü
//! „Workspace → Workspace Settings …".

mod audio_page;
mod control_pages;
mod video_page;
use audio_page::*;
use control_pages::*;
pub use video_page::*;

use serde::{Deserialize, Serialize};

use super::app::ShowApp;
use super::app::{AudioDeviceList, OutputMode};
use super::icons::{self, Icon};
use super::theme;
use crate::core::ChannelOutput;
use crate::engine::audio_backend::{default_output_name, output_devices};

/// Seite der Workspace Settings (linke Navigation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SettingsPage {
    /// Show-Name, Show Mode, Audition Mode.
    #[default]
    General,
    /// Audio: Auswahl des Ausgabegeräts.
    Audio,
    /// Video: Stages & Screens (Screen-Editor).
    Video,
    /// Netzwerk: Remote-Konfiguration.
    Network,
    /// MIDI: Status und Noten-Belegung.
    Midi,
    /// DMX: Fernsteuerung vom Lichtpult (Art-Net/sACN-Eingang).
    Dmx,
    /// Timecode: Eingang (LTC/MTC), Generator, Ausgänge (LTC/MTC).
    Timecode,
    /// Key Map: Tastenkürzel.
    KeyMap,
}

impl SettingsPage {
    /// Alle Seiten (Navigations-Reihenfolge).
    pub const ALL: [SettingsPage; 8] = [
        SettingsPage::General,
        SettingsPage::Audio,
        SettingsPage::Video,
        SettingsPage::Network,
        SettingsPage::Midi,
        SettingsPage::Dmx,
        SettingsPage::Timecode,
        SettingsPage::KeyMap,
    ];

    /// Anzeige-Label (Begriffe, Englisch).
    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Audio => "Audio",
            SettingsPage::Video => "Video",
            SettingsPage::Network => "Network",
            SettingsPage::Midi => "MIDI",
            SettingsPage::Dmx => "DMX",
            SettingsPage::Timecode => "Timecode",
            SettingsPage::KeyMap => "Key Map",
        }
    }
}

/// Unterseite von "Video" (Stages, Devices).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoTab {
    /// Video Outputs (Stages): Stages mit Regionen.
    #[default]
    Stages,
    /// Output Devices: erkannte Displays/Blackmagic.
    Devices,
}

/// Mindestbreite des Seiteninhalts rechts der Navigation.
const CONTENT_MIN_WIDTH: f32 = 640.0;

/// Zeichnet das „Workspace Settings"-Fenster (falls in [`ShowApp::ui`]
/// geöffnet). Ruft der Aufrufer jedes Frame (nach den Panels).
pub fn draw(ctx: &egui::Context, app: &mut ShowApp) {
    let mut open = app.ui.workspace_settings_open;
    if !open {
        return;
    }
    // Echtes OS-Fenster (in Headless-Tests: Overlay-Fallback), siehe viewport_window.
    super::viewport_window::draw(
        ctx,
        &super::viewport_window::WindowSpec::new(
            "kuhplay-workspace-settings",
            "Workspace Settings",
            [820.0, 620.0],
            [560.0, 360.0],
        )
        .show_mode_badge(app.show_mode),
        &mut open,
        app,
        |_ctx, ui, app| {
            ui.horizontal_top(|ui| {
                // Linke Navigation (Seitenliste, docs/UI.md §5.7).
                ui.vertical(|ui| {
                    ui.set_width(136.0);
                    for page in SettingsPage::ALL {
                        let selected = app.ui.workspace_settings_page == page;
                        if theme::nav_row(ui, selected, page.label()).clicked() {
                            app.ui.workspace_settings_page = page;
                        }
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_min_width(CONTENT_MIN_WIDTH);
                    match app.ui.workspace_settings_page {
                        // „Video → Stages/Screens" (Screen-Editor).
                        SettingsPage::Video => {
                            draw_output_mode(ui, app);
                            theme::tab_bar(
                                ui,
                                &mut app.ui.video_tab,
                                &[
                                    (VideoTab::Stages, "Video Outputs (Stages)".to_string()),
                                    (VideoTab::Devices, "Output Devices".to_string()),
                                ],
                            );
                            match app.ui.video_tab {
                                VideoTab::Stages => draw_stages_table(ui, app),
                                VideoTab::Devices => draw_devices_page(ui, app),
                            }
                        }
                        SettingsPage::General => draw_general(ui, app),
                        SettingsPage::Audio => draw_audio(ui, app),
                        SettingsPage::Network => draw_network(ui, app),
                        SettingsPage::Midi => draw_midi(ui, app),
                        SettingsPage::Timecode => {
                            egui::ScrollArea::vertical().show(ui, |ui| draw_timecode(ui, app));
                        }
                        SettingsPage::Dmx => {
                            egui::ScrollArea::vertical().show(ui, |ui| draw_dmx(ui, app));
                        }
                        SettingsPage::KeyMap => {
                            egui::ScrollArea::vertical().show(ui, super::shortcuts::draw_table);
                        }
                    }
                });
            });
        },
    );
    app.ui.workspace_settings_open = open;
}

/// Seite „General": Show-Name, Show Mode, Audition Mode.
fn draw_general(ui: &mut egui::Ui, app: &mut ShowApp) {
    theme::form_grid("settings_general").show(ui, |ui| {
        theme::field_label(ui, "Show Name");
        let r = ui.text_edit_singleline(&mut app.show_name);
        app.text_field_ids.insert(r.id);
        ui.end_row();

        theme::field_label(ui, "Panic Fade");
        let mut seconds = app.panic_duration.as_secs_f32();
        if ui
            .add(
                egui::DragValue::new(&mut seconds)
                    .speed(0.05)
                    .range(0.0..=30.0)
                    .suffix(" s"),
            )
            .on_hover_text("Esc fades out over this time and stops. Esc twice stops at once.")
            .changed()
        {
            app.panic_duration = std::time::Duration::from_secs_f32(seconds);
        }
        ui.end_row();

        theme::field_label(ui, "Show Mode");
        let mut show_mode = app.show_mode;
        if ui.checkbox(&mut show_mode, "Editing disabled").changed() {
            app.set_show_mode(show_mode);
        }
        ui.end_row();

        theme::field_label(ui, "Audition Mode");
        let mut audition = app.audition_mode;
        if ui
            .checkbox(&mut audition, "Video cues play without a stage target")
            .changed()
        {
            app.set_audition_mode(audition);
        }
        ui.end_row();
    });

    draw_workspace_templates(ui, app);
}

/// Abschnitt „Workspace Templates": aktuelles Layout als benannte
/// Vorlage speichern, wieder anwenden oder löschen. Persistenz über eigenen
/// Storage-Key (siehe [`super::state::UI_TEMPLATES_STORAGE_KEY`]).
fn draw_workspace_templates(ui: &mut egui::Ui, app: &mut ShowApp) {
    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    ui.horizontal(|ui| {
        ui.add_space(theme::size::SPACE_SMALL);
        theme::section_label(ui, "Workspace Templates");
    });
    ui.add_space(theme::size::SPACE_SMALL);

    if app.workspace_templates.is_empty() {
        ui.label(egui::RichText::new("No templates saved yet").color(theme::palette::TEXT_FAINT));
    }
    let mut apply = None;
    let mut delete = None;
    for (index, template) in app.workspace_templates.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(theme::size::SPACE_SMALL);
            ui.label(&template.name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Delete").clicked() {
                    delete = Some(index);
                }
                if ui
                    .small_button("Apply")
                    .on_hover_text("Restore this workspace layout")
                    .clicked()
                {
                    apply = Some(index);
                }
            });
        });
    }
    if let Some(index) = apply {
        app.apply_workspace_template(index);
    }
    if let Some(index) = delete {
        app.delete_workspace_template(index);
    }

    // Neues Template aus dem aktuellen Layout speichern.
    ui.horizontal(|ui| {
        ui.add_space(theme::size::SPACE_SMALL);
        let r = ui.add(
            egui::TextEdit::singleline(&mut app.template_name_buffer)
                .desired_width(220.0)
                .hint_text("Template name"),
        );
        app.text_field_ids.insert(r.id);
        if ui
            .button("Save current layout")
            .on_hover_text("Save the current workspace layout as a template")
            .clicked()
            && !app.template_name_buffer.trim().is_empty()
        {
            let name = app.template_name_buffer.trim().to_string();
            app.save_workspace_template(name);
            app.template_name_buffer.clear();
        }
    });
}

/// Hinweis unter einer Anzeige-Seite: woher die Werte kommen.
fn config_hint(ui: &mut egui::Ui, text: &str) {
    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    ui.label(egui::RichText::new(text).color(theme::palette::TEXT_DIM));
}

// ---------------------------------------------------------------------
// Video: Video Outputs (Stages) / Output Devices
// ---------------------------------------------------------------------

#[cfg(test)]
mod block_m_tests;
