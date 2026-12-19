//! Timecode: Empfang, Trigger, Generator, Hardware-Polling.

use super::*;

impl ShowApp {
    /// Externer Timecode (OSC `/kuhplay/timecode`, später LTC/MTC): in die
    /// Engine injizieren (chasing Cues springen mit) und alle Timecode-Trigger-
    /// Cues feuern, deren Trigger ≤ tc ist („timecode trigger").
    pub fn receive_timecode(&mut self, tc: crate::core::Timecode) {
        self.receive_timecode_from(tc, crate::engine::timecode_hw::TimecodeSource::Osc);
    }

    /// Wie [`Self::receive_timecode`], mit Quelle (LTC/MTC/OSC/Generator).
    ///
    /// **Chasing:** Cues, die ein Timecode-Trigger startet, hängen am
    /// Timecode – Medien stehen an der Stelle, die zum Timecode gehört
    /// (Start bei 03:00:00:00, bei 03:00:01:23 steht das Video auf 01:23),
    /// Fades laufen nur noch die restliche Zeit. Springt der Timecode
    /// zurück, stehen die Cues mit späterem Trigger wieder bereit.
    pub fn receive_timecode_from(
        &mut self,
        tc: crate::core::Timecode,
        source: crate::engine::timecode_hw::TimecodeSource,
    ) {
        use crate::engine::timecode_hw::TimecodeSource;
        let previous = self.last_timecode.map(|(t, _)| t);
        self.last_timecode = Some((tc, Instant::now()));
        self.last_timecode_source = Some(source);
        if source != TimecodeSource::Generator {
            self.last_external_timecode = Some(Instant::now());
        }
        // Rücksprung um mehr als eine Sekunde: spätere Timecode-Cues zurück.
        if previous.is_some_and(|p| p.label_seconds() > tc.label_seconds() + 1.0) {
            self.rearm_timecode_cues_after(tc);
        }
        self.dispatch(vec![EngineCommand::InjectTimecode { tc }]);
        // Timecode-Cues (Cue-Typ Timecode) im Ablauf.
        let fired_start = self.latest_tc_cue_trigger(tc);
        let mut commands = self.carts.receive_timecode(tc);
        if let Some(start) = fired_start {
            crate::core::timecode_io::chase_commands(&mut commands, start, tc, &self.carts);
        }
        self.dispatch(commands);
        // Timecode-Trigger pro Cue (Inspector „Triggers").
        let mut fire = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if !cue.is_armed || cue.status != CueStatus::Standby {
                    continue;
                }
                let start = cue.triggers.iter().find_map(|t| match t {
                    crate::core::CueTrigger::Timecode(tt) if tc.reached(*tt) => Some(*tt),
                    _ => None,
                });
                if let Some(start) = start {
                    fire.push((ci, cue.id, start));
                }
            }
        }
        for (ci, id, start) in fire {
            let mut cmds = self.carts.cart_mut(ci).trigger_id(id);
            crate::core::timecode_io::chase_commands(&mut cmds, start, tc, &self.carts);
            self.dispatch(cmds);
        }
    }

    /// Spätester Trigger eines Timecode-Cues (Cue-Typ), der bei `tc` feuert.
    pub(super) fn latest_tc_cue_trigger(
        &self,
        tc: crate::core::Timecode,
    ) -> Option<crate::core::Timecode> {
        (0..self.carts.cart_count())
            .flat_map(|ci| self.carts.cart(ci).cues().iter())
            .filter(|c| c.is_armed && c.status == CueStatus::Standby)
            .filter_map(|c| c.tc_trigger)
            .filter(|t| tc.reached(*t))
            .max_by(|a, b| a.label_seconds().total_cmp(&b.label_seconds()))
    }

    /// Timecode sprang zurück: Cues, deren Timecode-Trigger nach `tc` liegt,
    /// stoppen (falls sie laufen) und stehen wieder bereit.
    pub(super) fn rearm_timecode_cues_after(&mut self, tc: crate::core::Timecode) {
        let mut ids = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                let later = cue
                    .triggers
                    .iter()
                    .filter_map(|t| match t {
                        crate::core::CueTrigger::Timecode(tt) => Some(*tt),
                        _ => None,
                    })
                    .chain(cue.tc_trigger)
                    .any(|t| !tc.reached(t));
                if later && cue.status != CueStatus::Standby {
                    ids.push((ci, cue.id));
                }
            }
        }
        for (ci, id) in ids {
            let list = self.carts.cart_mut(ci);
            let stops = list.stop_running(id);
            if let Some(cue) = list.find_cue_mut(id) {
                cue.reset_status_recursive();
            }
            self.dispatch(stops);
        }
    }

    /// Timecode-Einstellungen übernehmen (Generator-Bildrate und Startwert).
    pub fn set_timecode_config(&mut self, config: crate::core::TimecodeConfig) {
        if let Ok(mut clock) = self.tc_clock.lock() {
            if !clock.is_running()
                && clock.base == with_fps(self.timecode.gen_start, clock.base.fps)
            {
                // Steht der Generator noch auf dem alten Startwert: neuen übernehmen.
                clock.base = with_fps(config.gen_start, config.gen_fps);
                clock.version += 1;
            }
            clock.set_fps(config.gen_fps, Instant::now());
        }
        self.timecode = config;
    }

    /// Generator steuern (Steuer-Cue oder Buttons).
    pub fn timecode_action(&mut self, action: crate::core::TimecodeGenAction) {
        let start = with_fps(self.timecode.gen_start, self.timecode.gen_fps);
        if let Ok(mut clock) = self.tc_clock.lock() {
            clock.apply(action, start, Instant::now());
        }
        self.last_generator_frame = None;
        self.remote_dirty = true;
    }

    /// Aktueller Generator-Wert und ob er läuft.
    pub fn generator_timecode(&self) -> (crate::core::Timecode, bool) {
        self.tc_clock
            .lock()
            .map(|c| (c.at(Instant::now()), c.is_running()))
            .unwrap_or_default()
    }

    /// Zuletzt empfangener Timecode, seine Quelle und wie alt er ist.
    pub fn incoming_timecode(
        &self,
    ) -> Option<(
        crate::core::Timecode,
        Option<crate::engine::timecode_hw::TimecodeSource>,
        Duration,
    )> {
        self.last_timecode
            .map(|(tc, at)| (tc, self.last_timecode_source, at.elapsed()))
    }

    /// Fehler der Timecode-Ein-/Ausgänge (Anzeige in den Settings).
    pub fn timecode_errors(&self) -> Vec<String> {
        let mut errors: Vec<String> = self.tc_input_error.iter().cloned().collect();
        if let Some((outputs, _)) = &self.tc_outputs {
            errors.extend(outputs.errors.iter().cloned());
        }
        errors
    }

    /// Timecode-Geräte passend zur Einstellung öffnen, Eingänge abholen und
    /// (Option) Cues dem eigenen Generator folgen lassen.
    pub fn poll_timecode(&mut self, ctx: &egui::Context) {
        use crate::engine::timecode_hw::{TimecodeInputs, TimecodeOutputs, TimecodeSource};
        let cfg = self.timecode.clone();
        let out_key = format!(
            "{}|{:?}|{}|{}|{}|{:?}",
            cfg.ltc_out,
            cfg.ltc_out_device,
            cfg.ltc_out_channel,
            cfg.ltc_out_level_db,
            cfg.mtc_out,
            cfg.mtc_out_device
        );
        let wants_out = cfg.ltc_out || cfg.mtc_out;
        if self.tc_outputs.as_ref().map(|(_, k)| k.as_str())
            != wants_out.then_some(out_key.as_str())
        {
            self.tc_outputs = None;
            if wants_out {
                let outputs = TimecodeOutputs::start(&cfg, self.tc_clock.clone());
                self.tc_outputs = Some((outputs, out_key));
            }
        }
        let in_key = format!(
            "{:?}|{:?}|{}|{:?}|{:?}",
            cfg.input, cfg.ltc_in_device, cfg.ltc_in_channel, cfg.mtc_in_device, cfg.input_fps
        );
        if self.tc_inputs.as_ref().map(|(_, k)| k.as_str()) != Some(in_key.as_str()) {
            self.tc_inputs = None;
            self.tc_input_error = None;
            let repaint = ctx.clone();
            let input = match TimecodeInputs::start(&cfg, move || repaint.request_repaint()) {
                Ok(input) => input,
                Err(err) => {
                    tracing::error!(%err, "timecode-eingang konnte nicht starten");
                    self.tc_input_error = Some(format!("Timecode in: {err}"));
                    None
                }
            };
            self.tc_inputs = Some((input, in_key));
        }
        let received = self
            .tc_inputs
            .as_ref()
            .and_then(|(i, _)| i.as_ref())
            .map(|i| i.drain())
            .unwrap_or_default();
        // Nur der neueste Wert zählt (alle 40 ms einer; ältere sind überholt).
        if let Some((tc, source)) = received.last().copied() {
            self.receive_timecode_from(tc, source);
        }
        let (gen_tc, gen_running) = self.generator_timecode();
        let external_recent = self
            .last_external_timecode
            .is_some_and(|at| at.elapsed() < Duration::from_millis(500));
        if cfg.follow_generator
            && gen_running
            && !external_recent
            && self.last_generator_frame != Some(gen_tc.frames)
        {
            self.last_generator_frame = Some(gen_tc.frames);
            self.receive_timecode_from(gen_tc, TimecodeSource::Generator);
        }
        // Uhren im Footer laufen lassen.
        let incoming_recent = self
            .last_timecode
            .is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(2));
        if gen_running || incoming_recent {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }
}
