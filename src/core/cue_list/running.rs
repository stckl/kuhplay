//! Laufende Cues: Stop, Pause, Resume, Seek, Skip, Reset.

use super::*;

impl CueList {
    /// Stoppt alle laufenden Cues (Panic) → Status `Stopped`.
    pub fn stop_all_running(&mut self) {
        for cue in &mut self.cues {
            cue.stop_running_recursive();
        }
    }

    /// Pausiert alle laufenden Cues („Pause All").
    /// Rückgabe: `Pause`-Commands für alle pausierten Cues.
    pub fn pause_all_running(&mut self) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        for cue in &mut self.cues {
            cue.pause_all_collect(&mut commands);
        }
        commands
    }

    /// Setzt alle pausierten Cues fort („Resume All").
    /// Rückgabe: `Resume`-Commands für alle fortgesetzten Cues.
    pub fn resume_all_running(&mut self) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        for cue in &mut self.cues {
            cue.resume_all_collect(&mut commands);
        }
        commands
    }

    /// Stoppt einen einzelnen aktiven Cue (rekursiv inkl. Group-Kinder).
    /// Rückgabe: die zu sendenden `Stop`-Commands (leer, wenn der Cue nicht
    /// aktiv oder unbekannt ist). Status geht lokal sofort auf `Stopped`
    /// (UI-Feedback); das Engine-`Stopped`-Event ist idempotent.
    pub fn stop_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        let parent_group = match self.find_cue_mut(id) {
            Some(cue) => {
                let fade_out = cue.group_fade_out;
                let fades = cue.cue_type == CueType::Group && !fade_out.is_zero();
                // HTML-/Text-Cues haben eine eigene Out-Animation (Trigger
                // „out" beim Stop) – nicht wegblenden, sonst sieht man sie nicht.
                let mut animated = Vec::new();
                collect_animated_ids(cue, &mut animated);
                let parent = cue.stop_running_collect(&mut commands);
                // Gruppe mit Fade-Out: die Kinder ausblenden, dann stoppen.
                if fades {
                    for command in &mut commands {
                        if let EngineCommand::Stop { cue_id } = *command {
                            if cue_id != id && !animated.contains(&cue_id) {
                                *command = group_fade(cue_id, None, 0.0, 0.0, fade_out, true);
                            }
                        }
                    }
                }
                parent
            }
            None => return commands,
        };
        if let Some(group_id) = parent_group {
            self.close_group_if_done(group_id);
        }
        commands
    }

    /// „Eins weiter" in einer laufenden oder pausierten Sequential/Shuffle-
    /// Gruppe: das aktuelle Kind stoppen (zählt als fertig) und das nächste
    /// starten – nach
    /// dem letzten wie am Ende eines Durchgangs (Wiederholung bzw. Schluss).
    /// Rückgabe: die zu sendenden Commands (leer, wenn nichts zu tun ist).
    pub fn skip_in_group(&mut self, group_id: Uuid) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        let Some(group) = self.find_cue_mut(group_id) else {
            return commands;
        };
        let sequence = matches!(group.group_mode, GroupMode::Sequential | GroupMode::Shuffle);
        let running = matches!(group.status, CueStatus::Playing | CueStatus::Paused);
        if group.cue_type != CueType::Group || !running || !sequence {
            return commands;
        }
        // Pausierte Gruppe: „eins weiter" spielt das nächste Kind ab.
        if group.status == CueStatus::Paused {
            let _ = group.transition_status(CueStatus::Playing);
        }
        for child in &mut group.children {
            if !child.status.is_active() {
                continue;
            }
            for grandchild in &mut child.children {
                grandchild.stop_running_collect(&mut commands);
            }
            commands.push(EngineCommand::Stop { cue_id: child.id });
            // Übersprungen zählt als fertig; das spätere `Stopped` der Engine
            // lehnt die State-Machine dann ab (Completed → Stopped).
            if child.status != CueStatus::Playing && child.status != CueStatus::PostWait {
                let _ = child.transition_status(CueStatus::Playing);
            }
            let _ = child.transition_status(CueStatus::Completed);
        }
        self.group_step(group_id, &mut commands);
        self.close_group_if_done(group_id);
        // Nach dem letzten Kind neu gearmt (Wiederholung): gleich weiter.
        let idle = self
            .find_cue(group_id)
            .is_some_and(|g| !g.children.iter().any(|c| c.status.is_active()));
        if idle {
            self.group_step(group_id, &mut commands);
        }
        // Ein GO pro Kind: Playhead weiter, wenn nichts mehr wartet.
        if let Some(index) = self.index_of_id(group_id) {
            if self.cursor == index && !self.group_has_pending(group_id) {
                self.cursor = index + 1;
            }
        }
        commands
    }

    /// Spult eine laufende Gruppe an `position` (Active-Cues-Scrubber).
    ///
    /// * **Sequential/Shuffle:** `position` zählt im aktuellen Durchgang. Das
    ///   Kind, in dessen Zeitfenster (Pre-Wait + Laufzeit + Post-Wait) die
    ///   Position fällt, wird gestartet bzw. gespult; Kinder davor gelten als
    ///   fertig, Kinder danach wieder als Standby.
    /// * **Timeline:** alle Kinder springen auf `position − Pre-Wait`.
    ///
    /// `runtimes`: Laufzeit (ohne Waits) je Cue-ID, soweit bekannt – fehlt
    /// ein Eintrag, ist das Kind „offen" (z. B. HTML bleibt bis GO) und nimmt
    /// alles ab seinem Start auf. Verschachtelte Gruppen spulen rekursiv mit.
    pub fn seek_group(
        &mut self,
        group_id: Uuid,
        position: Duration,
        runtimes: &HashMap<Uuid, Duration>,
    ) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        let running = self
            .find_cue(group_id)
            .is_some_and(|g| g.cue_type == CueType::Group && g.status.is_active());
        if running {
            self.seek_into(group_id, position, runtimes, &mut commands);
        }
        commands
    }

    pub(super) fn seek_into(
        &mut self,
        id: Uuid,
        position: Duration,
        runtimes: &HashMap<Uuid, Duration>,
        commands: &mut Vec<EngineCommand>,
    ) {
        let Some(cue) = self.find_cue(id) else {
            return;
        };
        if cue.cue_type != CueType::Group {
            if cue.status.is_active() {
                commands.push(EngineCommand::Seek {
                    cue_id: id,
                    position,
                });
            }
            return;
        }
        // (id, pre_wait, post_wait, aktiv) der gearmten Kinder in Spielreihenfolge.
        let info = |c: &Cue| (c.id, c.pre_wait, c.post_wait, c.status.is_active());
        let mode = cue.group_mode;
        let kids: Vec<(Uuid, Duration, Duration, bool)> = match mode {
            GroupMode::Timeline => cue
                .children
                .iter()
                .filter(|c| c.is_armed)
                .map(info)
                .collect(),
            GroupMode::Sequential | GroupMode::Shuffle => {
                let order: Vec<Uuid> = if cue.group_play_order.is_empty() {
                    cue.children.iter().map(|c| c.id).collect()
                } else {
                    cue.group_play_order.clone()
                };
                order
                    .iter()
                    .filter_map(|oid| cue.children.iter().find(|c| c.id == *oid))
                    .filter(|c| c.is_armed)
                    .map(info)
                    .collect()
            }
        };
        match mode {
            GroupMode::Timeline => {
                for (child, pre, _, active) in kids {
                    if active && position >= pre {
                        self.seek_into(child, position - pre, runtimes, commands);
                    }
                }
            }
            GroupMode::Sequential | GroupMode::Shuffle => {
                // Zielkind: in wessen Fenster fällt die Position?
                let mut start = Duration::ZERO;
                let mut target = None;
                for (index, (child, pre, post, _)) in kids.iter().enumerate() {
                    let Some(run) = runtimes.get(child) else {
                        target = Some(index); // offenes Ende: nimmt den Rest auf
                        break;
                    };
                    let span = *pre + *run + *post;
                    if position < start + span || index + 1 == kids.len() {
                        target = Some(index);
                        break;
                    }
                    start += span;
                }
                let Some(target) = target else {
                    return;
                };
                let (child, pre, _, active) = kids[target];
                let within = position.saturating_sub(start).saturating_sub(pre);
                if active {
                    self.seek_into(child, within, runtimes, commands);
                    return;
                }
                // Anderes Kind: laufendes beenden, davor = fertig, ab Ziel = Standby.
                let Some(group) = self.find_cue_mut(id) else {
                    return;
                };
                if group.status == CueStatus::Paused {
                    let _ = group.transition_status(CueStatus::Playing);
                }
                for (index, (kid, _, _, _)) in kids.iter().enumerate() {
                    let Some(c) = group.children.iter_mut().find(|c| c.id == *kid) else {
                        continue;
                    };
                    if c.status.is_active() {
                        for grandchild in &mut c.children {
                            grandchild.stop_running_collect(commands);
                        }
                        commands.push(EngineCommand::Stop { cue_id: c.id });
                        if index < target {
                            // Wie „Skip": gilt als fertig, das spätere
                            // `Stopped` der Engine lehnt die State-Machine ab.
                            if c.status != CueStatus::Playing && c.status != CueStatus::PostWait {
                                let _ = c.transition_status(CueStatus::Playing);
                            }
                            let _ = c.transition_status(CueStatus::Completed);
                        }
                    }
                    if index < target {
                        if c.status == CueStatus::Standby {
                            let _ = c.transition_status(CueStatus::Completed);
                        }
                    } else {
                        c.reset_status_recursive();
                    }
                }
                self.group_step(id, commands);
                self.seek_into(child, within, runtimes, commands);
            }
        }
    }

    /// Pausiert einen laufenden Cue (`Playing` → `Paused`, rekursiv inkl.
    /// Group-Kinder). Rückgabe: die zu sendenden `Pause`-Commands.
    pub fn pause_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        let parent_group = match self.find_cue_mut(id) {
            Some(cue) => cue.pause_running_collect(&mut commands),
            None => return commands,
        };
        if let Some(group_id) = parent_group {
            self.close_group_if_done(group_id);
        }
        commands
    }

    /// Setzt einen pausierten Cue fort (`Paused` → `Playing`, rekursiv).
    /// Rückgabe: die zu sendenden `Resume`-Commands.
    pub fn resume_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        let mut commands = Vec::new();
        let parent_group = match self.find_cue_mut(id) {
            Some(cue) => cue.resume_running_collect(&mut commands),
            None => return commands,
        };
        if let Some(group_id) = parent_group {
            self.close_group_if_done(group_id);
        }
        commands
    }

    /// Reset: Playhead auf 0, alle Cues (inkl. Kinder) → Standby.
    pub fn reset(&mut self) {
        self.cursor = 0;
        for cue in &mut self.cues {
            cue.reset_status_recursive();
            cue.reset_jump_counters();
        }
    }
}
