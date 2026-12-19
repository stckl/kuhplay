//! Remote-Steuerung: Web-Remote, Companion, OSC, DMX, MIDI.

use super::*;

impl ShowApp {
    /// Non-blocking Poll eingehender Remote-Commands (beide Server).
    /// Public für headless Tests der Web-Remote.
    pub fn poll_remote_commands(&mut self) {
        self.poll_midi_start();
        let Some(remote) = &mut self.remote else {
            return;
        };
        let mut commands = Vec::new();
        if let Some(rx) = &mut remote.web_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        if let Some(rx) = &mut remote.companion_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        if let Some(rx) = &mut remote.osc_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        if let Some(rx) = &mut remote.midi_commands {
            while let Ok(cmd) = rx.try_recv() {
                commands.push(cmd);
            }
        }
        for cmd in commands {
            self.handle_remote_command(cmd);
        }
    }

    /// DMX-Fernsteuerung: Empfang passend zur Konfiguration starten/stoppen,
    /// neue Pakete auswerten und die Aktionen ausführen.
    pub fn poll_dmx_remote(&mut self, ctx: &egui::Context) {
        let cfg = &self.dmx_remote;
        let wanted = cfg.enabled.then_some((cfg.protocol, cfg.universe));
        let running = self.dmx_input.as_ref().map(|i| (i.protocol, i.universe));
        let failed = self.dmx_error.as_ref().map(|(_, key)| *key);
        if wanted != running && (wanted.is_none() || wanted != failed) {
            self.dmx_input = None;
            self.dmx_error = None;
            self.dmx_last_packet = None;
            self.dmx_mapper = Default::default();
            if let Some((protocol, universe)) = wanted {
                let repaint = ctx.clone();
                match crate::remote::dmx_in::DmxInput::start(protocol, universe, move || {
                    repaint.request_repaint();
                }) {
                    Ok(input) => self.dmx_input = Some(input),
                    Err(err) => {
                        tracing::error!(%err, "dmx-eingang konnte nicht starten");
                        // Nicht jeden Frame neu versuchen: erst nach einer Änderung.
                        self.dmx_error = Some((err, (protocol, universe)));
                    }
                }
            }
        }
        let Some(input) = &self.dmx_input else {
            return;
        };
        let frames = input.drain();
        let mut actions = Vec::new();
        for frame in frames {
            self.dmx_last_packet = Some((frame.source, Instant::now()));
            actions.extend(self.dmx_mapper.feed(&self.dmx_remote, &frame.data));
        }
        for action in actions {
            self.apply_dmx_action(action);
        }
    }

    /// Führt eine DMX-Aktion aus (öffentlich für Tests).
    pub fn apply_dmx_action(&mut self, action: crate::core::DmxAction) {
        use crate::core::DmxAction as A;
        tracing::debug!(?action, "dmx");
        match action {
            A::Go => self.go_now(),
            A::Panic => {
                self.panic();
                self.broadcast_remote_event(RemoteEvent::Panicked);
            }
            A::HardStop => self.panic_now(),
            A::PauseAll => self.pause_all(),
            A::ResumeAll => self.resume_all(),
            A::ResetAll => self.reset_all(),
            A::PlayheadPrev => {
                let c = self.carts.cursor().saturating_sub(1);
                self.carts.set_cursor(c);
            }
            A::PlayheadNext => self.carts.set_cursor(self.carts.cursor() + 1),
            A::ResetCounters => {
                for index in 0..self.carts.cart_count() {
                    self.carts.cart_mut(index).reset_jump_counters();
                }
            }
            A::SetPlayheadRow(row) => {
                if row < self.carts.active().len() {
                    self.carts.set_cursor(row);
                }
            }
            A::GoRow(row) => self.go_row(row),
        }
        self.remote_dirty = true;
    }

    /// Spielt die Zeile `row` (0-basiert) des aktiven Carts wie ein GO von
    /// dort: Playhead auf die Zeile, GO – die Liste läuft ab dort weiter.
    /// Nicht vorhandene oder disarmed Zeilen tun nichts.
    pub fn go_row(&mut self, row: usize) {
        let armed = self
            .carts
            .active()
            .cues()
            .get(row)
            .is_some_and(|cue| cue.is_armed);
        if !armed {
            tracing::warn!(row, "go row: zeile fehlt oder ist disarmed");
            return;
        }
        self.carts.set_cursor(row);
        self.go_now();
    }

    /// Übernimmt das Ergebnis des MIDI-Starts, sobald der Hintergrund-Thread
    /// fertig ist. Public für headless GUI-Tests.
    pub fn poll_midi_start(&mut self) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        let Some(pending) = &remote.midi_start else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                remote.midi_start = None;
                tracing::warn!("midi start thread beendet ohne Ergebnis");
                return;
            }
        };
        remote.midi_start = None;
        match result {
            Ok((rx, guard)) => {
                remote.midi_commands = Some(rx);
                remote._midi_guard = Some(guard);
            }
            Err(e) => {
                tracing::warn!(%e, "midi input nicht gestartet");
                if matches!(e, crate::remote::midi::MidiError::Init(_)) {
                    remote.midi_init_failed = true;
                    // Vor der Show sichtbar machen: MIDI bliebe sonst unbemerkt aus.
                    self.last_error =
                        Some("MIDI unavailable. Restart KuhPlay to retry.".to_string());
                }
            }
        }
    }

    /// `true`, solange der MIDI-Start im Hintergrund läuft.
    pub fn midi_starting(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.midi_start.is_some())
    }

    /// Verarbeitet ein Remote-Command (Web-Remote / Companion) wie die
    /// entsprechende UI-Aktion.
    pub fn handle_remote_command(&mut self, cmd: RemoteCommand) {
        // Cue-Trigger (MIDI/OSC) feuern auch im Show-Mode – sie editieren nichts.
        match &cmd {
            RemoteCommand::MidiNote { channel, note } => {
                let (channel, note) = (*channel, *note);
                self.fire_matching_triggers(|t| {
                    matches!(t, crate::core::CueTrigger::Midi { channel: c, note: n } if *c == channel && *n == note)
                });
                return;
            }
            RemoteCommand::OscAddress { address } => {
                let address = address.clone();
                self.fire_matching_triggers(
                    |t| matches!(t, crate::core::CueTrigger::Osc(a) if *a == address),
                );
                return;
            }
            _ => {}
        }
        if self.show_mode && cmd.is_edit() {
            self.report_remote_error("Show Mode is active: editing is disabled.".to_string());
            return;
        }
        if let Err(message) = self.apply_remote_command(cmd) {
            self.report_remote_error(message);
        }
        self.remote_dirty = true;
    }

    pub(super) fn report_remote_error(&self, message: String) {
        tracing::warn!(%message, "remote command abgelehnt");
        self.broadcast_remote_event(RemoteEvent::Error { message });
    }

    /// Führt ein Remote-Command aus, wie die entsprechende UI-Aktion.
    pub(super) fn apply_remote_command(&mut self, cmd: RemoteCommand) -> Result<(), String> {
        match cmd {
            // werden oben in handle_remote_command abgefangen
            RemoteCommand::MidiNote { .. } | RemoteCommand::OscAddress { .. } => {}
            RemoteCommand::Go => self.go_now(),
            RemoteCommand::Panic => {
                self.panic();
                self.broadcast_remote_event(RemoteEvent::Panicked);
            }
            RemoteCommand::PauseAll => self.pause_all(),
            RemoteCommand::TimecodeStart => {
                self.timecode_action(crate::core::TimecodeGenAction::Start)
            }
            RemoteCommand::TimecodeStop => {
                self.timecode_action(crate::core::TimecodeGenAction::Stop)
            }
            RemoteCommand::TimecodeReset => {
                self.timecode_action(crate::core::TimecodeGenAction::Reset)
            }
            RemoteCommand::TimecodeSet { value } => {
                match crate::core::Timecode::parse_hmsf(&value, self.timecode.gen_fps) {
                    Some(tc) => self.timecode_action(crate::core::TimecodeGenAction::Set(tc)),
                    None => {
                        self.last_error = Some(format!("Timecode Set: invalid value \"{value}\""))
                    }
                }
            }
            RemoteCommand::ResumeAll => self.resume_all(),
            RemoteCommand::Reset => self.reset_all(),
            RemoteCommand::GoTo { cue } => match self.carts.go_to_number(&cue) {
                Some(outcome) => self.dispatch(outcome.commands),
                None => {
                    tracing::warn!(%cue, "remote go_to: cue nicht gefunden oder nicht triggerbar")
                }
            },
            RemoteCommand::Arm { cue, armed } => {
                if !self.carts.set_armed_by_number(&cue, armed) {
                    tracing::warn!(%cue, "remote arm: cue nicht gefunden");
                }
            }
            RemoteCommand::PauseCue { id } => {
                let commands = self.pause_running(id);
                self.dispatch(commands);
            }
            RemoteCommand::ResumeCue { id } => {
                let commands = self.resume_running(id);
                self.dispatch(commands);
            }
            RemoteCommand::StopCue { id } => {
                let commands = self.stop_running(id);
                self.dispatch(commands);
            }
            RemoteCommand::SetShowMode { enabled } => {
                self.set_show_mode(enabled);
                self.broadcast_remote_event(RemoteEvent::ShowModeChanged { enabled });
            }
            RemoteCommand::GetStatus => {}
            RemoteCommand::ReceiveTimecode { tc } => self.receive_timecode(tc),
            RemoteCommand::NewCue { cue_type } => self.add_cue(cue_type),
            RemoteCommand::UpdateCue { id, changes } => self.remote_update_cue(id, changes)?,
            RemoteCommand::DeleteCue { id } => self.delete_cue_by_id(id),
            RemoteCommand::DuplicateCues { ids } => {
                self.duplicate_cues(&ids);
            }
            RemoteCommand::GroupCues { ids } => {
                self.group_cues(&ids);
            }
            RemoteCommand::MoveCue { id, to } => {
                let list = self.carts.active_mut();
                let from = list
                    .cues()
                    .iter()
                    .position(|cue| cue.id == id)
                    .ok_or("Only top-level cues can be moved.")?;
                list.move_to(from, to);
            }
            // Ohne Route: Test-Grid wie der Footer-Button (alle Stages).
            RemoteCommand::SetTestPattern {
                route: None,
                enabled,
            } => {
                let on = enabled.unwrap_or(!self.ui.test_grid);
                self.set_test_grid(on);
            }
            RemoteCommand::SetTestPattern { route, enabled } => {
                let ids: Vec<Uuid> = self
                    .routes
                    .routes()
                    .iter()
                    .filter(|r| route.as_deref().is_none_or(|name| r.name == name))
                    .map(|r| r.id)
                    .collect();
                if ids.is_empty() {
                    return Err(match route {
                        Some(name) => format!("Output route '{name}' not found."),
                        None => "There are no output routes.".to_string(),
                    });
                }
                let on = enabled.unwrap_or_else(|| {
                    !ids.iter()
                        .all(|id| self.routes.find(*id).is_some_and(|r| r.test_pattern))
                });
                for id in ids {
                    if let Some(r) = self.routes.find_mut(id) {
                        r.test_pattern = on;
                    }
                }
                self.configure_routes();
            }
            RemoteCommand::SetPlayhead { id } => {
                let index = self
                    .carts
                    .active()
                    .cues()
                    .iter()
                    .position(|cue| cue.id == id)
                    .ok_or("The playhead can only be set on top-level cues.")?;
                self.carts.set_cursor(index);
            }
            RemoteCommand::SetActiveCart { index } => {
                self.carts.set_active(index).map_err(|e| e.to_string())?
            }
            RemoteCommand::AddCart { name } => {
                self.carts.add_cart(name);
            }
            RemoteCommand::SetShowName { name } => self.show_name = name,
            RemoteCommand::NewShow => self.new_show(),
            RemoteCommand::SaveShow => {
                let path = self
                    .current_file
                    .clone()
                    .ok_or("This show has no file yet. Use Save As in the app.")?;
                self.save_show(&path);
                if let Some(err) = &self.last_error {
                    return Err(err.clone());
                }
            }
            RemoteCommand::OpenShow { path } => {
                self.load_show(&remote_show_path(&path)?)
                    .map_err(|e| format!("Could not open the show: {e}"))?;
            }
            RemoteCommand::SaveShowAs { path } => {
                self.save_show(&remote_show_path(&path)?);
                if let Some(err) = &self.last_error {
                    return Err(err.clone());
                }
            }
            RemoteCommand::SetPanicDuration { ms } => {
                self.panic_duration = Duration::from_millis(ms.min(30_000));
            }
            RemoteCommand::SetAudition { enabled } => self.set_audition_mode(enabled),
            RemoteCommand::SetAudioOutput { device } => self.set_audio_output(device),
            RemoteCommand::SetAudioPatch { patch } => self.set_audio_patch(*patch), // migriert in set_audio_patch
            RemoteCommand::RefreshAudioDevices => self.audio_devices = None,
            RemoteCommand::SetOutputMode { mode } => self.set_output_mode(match mode.as_str() {
                "off" => OutputMode::Off,
                "preview" => OutputMode::Preview,
                "displays" => OutputMode::Displays,
                other => return Err(format!("Unknown output mode: {other}")),
            }),
            RemoteCommand::AddRoute {
                name,
                width,
                height,
            } => {
                let route = crate::core::OutputRoute::new(name, width, height);
                self.routes.add(route).map_err(|e| e.to_string())?;
                self.configure_routes();
            }
            RemoteCommand::UpdateRoute { id, changes } => {
                let route = self.routes.find(id).ok_or("Route not found.")?;
                let updated: crate::core::OutputRoute = merge_json(route, changes, &["id"])?;
                if let Some(found) = self.routes.find_mut(id) {
                    *found = updated;
                }
                self.configure_routes();
            }
            RemoteCommand::RemoveRoute { id } => {
                self.remove_route(id);
            }
            RemoteCommand::AddStage { name } => {
                self.ensure_stage(&name);
            }
            RemoteCommand::UpdateStage { name, changes } => {
                let stage = self
                    .stages
                    .find(&name)
                    .ok_or_else(|| format!("Stage not found: {name}"))?;
                let updated = merge_json(stage, changes, &["id", "name"])?;
                self.configure_stage(updated);
            }
            RemoteCommand::RemoveStage { name } => {
                if !self.remove_stage(&name) {
                    return Err("Cues still use this stage.".to_string());
                }
            }
            RemoteCommand::RenameStage { old, new } => {
                self.rename_stage(&old, &new);
            }
            RemoteCommand::AddRegion { stage, changes } => {
                let found = self.stages.find(&stage).ok_or("Stage not found.")?;
                let (sw, sh) = (found.geometry.width, found.geometry.height);
                let base = crate::core::Region::new(sw / 4.0, sh / 4.0, sw / 2.0, sh / 2.0);
                let region: crate::core::Region = merge_json(&base, changes, &["id"])?;
                let mut updated = found.clone();
                updated.regions.push(region);
                self.configure_stage(updated);
            }
            RemoteCommand::UpdateRegion {
                stage,
                region,
                changes,
            } => {
                let found = self.stages.find(&stage).ok_or("Stage not found.")?;
                let existing = found
                    .regions
                    .iter()
                    .find(|r| r.id == region)
                    .ok_or("Region not found.")?;
                let updated: crate::core::Region = merge_json(existing, changes, &["id"])?;
                let mut stage_updated = found.clone();
                if let Some(existing) = stage_updated.regions.iter_mut().find(|r| r.id == region) {
                    *existing = updated;
                }
                self.configure_stage(stage_updated);
            }
            RemoteCommand::RemoveRegion { stage, region } => {
                let found = self.stages.find(&stage).ok_or("Stage not found.")?;
                let mut updated = found.clone();
                updated.regions.retain(|r| r.id != region);
                self.configure_stage(updated);
            }
            RemoteCommand::EvalJs { id, script } => {
                self.dispatch(vec![EngineCommand::EvalJs { cue_id: id, script }]);
            }
            RemoteCommand::SendData { cue, data } => {
                fn find<'a>(cues: &'a [Cue], number: &str) -> Option<&'a Cue> {
                    cues.iter().find_map(|c| {
                        (c.number == number)
                            .then_some(c)
                            .or_else(|| find(&c.children, number))
                    })
                }
                let found = find(self.carts.cues(), cue.trim())
                    .ok_or_else(|| format!("Cue {cue} not found in the active cart."))?;
                let target = match found.cue_type {
                    CueType::Html => found.id,
                    CueType::HtmlData => {
                        found.data_target.ok_or("Choose a target HTML cue first.")?
                    }
                    _ => return Err(format!("Cue {cue} is not an HTML or HTML data cue.")),
                };
                self.dispatch(vec![EngineCommand::PushJson {
                    target,
                    payload: data,
                }]);
            }
            RemoteCommand::PushJson { id } => {
                let cue = self.carts.find_cue_any(id).ok_or("Cue not found.")?;
                let target = cue.data_target.ok_or("Choose a target HTML cue first.")?;
                let payload = cue.data_payload().map_err(|e| e.to_string())?;
                self.dispatch(vec![EngineCommand::PushJson { target, payload }]);
            }
        }
        Ok(())
    }

    /// Ändert Felder eines Cues. Laufzeit-Zustand und Identität bleiben.
    pub(super) fn remote_update_cue(
        &mut self,
        id: Uuid,
        changes: serde_json::Value,
    ) -> Result<(), String> {
        const PROTECTED: &[&str] = &[
            "id",
            "status",
            "children",
            "parent_group",
            "group_iterations_done",
            "jump_done",
        ];
        let cue = self.carts.find_cue_any(id).ok_or("Cue not found.")?;
        let updated: Cue = merge_json(cue, changes, PROTECTED)?;
        if let Some(route) = &updated.route {
            route.validate().map_err(|e| e.to_string())?;
        }
        let (volume_changed, playing) = (
            updated.volume != cue.volume,
            cue.status == CueStatus::Playing,
        );
        if let Some(stage) = updated.stage.clone() {
            self.ensure_stage(&stage);
        }
        let volume = updated.volume;
        *self.carts.find_cue_any_mut(id).ok_or("Cue not found.")? = updated;
        if volume_changed && playing {
            self.dispatch(vec![EngineCommand::SetVolume { cue_id: id, volume }]);
        }
        Ok(())
    }

    /// Baut die komplette Show für die Web-Remote.
    pub fn build_remote_workspace(&mut self) -> RemoteWorkspace {
        use crate::core::{
            BlendCurve, ContinueMode, ControlAction, EdgeSide, FadeCurve, FadeParam, Fps,
            GroupMode, ScreenRotation, TestPatternKind,
        };
        use crate::engine::audio_backend::{default_output_name, output_devices};
        use crate::remote::{RemoteAudioDevice, RemoteDevice, RemoteOption, RemoteShortcut};
        fn options<T: serde::Serialize + Copy>(
            items: &[T],
            label: impl Fn(T) -> String,
        ) -> Vec<RemoteOption> {
            items
                .iter()
                .map(|item| RemoteOption {
                    value: serde_json::to_value(item).unwrap_or_default(),
                    label: label(*item),
                })
                .collect()
        }
        let list = self.audio_devices.get_or_insert_with(|| AudioDeviceList {
            devices: output_devices(),
            default_name: default_output_name(),
        });
        let audio_devices = list
            .devices
            .iter()
            .map(|d| RemoteAudioDevice {
                name: d.name.clone(),
                channels: d.channels,
                sample_rate: d.sample_rate,
            })
            .collect();
        let default_audio_device = list.default_name.clone();
        let cues: Vec<Cue> = self.carts.active().cues().to_vec();
        let mut problems = HashMap::new();
        for cue in cues.iter().chain(cues.iter().flat_map(|c| &c.children)) {
            let found = self.problems_of(cue);
            if !found.is_empty() {
                problems.insert(cue.id, found);
            }
        }
        let on_off = |on: bool, value: String| if on { value } else { "Off".to_string() };
        let config = &self.remote_config;
        let map = config.midi_map;
        let midi_status = if !config.midi_enabled {
            "Off"
        } else if self.midi_connected() {
            "Connected"
        } else if self.midi_init_failed() {
            "Unavailable, restart KuhPlay to retry"
        } else {
            "No device connected"
        };
        // G5/G8: Blackmagic-Geräte + Treiber-Hinweis für die Geräteauswahl.
        let (dl_avail, dl_devices, dl_hint) = crate::engine::decklink_native::devices_with_hint();
        let _ = dl_avail;
        RemoteWorkspace {
            decklink_devices: dl_devices,
            decklink_hint: dl_hint,
            show_name: self.show_name.clone(),
            file: self.current_file.as_ref().map(|p| p.display().to_string()),
            panic_duration_ms: self.panic_duration.as_millis() as u64,
            audition_mode: self.audition_mode,
            output_mode: match self.output_mode {
                OutputMode::Off => "off",
                OutputMode::Preview => "preview",
                OutputMode::Displays => "displays",
            }
            .to_string(),
            audio_output: self.audio_output.clone(),
            audio_patch: self.audio_patch.clone(),
            audio_devices,
            default_audio_device,
            cues,
            problems,
            stages: self.stages.stages().to_vec(),
            routes: self.routes.routes().to_vec(),
            devices: self
                .displays
                .iter()
                .map(|d| RemoteDevice {
                    id: d.id,
                    name: d.name.clone(),
                    x: d.x,
                    y: d.y,
                    width: d.width,
                    height: d.height,
                    scale_factor: d.scale_factor,
                    frequency: d.frequency,
                })
                .collect(),
            options: [
                (
                    "cue_type",
                    options(&CueType::ALL, |v| v.label().to_string()),
                ),
                (
                    "continue_mode",
                    options(&ContinueMode::ALL, |v| v.label().to_string()),
                ),
                (
                    "group_mode",
                    options(&GroupMode::ALL, |v| v.label().to_string()),
                ),
                (
                    "control_action",
                    options(&ControlAction::ALL, |v| v.label().to_string()),
                ),
                (
                    "fade_param",
                    options(&FadeParam::ALL, |v| v.label().to_string()),
                ),
                (
                    "fade_curve",
                    options(&FadeCurve::ALL, |v| v.label().to_string()),
                ),
                ("fps", options(&Fps::ALL, |v| v.label().to_string())),
                (
                    "edge_side",
                    options(&EdgeSide::ALL, |v| v.label().to_string()),
                ),
                (
                    "blend_curve",
                    options(&BlendCurve::ALL, |v| v.label().to_string()),
                ),
                (
                    "geometry_mode",
                    options(&crate::core::GeometryMode::ALL, |v| v.label().to_string()),
                ),
                (
                    "rotation",
                    options(&ScreenRotation::ALL, |v| v.label().to_string()),
                ),
                (
                    "route_scaling",
                    options(&crate::core::RouteScaling::ALL, |v| v.label().to_string()),
                ),
                (
                    "test_pattern_kind",
                    options(&TestPatternKind::ALL, |v| v.label().to_string()),
                ),
            ]
            .into_iter()
            .map(|(key, values)| (key.to_string(), values))
            .collect(),
            shortcuts: shortcuts::ALL
                .iter()
                .map(|s| RemoteShortcut {
                    group: s.group.to_string(),
                    label: s.label.to_string(),
                    keys: s.display(),
                })
                .collect(),
            network: vec![
                (
                    "Web Remote".to_string(),
                    on_off(config.web_enabled, format!("Port {}", config.web_port)),
                ),
                (
                    "Companion".to_string(),
                    on_off(
                        config.companion_enabled,
                        format!("Port {}", config.companion_port),
                    ),
                ),
                (
                    "OSC In".to_string(),
                    on_off(config.osc_enabled, format!("Port {}", config.osc_port)),
                ),
                (
                    "OSC Prefix".to_string(),
                    on_off(config.osc_enabled, config.osc_prefix.clone()),
                ),
            ],
            midi: vec![
                ("Input".to_string(), midi_status.to_string()),
                ("Go".to_string(), format!("Note {}", map.go)),
                ("Panic".to_string(), format!("Note {}", map.panic)),
                ("Pause".to_string(), format!("Note {}", map.pause)),
                ("Resume".to_string(), format!("Note {}", map.resume)),
                ("Reset".to_string(), format!("Note {}", map.reset)),
            ],
        }
    }

    /// Schickt Status und, falls geändert, die Show an die Remote-Clients:
    /// sofort bei Änderungen, sonst einmal pro Sekunde.
    pub fn pump_remote(&mut self) {
        if self.remote.is_none() {
            return;
        }
        if !self.remote_dirty && self.last_status_push.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.remote_dirty = false;
        self.last_status_push = Instant::now();
        self.broadcast_remote_status();
        let web = self
            .remote
            .as_ref()
            .and_then(|remote| remote.web_events.clone());
        if let Some(web) = web {
            let workspace = self.build_remote_workspace();
            let json = serde_json::to_string(&workspace).unwrap_or_default();
            if json != self.last_workspace_json {
                self.last_workspace_json = json;
                let _ = web.send(RemoteEvent::Workspace(Box::new(workspace)));
            }
        }
    }

    /// Sendet ein Event an alle verbundenen Remote-Clients (Web + Companion
    /// + OSC-Out).
    pub(super) fn broadcast_remote_event(&self, event: RemoteEvent) {
        if let Some(remote) = &self.remote {
            if let Some(tx) = &remote.web_events {
                let _ = tx.send(event.clone());
            }
            if let Some(tx) = &remote.companion_events {
                let _ = tx.send(event.clone());
            }
            if let Some(tx) = &remote.osc_events {
                let _ = tx.send(event.clone());
            }
        }
    }

    /// Baut einen Status-Snapshot für Remote-Clients aus dem App-Zustand.
    pub fn build_remote_status(&self) -> RemoteStatus {
        let active = self.carts.active();
        let standby = active.standby().map(|c| StandbyCue {
            id: c.id,
            number: c.number.clone(),
            name: c.name.clone(),
            armed: c.is_armed,
        });
        // Laufende Cues inkl. Kinder laufender Gruppen (z. B. das Video, das
        // im Werbeloop gerade spielt) – Remote zeigt dessen Lauf-/Restzeit.
        fn collect<'a>(cues: &'a [Cue], out: &mut Vec<&'a Cue>) {
            for c in cues {
                if is_running_status(c.status) {
                    out.push(c);
                    collect(&c.children, out);
                }
            }
        }
        let mut running_cues = Vec::new();
        collect(active.cues(), &mut running_cues);
        let running = running_cues
            .into_iter()
            .map(|c| RunningCue {
                id: c.id,
                number: c.number.clone(),
                name: c.name.clone(),
                status: format!("{:?}", c.status),
                elapsed_ms: self
                    .elapsed_of(c)
                    .map(crate::remote::duration_ms)
                    .unwrap_or(0),
                duration_ms: self.runtime_of(c).unwrap_or(c.duration).as_millis() as u64,
            })
            .collect();
        let carts = (0..self.carts.cart_count())
            .map(|i| CartInfo {
                index: i,
                name: self.carts.cart_name(i).to_string(),
                cue_count: self.carts.cart_cue_count(i),
            })
            .collect();
        let cues = active
            .cues()
            .iter()
            .map(|c| CueInfo {
                id: c.id,
                number: c.number.clone(),
                name: c.name.clone(),
                cue_type: format!("{:?}", c.cue_type),
                armed: c.is_armed,
                status: format!("{:?}", c.status),
                is_running: is_running_status(c.status),
                duration_ms: self.runtime_of(c).unwrap_or(c.duration).as_millis() as u64,
            })
            .collect();
        let mut status = RemoteStatus::from_app(
            &self.show_name,
            self.show_mode,
            self.carts.active_index(),
            self.carts.cart_name(self.carts.active_index()),
            active.cursor(),
            standby,
            running,
            carts,
            cues,
        );
        status.routes = self
            .routes
            .routes()
            .iter()
            .map(|r| crate::remote::RouteInfo {
                id: r.id,
                name: r.name.clone(),
                test_pattern: r.test_pattern,
            })
            .collect();
        status.test_grid = self.ui.test_grid;
        status.output_mode = match self.output_mode {
            OutputMode::Off => "off",
            OutputMode::Preview => "preview",
            OutputMode::Displays => "displays",
        }
        .to_string();
        if let Some((tc, at)) = self.last_timecode {
            let age = at.elapsed();
            let source = self
                .last_timecode_source
                .map(|s| s.label())
                .unwrap_or("OSC");
            status.timecode = Some(Box::new(crate::remote::TimecodeInfo::new(
                tc,
                age,
                age < Duration::from_secs(1),
                source,
            )));
        }
        let (out, running) = self.generator_timecode();
        let outputs = match (self.timecode.ltc_out, self.timecode.mtc_out) {
            (true, true) => "LTC+MTC",
            (true, false) => "LTC",
            (false, true) => "MTC",
            (false, false) => "",
        };
        status.timecode_out = Some(Box::new(crate::remote::TimecodeInfo::new(
            out,
            Duration::ZERO,
            running,
            outputs,
        )));
        status
    }

    /// Pusht den aktuellen Status-Snapshot an alle Remote-Clients. Die
    /// Server cachen ihn für `GET /api/status` und neue Verbindungen.
    pub(super) fn broadcast_remote_status(&self) {
        let status = self.build_remote_status();
        self.broadcast_remote_event(RemoteEvent::Status(Box::new(status)));
    }

    /// Q-Nummer + Name eines Cues (für Remote-Events) – über alle Carts
    /// gesucht (der Cue kann in einem nicht-aktiven Cart liegen).
    pub(super) fn cue_label(&self, id: Uuid) -> (String, String) {
        self.carts
            .find_cue_any(id)
            .map(|c| (c.number.clone(), c.name.clone()))
            .unwrap_or_default()
    }

    /// `true`, wenn CoreMIDI den MIDI-Client abgelehnt hat.
    pub(in crate::gui) fn midi_init_failed(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.midi_init_failed)
    }

    /// Aktueller PIN der Web-Remote (`None` = keine Anmeldung).
    pub(in crate::gui) fn web_pin(&self) -> Option<String> {
        self.remote
            .as_ref()
            .and_then(|remote| remote.web_auth.pin())
    }

    /// Setzt einen neuen PIN, speichert ihn und meldet alle Browser ab.
    pub(in crate::gui) fn set_web_pin(&mut self, pin: String) {
        if let Err(e) = crate::remote::web::save_pin(&pin) {
            self.last_error = Some(format!("Could not save the PIN: {e}"));
        }
        if let Some(remote) = &self.remote {
            remote.web_auth.set_pin(pin);
        }
    }

    /// `true`, wenn ein MIDI-Input-Device verbunden ist.
    pub(in crate::gui) fn midi_connected(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote._midi_guard.is_some())
    }
}

/// Gestartete Remote-Server (Web-Remote HTTP/WS + Companion TCP).
///
/// Hält den tokio-Runtime, auf dem die Server laufen (muss leben, solange
/// die App läuft), plus die Kanäle: eingehende Commands (pro Server) und
/// ausgehende Event-Broadcasts (pro Server, da beide eigene
/// `broadcast::Sender` besitzen).
pub struct RemoteServers {
    /// tokio-Runtime der Server (Worker-Threads laufen hier).
    _runtime: tokio::runtime::Runtime,
    /// Commands vom Web-Remote (HTTP/WS).
    web_auth: crate::remote::web::WebAuth,
    web_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Commands von Companion (TCP).
    companion_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Commands von OSC (UDP).
    osc_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Commands von MIDI (Controller-Input).
    /// Laufender MIDI-Start im Hintergrund (`None`: fertig oder deaktiviert).
    midi_start: Option<std::sync::mpsc::Receiver<MidiStartResult>>,
    midi_commands: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    /// Hält die MIDI-Verbindung offen (Drop = disconnect).
    _midi_guard: Option<crate::remote::midi::MidiInputGuard>,
    /// CoreMIDI hat den Client abgelehnt (nur ein Neustart hilft).
    midi_init_failed: bool,
    /// Event-Broadcast an Web-Remote-Clients.
    web_events: Option<tokio::sync::broadcast::Sender<RemoteEvent>>,
    /// Event-Broadcast an Companion-Clients.
    companion_events: Option<tokio::sync::broadcast::Sender<RemoteEvent>>,
    /// Event-Broadcast an OSC-Out.
    osc_events: Option<tokio::sync::broadcast::Sender<RemoteEvent>>,
}

/// Prüft einen Show-Pfad aus der Remote: nur `.kuhplay`-Dateien, damit sich über
/// den Browser keine beliebigen Dateien lesen oder überschreiben lassen.
pub(super) fn remote_show_path(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path.trim());
    if path.extension().and_then(|e| e.to_str()) == Some("kuhplay") && path.is_absolute() {
        Ok(path)
    } else {
        Err("Use a full path ending in .kuhplay.".to_string())
    }
}

/// Überträgt die Felder aus `changes` (JSON-Objekt) auf eine Kopie von `value`.
/// Felder in `protected` bleiben unverändert.
pub(super) fn merge_json<T: serde::Serialize + serde::de::DeserializeOwned>(
    value: &T,
    changes: serde_json::Value,
    protected: &[&str],
) -> Result<T, String> {
    let serde_json::Value::Object(changes) = changes else {
        return Err("Changes must be a JSON object.".to_string());
    };
    let mut merged = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let object = merged.as_object_mut().ok_or("Not a JSON object.")?;
    for (key, change) in changes {
        if !protected.contains(&key.as_str()) {
            object.insert(key, change);
        }
    }
    serde_json::from_value(merged).map_err(|e| format!("Invalid value: {e}"))
}

impl RemoteServers {
    /// Startet die aktivierten Remote-Server. `None`, wenn deaktiviert oder
    /// der Runtime nicht gebaut werden konnte (App läuft dann ohne Remote).
    pub(super) fn start(config: RemoteConfig) -> Option<Self> {
        if !config.web_enabled
            && !config.companion_enabled
            && !config.osc_enabled
            && !config.midi_enabled
        {
            return None;
        }
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .thread_name("kuhplay-remote")
            .worker_threads(2)
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                tracing::error!(%e, "remote runtime konnte nicht erstellt werden");
                return None;
            }
        };
        // tokio::spawn in den Server-Startern braucht einen Runtime-Kontext.
        let _guard = runtime.enter();
        let web_auth = crate::remote::web::WebAuth::new(config.web_pin.clone());
        let (web_commands, web_events) = if config.web_enabled {
            let (rx, tx) =
                crate::remote::web::start_web_remote_with_auth(config.web_port, web_auth.clone());
            (Some(rx), Some(tx))
        } else {
            (None, None)
        };
        let (companion_commands, companion_events) = if config.companion_enabled {
            let (rx, tx) = crate::remote::companion::start_companion_server(config.companion_port);
            (Some(rx), Some(tx))
        } else {
            (None, None)
        };
        let (osc_commands, osc_events) = if config.osc_enabled {
            let (rx, tx) = crate::remote::osc::start_osc_server(
                config.osc_port,
                config.osc_out.clone(),
                &config.osc_prefix,
            );
            (Some(rx), Some(tx))
        } else {
            (None, None)
        };
        // MIDI läuft callback-basiert (kein Server, kein Runtime nötig);
        // Fehler (z. B. kein Device) sind nicht fatal – App läuft ohne MIDI.
        // MIDI im Hintergrund starten: CoreMIDI braucht fürs Anlegen des
        // Clients teils mehrere Sekunden, das darf den App-Start nicht aufhalten.
        // Das Ergebnis holt `poll_midi_start` ab.
        let midi_start = config.midi_enabled.then(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            let (device, map) = (config.midi_device.clone(), config.midi_map);
            std::thread::spawn(move || {
                let result = crate::remote::midi::start_midi_input(device.as_deref(), &map);
                // Empfänger weg (App zu): Ergebnis wird nicht mehr gebraucht.
                let _ = tx.send(result);
            });
            rx
        });
        tracing::info!(
            web = config.web_enabled,
            web_port = config.web_port,
            companion = config.companion_enabled,
            companion_port = config.companion_port,
            osc = config.osc_enabled,
            osc_port = config.osc_port,
            midi = config.midi_enabled,
            "remote server gestartet"
        );
        Some(Self {
            _runtime: runtime,
            web_auth,
            web_commands,
            companion_commands,
            osc_commands,
            midi_start,
            midi_commands: None,
            _midi_guard: None,
            midi_init_failed: false,
            web_events,
            companion_events,
            osc_events,
        })
    }
}
