//! Seiten Netzwerk, MIDI, Timecode, DMX, Ausgabe-Modus und Web-PIN.

use super::*;

/// Seite „Network": Remote-Konfiguration (nur Anzeige).
pub(super) fn draw_network(ui: &mut egui::Ui, app: &mut ShowApp) {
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
pub(super) fn draw_midi(ui: &mut egui::Ui, app: &ShowApp) {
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
pub(super) fn draw_timecode(ui: &mut egui::Ui, app: &mut ShowApp) {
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
pub(super) fn draw_dmx(ui: &mut egui::Ui, app: &mut ShowApp) {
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

/// Auswahl der Video-Ausgabe über dem Screen-Editor.
pub(super) fn draw_output_mode(ui: &mut egui::Ui, app: &mut ShowApp) {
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
pub(super) fn draw_web_pin(ui: &mut egui::Ui, app: &mut ShowApp) {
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
