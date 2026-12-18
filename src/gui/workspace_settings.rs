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

/// Seite „Audio": Auswahl des Ausgabegeräts.
fn draw_audio(ui: &mut egui::Ui, app: &mut ShowApp) {
    let current = app.audio_output().map(str::to_string);
    // Einmal beim Öffnen statt jedes Frame: Die Abfrage ist dafür zu teuer.
    let list = app.audio_devices.get_or_insert_with(|| AudioDeviceList {
        devices: output_devices(),
        default_name: default_output_name(),
    });
    let default_label = match &list.default_name {
        Some(name) => format!("System Default ({name})"),
        None => "System Default".to_string(),
    };
    let names: Vec<String> = list.devices.iter().map(|d| d.name.clone()).collect();
    let device_infos = list.devices.clone();
    let list_default = list.default_name.clone();
    let shown = current
        .as_deref()
        .or(list.default_name.as_deref())
        .and_then(|name| list.devices.iter().find(|d| d.name == name))
        .map(|d| format!("{} channels, {} Hz", d.channels, d.sample_rate));
    let current_label = match &current {
        None => default_label.clone(),
        Some(name) if names.contains(name) => name.clone(),
        Some(name) => format!("{name} (not connected)"),
    };

    let running = app.carts.running_count() > 0;
    let _editable = !app.show_mode && !running;
    let mut refresh = false;
    theme::form_grid("settings_audio").show(ui, |ui| {
        theme::field_label(ui, "Output");
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(current_label.as_str()).weak())
                .on_hover_text(
                    "Primary audio device (system default). Channel-to-device routing is done \
                     in the patch matrix below.",
                );
            refresh = icons::button(
                ui,
                Icon::ArrowClockwise,
                theme::palette::TEXT,
                egui::vec2(22.0, 22.0),
                true,
            )
            .on_hover_text("Refresh devices (e.g. after connecting an interface)")
            .clicked();
        });
        ui.end_row();

        theme::field_label(ui, "Format");
        ui.label(shown.unwrap_or_else(|| "Unknown".to_string()));
        ui.end_row();
    });
    let device_channels = current
        .as_deref()
        .or(list_default.as_deref())
        .and_then(|name| device_infos.iter().find(|d| d.name == name))
        .map(|d| d.channels);
    if refresh {
        app.audio_devices = None;
    }
    if running {
        config_hint(ui, "Stop all cues to change the device.");
    } else if app.show_mode {
        config_hint(ui, "Leave Show Mode to change the device.");
    }
    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    theme::section_label(ui, "Channels");
    draw_channel_patch(ui, app, device_channels);
    config_hint(
        ui,
        "Device, channel names and outputs are saved with the show.",
    );
}

/// Patch-Matrix: Zeilen = die 16 KuhPlay-Kanäle (Name editierbar), Spalten =
/// (Ausgabegerät, Ausgang). Checkbox = Kanal ist auf dieses Ziel gepatcht; ein
/// Kanal kann auf mehrere Ausgänge und mehrere Geräte gleichzeitig gehen.
/// Wirkt sofort (wird live an die Engine gemeldet).
fn draw_channel_patch(ui: &mut egui::Ui, app: &mut ShowApp, device_channels: Option<u16>) {
    // Geräteliste wie auf der Audio-Seite (einmalig laden).
    let list = app.audio_devices.get_or_insert_with(|| AudioDeviceList {
        devices: output_devices(),
        default_name: default_output_name(),
    });
    // Spalten: (Gerät, Ausgang 1-basiert). Pro Gerät max. 16 (u16-Bitmaske).
    let default_channels = list
        .default_name
        .as_deref()
        .and_then(|name| list.devices.iter().find(|d| d.name == name))
        .map(|d| d.channels)
        .or(device_channels)
        .unwrap_or(16)
        .clamp(1, 16);
    let mut columns: Vec<(Option<String>, u8)> =
        (1..=default_channels as u8).map(|o| (None, o)).collect();
    for device in &list.devices {
        let count = device.channels.clamp(1, 16);
        for output in 1..=count as u8 {
            columns.push((Some(device.name.clone()), output));
        }
    }
    let known: Vec<Option<String>> = std::iter::once(None)
        .chain(list.devices.iter().map(|d| Some(d.name.clone())))
        .collect();

    let mut patch = app.audio_patch.clone();
    let mut changed = false;
    // Block M: Spaltenbreite hängt nicht vom Gerätenamen ab. Pro Gerätegruppe
    // eine feste Breite (Checkbox-Spalten à ~26 px); der Gerätename wird auf
    // diese Breite gekürzt („…“, voller Name im Tooltip) und steht über der
    // Gruppe; dazwischen Trenner.
    const CELL_W: f32 = 26.0;
    let groups: Vec<(Option<String>, usize)> = {
        let mut g: Vec<(Option<String>, usize)> = Vec::new();
        for (device, _) in &columns {
            match g.last_mut() {
                Some((d, n)) if *d == *device => *n += 1,
                _ => g.push((device.clone(), 1)),
            }
        }
        g
    };
    let group_width = |device: &Option<String>| -> f32 {
        groups
            .iter()
            .find(|(d, _)| d == device)
            .map(|(_, n)| *n as f32 * CELL_W)
            .unwrap_or(CELL_W)
    };
    let short_name = |device: &Option<String>| -> String {
        let full = match device {
            None => "System Default".to_string(),
            Some(n) => n.clone(),
        };
        // auf Gruppenbreite kürzen (ca. 7 px pro Zeichen)
        let max_chars = (group_width(device) / 7.0) as usize;
        if full.chars().count() > max_chars && max_chars > 2 {
            let mut t: String = full.chars().take(max_chars.saturating_sub(1)).collect();
            t.push('…');
            t
        } else {
            full
        }
    };
    ui.add_enabled_ui(!app.show_mode, |ui| {
        egui::ScrollArea::both()
            .max_height(ui.available_height() - 40.0)
            .show(ui, |ui| {
                // Spalten: 1 Kanal + eine pro (Gerät, Ausgang) + Trenner nach jeder Gerätegruppe.
                let n_sep = groups.len().saturating_sub(1);
                egui::Grid::new("settings_audio_patch_matrix")
                    .num_columns(columns.len() + 1 + n_sep)
                    .spacing(egui::vec2(4.0, 3.0))
                    .striped(true)
                    .show(ui, |ui| {
                        // Index der Gruppe, zu der Spalte i gehört, und ob Trenner folgt.
                        let group_of = |i: usize| -> Option<usize> {
                            let mut acc = 0usize;
                            for (gi, (_, n)) in groups.iter().enumerate() {
                                if i < acc + n {
                                    return Some(gi);
                                }
                                acc += n;
                            }
                            None
                        };
                        let sep_after = |i: usize| -> bool {
                            group_of(i)
                                .map(|gi| {
                                    gi + 1 < groups.len() && {
                                        let mut acc = 0usize;
                                        for (_, n) in &groups {
                                            acc += n;
                                            if acc == i + 1 {
                                                return true;
                                            }
                                        }
                                        false
                                    }
                                })
                                .unwrap_or(false)
                        };
                        // Kopfzeile 1: Gerätename über erster Spalte der Gruppe (zentriert-ish).
                        ui.label(egui::RichText::new("Channel").strong());
                        let mut prev_group: Option<usize> = None;
                        for (i, (device, _)) in columns.iter().enumerate() {
                            let gi = group_of(i).unwrap_or(0);
                            if prev_group != Some(gi) {
                                let full = match device {
                                    None => "System Default".to_string(),
                                    Some(n) => n.clone(),
                                };
                                let short = short_name(device);
                                let truncated = full != short;
                                let resp = ui.label(egui::RichText::new(short).strong());
                                if truncated {
                                    resp.on_hover_text(full);
                                }
                                prev_group = Some(gi);
                            } else {
                                ui.label("");
                            }
                            if sep_after(i) {
                                ui.add(egui::Separator::default().vertical());
                            }
                        }
                        ui.end_row();
                        // Kopfzeile 2: Ausgangsnummern.
                        ui.label(egui::RichText::new("Out").small());
                        for (i, (_, output)) in columns.iter().enumerate() {
                            ui.label(
                                egui::RichText::new(output.to_string())
                                    .size(theme::size::LABEL_TEXT)
                                    .color(theme::palette::TEXT_DIM),
                            );
                            if sep_after(i) {
                                ui.label("");
                            }
                        }
                        ui.end_row();
                        // Eine Zeile pro KuhPlay-Kanal.
                        for (i, channel) in patch.channels.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("Ch {}", i + 1)).strong());
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut channel.name)
                                        .desired_width(120.0),
                                );
                                app.text_field_ids.insert(r.id);
                            });
                            for (di, (device, output)) in columns.iter().enumerate() {
                                let mut checked = channel
                                    .outputs
                                    .iter()
                                    .any(|o| o.device == *device && o.output == *output);
                                let cb = egui::Checkbox::new(&mut checked, "");
                                if ui.add(cb).changed() {
                                    if checked {
                                        channel.outputs.push(ChannelOutput {
                                            device: device.clone(),
                                            output: *output,
                                        });
                                    } else {
                                        channel.outputs.retain(|o| {
                                            !(o.device == *device && o.output == *output)
                                        });
                                    }
                                    changed = true;
                                }
                                if sep_after(di) {
                                    ui.add(egui::Separator::default().vertical());
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
    });
    // Zuordnungen auf nicht verbundene Geräte bleiben erhalten (Show-Datei).
    let missing = patch
        .channels
        .iter()
        .flat_map(|c| c.outputs.iter())
        .filter(|o| o.output > 0 && !known.contains(&o.device))
        .count();
    if missing > 0 {
        config_hint(
            ui,
            &format!("{missing} assignment(s) target a device that is not connected."),
        );
    }
    if changed {
        app.set_audio_patch(patch);
    }
}

/// Seite „Network": Remote-Konfiguration (nur Anzeige).
fn draw_network(ui: &mut egui::Ui, app: &mut ShowApp) {
    let config = &app.remote_config;
    let enabled = |on: bool, value: String| if on { value } else { "Off".to_string() };
    let osc_out = match &config.osc_out {
        Some((host, port)) => format!("{host}:{port}"),
        None => "Off".to_string(),
    };
    let rows = [
        (
            "Web Remote",
            enabled(config.web_enabled, format!("Port {}", config.web_port)),
        ),
        (
            "Companion",
            enabled(
                config.companion_enabled,
                format!("Port {}", config.companion_port),
            ),
        ),
        (
            "OSC In",
            enabled(config.osc_enabled, format!("Port {}", config.osc_port)),
        ),
        ("OSC Out", enabled(config.osc_enabled, osc_out)),
        (
            "OSC Prefix",
            enabled(config.osc_enabled, config.osc_prefix.clone()),
        ),
    ];
    theme::form_grid("settings_network").show(ui, |ui| {
        for (label, value) in rows {
            theme::field_label(ui, label);
            ui.label(value);
            ui.end_row();
        }
    });
    config_hint(
        ui,
        "Set at startup via KUHPLAY_REMOTE_* and KUHPLAY_OSC_* environment variables.",
    );
    draw_web_pin(ui, app);
}

/// Seite „MIDI": Verbindungsstatus und Noten-Belegung (nur Anzeige).
fn draw_midi(ui: &mut egui::Ui, app: &ShowApp) {
    let config = &app.remote_config;
    let status = if !config.midi_enabled {
        "Off"
    } else if app.midi_starting() {
        "Connecting…"
    } else if app.midi_connected() {
        "Connected"
    } else if app.midi_init_failed() {
        "Unavailable, restart KuhPlay to retry"
    } else {
        "No device connected"
    };
    let map = config.midi_map;
    theme::form_grid("settings_midi").show(ui, |ui| {
        theme::field_label(ui, "Input");
        ui.label(status);
        ui.end_row();
        theme::field_label(ui, "Device Filter");
        ui.label(config.midi_device.as_deref().unwrap_or("First device"));
        ui.end_row();
        for (label, note) in [
            ("Go", map.go),
            ("Panic", map.panic),
            ("Pause", map.pause),
            ("Resume", map.resume),
            ("Reset", map.reset),
        ] {
            theme::field_label(ui, label);
            ui.label(format!("Note {note}"));
            ui.end_row();
        }
    });
    config_hint(
        ui,
        "Set at startup via KUHPLAY_MIDI, KUHPLAY_MIDI_DEVICE and KUHPLAY_MIDI_MAP.",
    );
}

/// Timecode-Seite: Eingang, Generator (mit Bedienung) und Ausgänge.
fn draw_timecode(ui: &mut egui::Ui, app: &mut ShowApp) {
    use crate::core::{Fps, Timecode, TimecodeGenAction, TimecodeInput};
    use crate::engine::timecode_hw::{audio_input_names, midi_port_names};
    let mut cfg = app.timecode.clone();
    // Gerätelisten nur bei Bedarf (ein Rescan kostet einige ms).
    let id = egui::Id::new("tc_device_lists");
    let refresh = ui.ctx().data(|d| d.get_temp::<bool>(id).is_none());
    if refresh {
        ui.ctx().data_mut(|d| d.insert_temp(id, true));
        let lists = (
            audio_input_names(),
            crate::engine::audio_backend::output_devices()
                .into_iter()
                .map(|d| d.name)
                .collect::<Vec<_>>(),
            midi_port_names(false),
            midi_port_names(true),
        );
        ui.ctx()
            .data_mut(|d| d.insert_temp(id.with("lists"), lists));
    }
    let (audio_in, audio_out, midi_in, midi_out): (
        Vec<String>,
        Vec<String>,
        Vec<String>,
        Vec<String>,
    ) = ui
        .ctx()
        .data(|d| d.get_temp(id.with("lists")))
        .unwrap_or_default();
    fn device_combo(
        ui: &mut egui::Ui,
        salt: &str,
        value: &mut Option<String>,
        names: &[String],
        none: &str,
    ) {
        egui::ComboBox::from_id_salt(salt)
            .selected_text(value.clone().unwrap_or_else(|| none.to_string()))
            .width(260.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(value, None, none);
                for name in names {
                    ui.selectable_value(value, Some(name.clone()), name);
                }
            });
    }
    fn tc_field(ui: &mut egui::Ui, salt: &str, tc: &mut Timecode, fps: Fps) {
        let id = ui.make_persistent_id(salt);
        let mut text = ui
            .ctx()
            .data(|d| d.get_temp::<String>(id))
            .unwrap_or_else(|| tc.to_string());
        let response = ui.add(
            egui::TextEdit::singleline(&mut text)
                .desired_width(110.0)
                .font(egui::TextStyle::Monospace),
        );
        if response.changed() {
            ui.ctx().data_mut(|d| d.insert_temp(id, text.clone()));
        }
        if response.lost_focus() {
            if let Some(parsed) = Timecode::parse_hmsf(&text, fps) {
                *tc = parsed;
            }
            ui.ctx().data_mut(|d| d.remove::<String>(id));
        }
    }

    theme::section_label(ui, "Input");
    theme::form_grid("settings_tc_in").show(ui, |ui| {
        theme::field_label(ui, "Source");
        ui.horizontal(|ui| {
            for input in TimecodeInput::ALL {
                ui.selectable_value(&mut cfg.input, input, input.label());
            }
        });
        ui.end_row();
        match cfg.input {
            TimecodeInput::Ltc => {
                theme::field_label(ui, "Audio Input");
                device_combo(
                    ui,
                    "tc_ltc_in",
                    &mut cfg.ltc_in_device,
                    &audio_in,
                    "System default",
                );
                ui.end_row();
                theme::field_label(ui, "Channel");
                ui.add(egui::DragValue::new(&mut cfg.ltc_in_channel).range(1..=64));
                ui.end_row();
            }
            TimecodeInput::Mtc => {
                theme::field_label(ui, "MIDI Input");
                device_combo(
                    ui,
                    "tc_mtc_in",
                    &mut cfg.mtc_in_device,
                    &midi_in,
                    "First port",
                );
                ui.end_row();
            }
            TimecodeInput::Off => {}
        }
        if cfg.input != TimecodeInput::Off {
            theme::field_label(ui, "Frame Rate");
            egui::ComboBox::from_id_salt("tc_input_fps")
                .selected_text(cfg.input_fps.map_or("Auto (detect)", |f| f.label()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut cfg.input_fps, None, "Auto (detect)")
                        .on_hover_text("24/25/30 and drop frame are signalled; 23.976 and 29.97 are told apart by measuring the speed (about 1 s)");
                    for fps in Fps::ALL {
                        ui.selectable_value(&mut cfg.input_fps, Some(fps), fps.label());
                    }
                });
            ui.end_row();
        }
        theme::field_label(ui, "Status");
        match app.incoming_timecode() {
            Some((tc, source, age)) => {
                let live = age < std::time::Duration::from_millis(500);
                ui.label(
                    egui::RichText::new(format!(
                        "{tc}  {}  {}",
                        source.map_or("", |s| s.label()),
                        if live { "running" } else { "stopped" }
                    ))
                    .monospace()
                    .color(if live {
                        theme::palette::PLAYING
                    } else {
                        theme::palette::TEXT_DIM
                    }),
                );
            }
            None => {
                ui.label(
                    egui::RichText::new("no timecode received").color(theme::palette::TEXT_DIM),
                );
            }
        }
        ui.end_row();
    });
    ui.label(
        egui::RichText::new(
            "OSC /kuhplay/timecode always works. Cues started by a timecode trigger chase it: \
             media jump to the matching position, fades run only the remaining time, \
             and jumping back re-arms later timecode cues.",
        )
        .color(theme::palette::TEXT_DIM),
    );

    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    theme::section_label(ui, "Generator");
    let (gen_tc, running) = app.generator_timecode();
    let mut action = None;
    theme::form_grid("settings_tc_gen").show(ui, |ui| {
        theme::field_label(ui, "Timecode");
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(gen_tc.to_string())
                    .monospace()
                    .size(18.0)
                    .color(if running {
                        theme::palette::ACCENT
                    } else {
                        theme::palette::TEXT
                    }),
            );
            if ui.button(if running { "Stop" } else { "Start" }).clicked() {
                action = Some(if running {
                    TimecodeGenAction::Stop
                } else {
                    TimecodeGenAction::Start
                });
            }
            if ui
                .button("Reset")
                .on_hover_text("Back to the start value and stop")
                .clicked()
            {
                action = Some(TimecodeGenAction::Reset);
            }
        });
        ui.end_row();
        theme::field_label(ui, "Frame Rate");
        ui.horizontal(|ui| {
            for fps in Fps::ALL {
                ui.selectable_value(&mut cfg.gen_fps, fps, fps.label());
            }
        });
        ui.end_row();
        theme::field_label(ui, "Start Value");
        let fps = cfg.gen_fps;
        tc_field(ui, "tc_gen_start", &mut cfg.gen_start, fps);
        ui.end_row();
        theme::field_label(ui, "Follow Generator");
        ui.checkbox(
            &mut cfg.follow_generator,
            "Cues follow the generator when no external timecode comes in",
        );
        ui.end_row();
    });
    if let Some(action) = action {
        app.timecode_action(action);
    }

    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    theme::section_label(ui, "Outputs");
    theme::form_grid("settings_tc_out").show(ui, |ui| {
        theme::field_label(ui, "LTC Out");
        ui.checkbox(&mut cfg.ltc_out, "Send LTC on an audio output");
        ui.end_row();
        if cfg.ltc_out {
            theme::field_label(ui, "Audio Output");
            device_combo(
                ui,
                "tc_ltc_out",
                &mut cfg.ltc_out_device,
                &audio_out,
                "System default",
            );
            ui.end_row();
            theme::field_label(ui, "Channel");
            ui.add(egui::DragValue::new(&mut cfg.ltc_out_channel).range(1..=64));
            ui.end_row();
            theme::field_label(ui, "Level");
            ui.add(egui::Slider::new(&mut cfg.ltc_out_level_db, -40.0..=0.0).suffix(" dBFS"));
            ui.end_row();
        }
        theme::field_label(ui, "MTC Out");
        ui.checkbox(&mut cfg.mtc_out, "Send MIDI Time Code");
        ui.end_row();
        if cfg.mtc_out {
            theme::field_label(ui, "MIDI Output");
            device_combo(
                ui,
                "tc_mtc_out",
                &mut cfg.mtc_out_device,
                &midi_out,
                "First port",
            );
            ui.end_row();
        }
    });
    if ui.small_button("Rescan devices").clicked() {
        ui.ctx().data_mut(|d| d.remove::<bool>(id));
    }
    for err in app.timecode_errors() {
        ui.label(egui::RichText::new(err).color(theme::palette::ERROR));
    }
    ui.label(
        egui::RichText::new("Control the generator from the cue list with Control cues: Timecode Start / Stop / Set / Reset.")
            .color(theme::palette::TEXT_DIM),
    );
    if cfg != app.timecode {
        app.set_timecode_config(cfg);
    }
}

/// DMX-Fernsteuerung: Eingang, Adresse, Status und Kanalbelegung mit
/// Live-Werten (für den Patch am Lichtpult).
fn draw_dmx(ui: &mut egui::Ui, app: &mut ShowApp) {
    use crate::core::dmx_remote::DMX_CONTROL_CHANNELS;
    use crate::core::DmxProtocol;
    let mut cfg = app.dmx_remote.clone();
    theme::form_grid("settings_dmx").show(ui, |ui| {
        theme::field_label(ui, "DMX Remote");
        ui.checkbox(&mut cfg.enabled, "Control KuhPlay from a lighting console");
        ui.end_row();

        theme::field_label(ui, "Protocol");
        ui.horizontal(|ui| {
            for protocol in DmxProtocol::ALL {
                ui.selectable_value(&mut cfg.protocol, protocol, protocol.label());
            }
        });
        ui.end_row();

        theme::field_label(ui, "Universe");
        let range = cfg.protocol.universe_range();
        ui.add(egui::DragValue::new(&mut cfg.universe).range(range))
            .on_hover_text("Art-Net: port address (0 = 0:0:0). sACN: universe 1–63999.");
        ui.end_row();

        theme::field_label(ui, "Start Address");
        ui.add(egui::DragValue::new(&mut cfg.address).range(1..=512));
        ui.end_row();

        theme::field_label(ui, "Row Buttons");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut cfg.rows).range(0..=496));
            ui.label(
                egui::RichText::new(format!(
                    "uses channels {}–{} ({} ch)",
                    cfg.address,
                    cfg.address + cfg.footprint().saturating_sub(1),
                    cfg.footprint()
                ))
                .color(theme::palette::TEXT_DIM),
            );
        });
        ui.end_row();

        theme::field_label(ui, "Status");
        let status = if !cfg.enabled {
            egui::RichText::new("Off").color(theme::palette::TEXT_DIM)
        } else if let Some((err, _)) = &app.dmx_error {
            egui::RichText::new(format!("Error: {err}")).color(theme::palette::ERROR)
        } else {
            match app.dmx_last_packet {
                Some((source, at)) => egui::RichText::new(format!(
                    "Receiving from {} ({:.1} s ago)",
                    source.ip(),
                    at.elapsed().as_secs_f32()
                )),
                None => {
                    egui::RichText::new("Listening – no data yet").color(theme::palette::TEXT_DIM)
                }
            }
        };
        ui.label(status);
        ui.end_row();
    });
    cfg.sanitize();
    if cfg != app.dmx_remote {
        app.dmx_remote = cfg.clone();
    }
    if cfg.usable_rows() < cfg.rows {
        ui.label(
            egui::RichText::new(format!(
                "Only {} row buttons fit into the universe from this address.",
                cfg.usable_rows()
            ))
            .color(theme::palette::ACCENT),
        );
    }

    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    theme::section_label(ui, "Channels");
    ui.label(
        egui::RichText::new(
            "Buttons fire above 50 % and re-arm below 25 %. The first packet never fires.",
        )
        .color(theme::palette::TEXT_DIM),
    );
    let values = app.dmx_mapper.values().to_vec();
    let value = |offset: usize| values.get(offset).copied();
    let fmt = |v: Option<u8>| v.map_or("–".to_string(), |v| format!("{v}"));
    const CONTROL: [&str; 11] = [
        "GO",
        "Panic (2× = hard stop)",
        "Hard Stop",
        "Pause All",
        "Resume All",
        "Reset All",
        "Playhead Up",
        "Playhead Down",
        "Reset Jump Counters",
        "Playhead to Row (16 bit, coarse)",
        "Playhead to Row (fine)",
    ];
    let cues: Vec<String> = app
        .carts
        .active()
        .cues()
        .iter()
        .map(|c| format!("Q {}  {}", c.number, c.name))
        .collect();
    theme::form_grid("settings_dmx_channels").show(ui, |ui| {
        for (offset, label) in CONTROL.iter().enumerate() {
            ui.label(format!("{}", cfg.address as usize + offset));
            ui.label(*label);
            ui.label(fmt(value(offset)));
            ui.end_row();
        }
        let first = DMX_CONTROL_CHANNELS as usize;
        for row in 0..cfg.usable_rows() as usize {
            ui.label(format!("{}", cfg.address as usize + first + row));
            let target = cues.get(row).map_or("(no cue)".to_string(), Clone::clone);
            ui.label(format!("GO Row {}  →  {target}", row + 1));
            ui.label(fmt(value(first + row)));
            ui.end_row();
        }
    });
}

/// Hinweis unter einer Anzeige-Seite: woher die Werte kommen.
fn config_hint(ui: &mut egui::Ui, text: &str) {
    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    ui.label(egui::RichText::new(text).color(theme::palette::TEXT_DIM));
}

/// Auswahl der Video-Ausgabe über dem Screen-Editor.
fn draw_output_mode(ui: &mut egui::Ui, app: &mut ShowApp) {
    theme::form_grid("settings_output_mode").show(ui, |ui| {
        theme::field_label(ui, "Output");
        ui.horizontal(|ui| {
            for (mode, label, hover) in [
                (OutputMode::Off, "Off", "No automatic output"),
                (
                    OutputMode::Preview,
                    "Preview Windows",
                    "One window per stage, also reopens closed previews",
                ),
                (
                    OutputMode::Displays,
                    "Displays",
                    "Fullscreen on the assigned displays",
                ),
            ] {
                if ui
                    .selectable_label(app.output_mode == mode, label)
                    .on_hover_text(hover)
                    .clicked()
                {
                    app.set_output_mode(mode);
                }
            }
        });
        ui.end_row();
    });
    ui.label(
        egui::RichText::new("Displays are arranged in the macOS System Settings (Displays).")
            .color(theme::palette::TEXT_DIM),
    );
    ui.add_space(theme::size::SPACE_MEDIUM);
}

/// PIN der Web-Remote: anzeigen, ändern, neu würfeln.
fn draw_web_pin(ui: &mut egui::Ui, app: &mut ShowApp) {
    // Block U4: Auto-Update-Check beim Start (abschaltbar für Offline-Shows).
    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    theme::section_label(ui, "Updates");
    ui.checkbox(
        &mut app.ui.auto_check_updates,
        "Automatisch beim Start nach Updates suchen (GitHub Releases, signiert)",
    );
    if ui.button("Jetzt auf Updates prüfen…").clicked() {
        app.start_update_check();
        app.ui.update_dialog_open = true;
    }
    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    use crate::remote::web::{generate_pin, valid_pin};
    ui.add_space(theme::size::SPACE_MEDIUM_LARGE);
    theme::section_label(ui, "Web Remote Access");
    let Some(pin) = app.web_pin() else {
        config_hint(ui, "No PIN: anyone on the network can edit this show.");
        return;
    };
    let edit_id = ui.id().with("web_pin_edit");
    let mut text = ui
        .ctx()
        .data_mut(|d| d.get_temp::<String>(edit_id))
        .unwrap_or_else(|| pin.clone());
    let mut new_pin = None;
    theme::form_grid("settings_web_pin").show(ui, |ui| {
        theme::field_label(ui, "PIN");
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(90.0));
            app.text_field_ids.insert(r.id);
            let changed = text != pin;
            if ui
                .add_enabled(changed && valid_pin(&text), egui::Button::new("Apply"))
                .on_disabled_hover_text("4 to 8 digits")
                .clicked()
            {
                new_pin = Some(text.clone());
            }
            if ui.button("New PIN").clicked() {
                new_pin = Some(generate_pin());
            }
        });
        ui.end_row();
    });
    if let Some(pin) = new_pin {
        text = pin.clone();
        app.set_web_pin(pin);
    }
    ui.ctx().data_mut(|d| d.insert_temp(edit_id, text));
    config_hint(
        ui,
        "Browsers ask for this PIN once. Changing it signs out all browsers. \
         The connection is not encrypted, so use a trusted network.",
    );
}

// ---------------------------------------------------------------------
// Video: Video Outputs (Stages) / Output Devices
// ---------------------------------------------------------------------

/// Reiter „Video Outputs (Stages)“: Tabelle Name, Auflösung, Devices,
/// Edit, Monitor, Löschen + „New Stage“-Menü.
fn draw_stages_table(ui: &mut egui::Ui, app: &mut ShowApp) {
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
fn draw_devices_page(ui: &mut egui::Ui, app: &mut ShowApp) {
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
    super::viewport_window::draw(
        ctx,
        &super::viewport_window::WindowSpec::new(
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

#[cfg(test)]
mod block_m_tests {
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
}
