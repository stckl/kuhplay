//! Seite Audio: Ausgabegerät und Kanal-Patch.

use super::*;

/// Seite „Audio": Auswahl des Ausgabegeräts.
pub(super) fn draw_audio(ui: &mut egui::Ui, app: &mut ShowApp) {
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
pub(super) fn draw_channel_patch(
    ui: &mut egui::Ui,
    app: &mut ShowApp,
    device_channels: Option<u16>,
) {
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
