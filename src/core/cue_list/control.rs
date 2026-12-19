//! Control-Cues (Start/Stop/GoTo/Jump …) und Trigger per Nummer oder ID.

use super::*;

impl CueList {
    /// Triggert einen Control-Cue (Sofort-Cue, wirkt auf die Liste selbst).
    pub(super) fn go_control(&mut self, index: usize, commands: &mut Vec<EngineCommand>) {
        // Review G0: Vor der Aktion als Playing markieren, damit ein Zyklus
        // (Control A startet B, B startet A) an der Standby-Pruefung in
        // trigger_by_number stoppt statt endlos zu rekursieren (Stack Overflow).
        let _ = self.cues[index].transition_status(CueStatus::Playing);
        let over_depth = CONTROL_DEPTH.with(|d| {
            let depth = d.get() + 1;
            d.set(depth);
            depth > MAX_CONTROL_DEPTH
        });
        if over_depth {
            let _ = self.cues[index].transition_status(CueStatus::Error);
            CONTROL_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
            return;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.go_control_inner(index, commands)
        }));
        CONTROL_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        if result.is_err() {
            let _ = self.cues[index].transition_status(CueStatus::Error);
        }
    }

    pub(super) fn go_control_inner(&mut self, index: usize, commands: &mut Vec<EngineCommand>) {
        let (action, target_number) = {
            let cue = &self.cues[index];
            (cue.control_action, cue.control_target.clone())
        };
        match action {
            ControlAction::Start => {
                if let Some(number) = target_number {
                    self.trigger_by_number(&number, commands);
                }
            }
            ControlAction::Stop => match self.find_index_by_number(target_number.as_deref()) {
                Some(t) => {
                    // Wie der Stop-Button: Gruppen stoppen ihre Kinder mit
                    // (inkl. Fade-Out der Gruppe), der Status folgt sofort.
                    // Das Stop selbst nimmt auch ein stehendes letztes Bild weg.
                    let id = self.cues[t].id;
                    let stops = self.stop_running(id);
                    // Nur EIN Stop je Cue: ein zweites bricht bei HTML-Cues die
                    // Out-Animation sofort ab. Läuft der Cue nicht mehr (z. B.
                    // stehendes letztes Bild), nimmt dieses Stop das Bild weg.
                    let already = stops
                        .iter()
                        .any(|c| matches!(c, EngineCommand::Stop { cue_id } if *cue_id == id));
                    commands.extend(stops);
                    if !already {
                        commands.push(EngineCommand::Stop { cue_id: id });
                    }
                }
                None => {
                    commands.push(EngineCommand::StopAll);
                    // Die Engine kennt keine Gruppen: alles Laufende in der
                    // Liste (auch Gruppen) gleich als gestoppt markieren –
                    // außer diesem Control-Cue selbst.
                    let own = self.cues[index].id;
                    for cue in self.cues.iter_mut().filter(|c| c.id != own) {
                        cue.stop_running_recursive();
                    }
                }
            },
            ControlAction::Pause => match self.find_index_by_number(target_number.as_deref()) {
                Some(t) => {
                    let id = self.cues[t].id;
                    commands.push(EngineCommand::Pause { cue_id: id });
                }
                None => {
                    // Ohne Ziel: alle laufenden Cues pausieren – nicht der
                    // Control-Cue selbst (der ist durch die G0-Markierung Playing).
                    let self_id = self.cues[index].id;
                    let running: Vec<Uuid> = self
                        .cues
                        .iter()
                        .filter(|c| c.status == CueStatus::Playing && c.id != self_id)
                        .map(|c| c.id)
                        .collect();
                    for id in running {
                        commands.push(EngineCommand::Pause { cue_id: id });
                    }
                }
            },
            ControlAction::Load => {
                let (cue_id, path) = match self.find_index_by_number(target_number.as_deref()) {
                    Some(t) => {
                        let c = &self.cues[t];
                        (c.id, c.target_path.clone())
                    }
                    None => {
                        let c = &self.cues[index];
                        (c.id, c.target_path.clone())
                    }
                };
                commands.push(EngineCommand::Load { cue_id, path });
            }
            ControlAction::Unload => {
                let cue_id = self
                    .find_index_by_number(target_number.as_deref())
                    .map(|t| self.cues[t].id);
                commands.push(EngineCommand::Unload { cue_id });
            }
            ControlAction::Reset => {
                // Reset der gesamten Show (Playhead + alle Status).
                self.reset();
            }
            ControlAction::Devamp => match self.find_index_by_number(target_number.as_deref()) {
                Some(t) => {
                    let id = self.cues[t].id;
                    commands.push(EngineCommand::Devamp { cue_id: id });
                }
                None => commands.push(EngineCommand::DevampAll),
            },
            ControlAction::GoTo => match self.find_index_by_number(target_number.as_deref()) {
                Some(t) => {
                    // Playhead auf den Ziel-Cue setzen (nächstes GO triggert ihn).
                    self.cursor = t;
                }
                None => {
                    // Unbekanntes Ziel → Cue geht in den Fehlerzustand.
                    let _ = self.cues[index].transition_status(CueStatus::Error);
                    return;
                }
            },
            ControlAction::Arm | ControlAction::Disarm => {
                let armed = action == ControlAction::Arm;
                let target = match self.find_index_by_number(target_number.as_deref()) {
                    Some(t) => Some(t),
                    // Ohne Ziel: der Control-Cue selbst.
                    None if target_number.is_none() => Some(index),
                    None => None,
                };
                if let Some(t) = target {
                    self.cues[t].is_armed = armed;
                }
            }
            ControlAction::Jump => {
                let Some(t) = self.find_index_by_number(target_number.as_deref()) else {
                    let _ = self.cues[index].transition_status(CueStatus::Error);
                    return;
                };
                let (limit, start, done) = {
                    let cue = &self.cues[index];
                    (cue.jump_limit, cue.jump_start, cue.jump_done)
                };
                if limit.is_some_and(|limit| done >= limit) {
                    // Zähler aufgebraucht: kein Sprung, die Liste läuft nach
                    // dem Sprung-Cue weiter (Playhead steht schon dahinter).
                } else {
                    self.cues[index].jump_done = done + 1;
                    self.jump_to(index, t, start, commands);
                    // Solange gesprungen wird, bleibt der Sprung-Cue in Standby:
                    // Beim nächsten Durchlauf (GO oder Auto-Continue) feuert er
                    // erneut und zählt weiter.
                    let _ = self.cues[index].transition_status(CueStatus::Standby);
                    return;
                }
            }
            ControlAction::ResetCounter => {
                match self.find_index_by_number(target_number.as_deref()) {
                    Some(t) => self.cues[t].reset_jump_counters(),
                    None if target_number.as_deref().is_none_or(str::is_empty) => {
                        self.reset_jump_counters();
                    }
                    None => {
                        let _ = self.cues[index].transition_status(CueStatus::Error);
                        return;
                    }
                }
            }
            ControlAction::TimecodeStart
            | ControlAction::TimecodeStop
            | ControlAction::TimecodeSet
            | ControlAction::TimecodeReset => {
                use crate::core::TimecodeGenAction as G;
                let action = match action {
                    ControlAction::TimecodeStart => G::Start,
                    ControlAction::TimecodeStop => G::Stop,
                    ControlAction::TimecodeReset => G::Reset,
                    _ => match self.cues[index].timecode_value {
                        Some(tc) => G::Set(tc),
                        None => {
                            let _ = self.cues[index].transition_status(CueStatus::Error);
                            return;
                        }
                    },
                };
                commands.push(EngineCommand::TimecodeGenerator { action });
            }
            ControlAction::NextSlide | ControlAction::PrevSlide => {
                // Manuelles Schalten einer Diashow (Ziel erforderlich).
                let nav = if action == ControlAction::NextSlide {
                    SlideNav::Next
                } else {
                    SlideNav::Prev
                };
                match self.find_index_by_number(target_number.as_deref()) {
                    Some(t) => {
                        let id = self.cues[t].id;
                        commands.push(EngineCommand::SlideNav { cue_id: id, nav });
                    }
                    None => {
                        // Unbekanntes/fehlendes Ziel → Cue geht in den Fehlerzustand.
                        let _ = self.cues[index].transition_status(CueStatus::Error);
                        return;
                    }
                }
            }
        }
        // Control-Cues sind Sofort-Cues: Playing → Completed (G0-Markierung oben).
        // Nach Reset steht der Cue wieder auf Standby – dann ebenfalls abschließen.
        if matches!(
            self.cues[index].status,
            CueStatus::Playing | CueStatus::Standby
        ) {
            let _ = self.cues[index].transition_status(CueStatus::Completed);
        }
    }

    /// Sprung von Cue `from` auf Cue `target`: Die Cues dazwischen (inkl. Ziel)
    /// stehen wieder auf Standby, damit sie erneut laufen – auch per
    /// Auto-Continue. Sprung-Cues dazwischen beginnen ihren Zähler neu
    /// (verschachtelte Loops). `start`: das Ziel gleich starten.
    pub(super) fn jump_to(
        &mut self,
        from: usize,
        target: usize,
        start: bool,
        commands: &mut Vec<EngineCommand>,
    ) {
        let (lo, hi) = (target.min(from), target.max(from));
        for i in lo..=hi {
            if i == from {
                continue;
            }
            let cue = &mut self.cues[i];
            if cue.is_jump() {
                cue.jump_done = 0;
            }
            // Laufende Cues (z. B. ein Hintergrund-Loop) laufen weiter; nur
            // das Ziel selbst startet neu.
            if i == target && cue.status.is_active() {
                let id = cue.id;
                commands.extend(self.stop_running(id));
                self.restarted.insert(id);
                self.cues[i].reset_status_recursive();
            } else if !cue.status.is_active() {
                cue.reset_status_recursive();
            }
        }
        self.cursor = target;
        if !start {
            return;
        }
        let id = self.cues[target].id;
        if !self.cues[target].is_armed {
            return;
        }
        self.cursor = target + 1;
        self.select_id(Some(id));
        self.trigger_at(target, commands);
        // Rückwärts-Sprung: die Kette endet vor dem Sprung-Cue; den feuert
        // erst das nächste GO bzw. das Ende des letzten Cues davor.
        let limit = if target < from { from } else { usize::MAX };
        if let Some(last) = self.continue_chain_until(target, limit, commands) {
            self.cursor = self.cursor.max(last + 1);
        }
    }

    /// Setzt alle Sprung-Zähler der Liste zurück.
    pub fn reset_jump_counters(&mut self) {
        for cue in &mut self.cues {
            cue.reset_jump_counters();
        }
    }

    /// Triggert einen Cue direkt anhand seiner Nummer (Control-Action `Start`).
    /// Rückgabe: `true`, wenn der Cue getriggert wurde (ggf. in den
    /// Fehlerzustand bei ungültiger Konfiguration).
    pub(super) fn trigger_by_number(
        &mut self,
        number: &str,
        commands: &mut Vec<EngineCommand>,
    ) -> bool {
        match self.find_index_by_number(Some(number)) {
            Some(index) => self.trigger_index(index, commands),
            None => false,
        }
    }

    /// Startet einen Top-Level-Cue per ID unabhängig vom Playhead (Cue-Trigger
    /// Hotkey/OSC/MIDI/Timecode/Clock) – auch ohne oder mit doppelter Nummer.
    /// Rückgabe: Engine-Kommandos.
    pub fn trigger_id(&mut self, id: Uuid) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        if let Some(index) = self.cues.iter().position(|c| c.id == id) {
            self.trigger_index(index, &mut commands);
        }
        commands
    }

    /// Vorschau (QLab „Preview"): startet den Top-Level-Cue `id` allein –
    /// ohne Playhead-Bewegung und ohne Auto-Continue-Kette. Auto-Follow beim
    /// Ende unterdrückt der Aufrufer. Rückgabe: Engine-Kommandos.
    pub fn preview_id(&mut self, id: Uuid) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        let Some(index) = self.cues.iter().position(|c| c.id == id) else {
            return commands;
        };
        if self.cues[index].status != CueStatus::Standby {
            return commands;
        }
        if self.cues[index].validate_trigger().is_err() {
            let _ = self.set_status(id, CueStatus::Error);
            return commands;
        }
        self.trigger_at(index, &mut commands);
        commands
    }

    /// Triggert den Top-Level-Cue `index` samt Follow-Kette, ohne den Playhead
    /// zu bewegen (siehe [`Self::trigger_by_number`]).
    pub(super) fn trigger_index(
        &mut self,
        index: usize,
        commands: &mut Vec<EngineCommand>,
    ) -> bool {
        if !self.cues[index].is_armed || self.cues[index].status != CueStatus::Standby {
            return false;
        }
        if self.cues[index].validate_trigger().is_err() {
            let id = self.cues[index].id;
            let _ = self.set_status(id, CueStatus::Error);
            return true;
        }
        // Dispatch wie in go() (Review 11b): Gruppe → Kinder, Control → Aktion,
        // sonst go_single – bisher feuerten Gruppen/Control bei GoTo/Timecode
        // keine Kinder.
        self.trigger_at(index, commands);
        // Follow-Kette ab diesem Cue – ohne Playhead-Bewegung (Review B6/B7).
        let _ = self.continue_chain_from(index, commands);
        true
    }

    /// Sucht einen Top-Level-Cue anhand seiner Nummer.
    pub(super) fn find_index_by_number(&self, number: Option<&str>) -> Option<usize> {
        number
            .filter(|n| !n.is_empty())
            .and_then(|n| self.cues.iter().position(|c| c.number == n))
    }

    // ------------------------------------------------------------------
    // Status-Feedback (Engine → Domain)
    // ------------------------------------------------------------------
}
