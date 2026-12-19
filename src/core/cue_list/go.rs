//! GO und Trigger: Playhead, Einzel-Cues, Gruppen, Timecode, Live-Daten.

use super::*;

impl CueList {
    /// GO: Triggert das nächste armed Standby-Cue ab dem Playhead.
    ///
    /// Der Playhead rückt automatisch weiter. Liefert den
    /// Index des getriggerten Cues und die zu sendenden Engine-Commands.
    /// `None`, wenn kein Cue in Standby ist.
    pub fn go(&mut self) -> Option<GoOutcome> {
        self.go_with(false)
    }

    /// GO des Bedieners (GO-Button, Leertaste): wie [`Self::go`], aber der
    /// nächste armed Cue ab dem Playhead startet auch, wenn er schon gespielt
    /// hat oder noch läuft (dann neu). Nach einem Stop-Cue bleibt der Playhead
    /// auf ihm (nur Cue-Typ Stop) – Stop ist Stop, bis der Playhead woanders
    /// hin gesetzt wird.
    pub fn go_operator(&mut self) -> Option<GoOutcome> {
        self.go_with(true)
    }

    pub(super) fn go_with(&mut self, restart: bool) -> Option<GoOutcome> {
        // Ein GO pro Kind: Playhead auf einer laufenden Gruppe → ihr nächstes Kind.
        if let Some(outcome) = self.go_group_child() {
            return Some(outcome);
        }
        // Nächster armed Cue ab dem Playhead – auch einer, der schon gespielt
        // hat oder noch läuft (zweiter Durchlauf, stehender Text/Bild): der
        // wird neu gestartet. Nur laufende Gruppen bleiben unberührt.
        let index = self
            .cues
            .iter()
            .enumerate()
            .skip(self.cursor)
            .find(|(_, c)| {
                c.is_armed
                    && (c.status == CueStatus::Standby
                        || (restart && !(c.cue_type == CueType::Group && c.status.is_active())))
            })
            .map(|(i, _)| i)?;
        let id = self.cues[index].id;
        let mut commands = Vec::new();
        if self.cues[index].status.is_active() {
            commands.extend(self.stop_running(id));
            self.restarted.insert(id);
        }
        if self.cues[index].status != CueStatus::Standby {
            self.cues[index].reset_status_recursive();
        }
        // Nur der Cue-Typ Stop hält den Playhead an; Control-Cues mit der
        // Aktion Stop steuern andere Cues, der Ablauf geht weiter.
        let is_stop = self.cues[index].cue_type == CueType::Stop;
        self.cursor = index + 1;
        self.select_id(Some(id));

        self.trigger_at(index, &mut commands);
        // Stop ist Stop: der Playhead bleibt auf dem Stop-Cue.
        if restart && is_stop {
            self.cursor = index;
            return Some(GoOutcome { index, commands });
        }
        // Follow-Kette synchron weiterführen, wenn der getriggerte Cue sie selbst
        // anstößt (Sofort-Cue + AutoContinue bzw. Playing + AutoFollow, Review B6/B7).
        // Iterativ mit Guard in continue_chain_from – kein rekursiver Aufruf aus
        // go_single, sonst hebelt der sich selbst aus. Playhead folgt der Kette.
        if let Some(last) = self.continue_chain_from(index, &mut commands) {
            self.cursor = self.cursor.max(last + 1);
        }

        Some(GoOutcome { index, commands })
    }

    /// Wie [`CueList::go`], folgt aber **Auto-Continue-Ketten**
    /// („Cue Sequences"): Hat der getriggerte Cue `AutoContinue`, wird der
    /// nächste Cue sofort mitgetriggert – rekursiv, bis ein Cue ohne
    /// Auto-Continue erreicht ist (Safety-Guard: max. 100 Verkettungen).
    /// Rückgabe: Index des ersten Cues + alle gesammelten Commands.
    pub fn go_chained(&mut self) -> Option<GoOutcome> {
        // GO des Bedieners (siehe `go_operator`). Auto-Continue
        // feuert den Folge-Cue erst, wenn der laufende Cue abgeschlossen ist
        // (inkl. Post-Wait → `set_status_with_follow` bei Completed);
        // Auto-Follow feuert beim Start (Playing). Deshalb hier kein Chaining.
        self.go_operator()
    }

    /// Externer Timecode (LTC/MTC/OSC) erreicht die Liste: alle armed
    /// Standby-Cues mit [`Cue::tc_trigger`] ≤ `tc` feuern
    /// („timecode trigger"). Rückgabe: die dabei erzeugten Engine-Commands.
    /// Top-Level-Cues only (Gruppen-Kinder feuern über ihre Gruppe).
    pub fn receive_timecode(&mut self, tc: Timecode) -> Vec<EngineCommand> {
        let mut indices = Vec::new();
        for (index, cue) in self.cues.iter().enumerate() {
            if !cue.is_armed || cue.status != CueStatus::Standby {
                continue;
            }
            if let Some(trigger) = cue.tc_trigger {
                if tc.reached(trigger) {
                    indices.push(index);
                }
            }
        }
        let mut commands = Vec::new();
        for index in indices {
            // Dispatch wie in go() (Review 11b): Gruppen feuern ihre Kinder.
            self.trigger_at(index, &mut commands);
        }
        commands
    }

    /// GO auf einen bestimmten Cue per Q-Nummer (z. B. „5.1") – für die
    /// Remote-Steuerung. Triggert den Cue direkt (wie die Control-Action
    /// `Start`), ohne den Playhead zu bewegen. Liefert `None`, wenn kein
    /// Cue mit dieser Nummer existiert oder der Cue nicht triggerbar ist
    /// (nicht armed / laufende Gruppe).
    ///
    /// Wie GO: Ein Cue, der schon gespielt hat, gestoppt wurde (Panic) oder
    /// noch läuft, startet neu – sonst ginge ein Zeitplan-Button nur einmal.
    /// Laufende Gruppen bleiben unberührt.
    pub fn go_to_number(&mut self, number: &str) -> Option<GoOutcome> {
        let index = self.find_index_by_number(Some(number))?;
        let mut commands = Vec::new();
        let cue = &self.cues[index];
        if cue.is_armed && cue.status != CueStatus::Standby {
            if cue.cue_type == CueType::Group && cue.status.is_active() {
                return None;
            }
            let id = cue.id;
            if cue.status.is_active() {
                commands.extend(self.stop_running(id));
                self.restarted.insert(id);
            }
            self.cues[index].reset_status_recursive();
        }
        if !self.trigger_by_number(number, &mut commands) {
            return None;
        }
        let id = self.cues[index].id;
        self.select_id(Some(id));
        Some(GoOutcome { index, commands })
    }

    /// Setzt den Armed-Zustand eines Cues per Q-Nummer (Remote-Steuerung).
    /// Rückgabe: `false`, wenn kein Cue mit dieser Nummer existiert.
    pub fn set_armed_by_number(&mut self, number: &str, armed: bool) -> bool {
        match self.find_index_by_number(Some(number)) {
            Some(index) => {
                self.cues[index].is_armed = armed;
                true
            }
            None => false,
        }
    }

    /// Triggert einen einzelnen (Nicht-Group-)Cue.
    pub(super) fn go_single(&mut self, index: usize, commands: &mut Vec<EngineCommand>) {
        {
            // Daten vor dem &mut-Borrow sammeln (Borrow-Checker).
            let fade_group_children: Vec<Uuid> = if self.cues[index].cue_type == CueType::Fade {
                self.cues[index]
                    .fade_target
                    .and_then(|id| self.find_cue(id))
                    .filter(|t| t.cue_type == CueType::Group)
                    .map(|t| {
                        t.children
                            .iter()
                            .filter(|c| c.status.is_active())
                            .map(|c| c.id)
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let cue = &mut self.cues[index];
            // Ungültige Konfiguration (z. B. HTML-Cue ohne Quelle, Data-Cue mit
            // kaputtem JSON) → kontrollierter Error-Zustand, kein Panic.
            if cue.validate_trigger().is_err() {
                let _ = cue.transition_status(CueStatus::Error);
                return;
            }
            let command = cue.build_trigger_command();
            match &command {
                // Sofort-Cues (Stop, leere Container, JSON-Push, Network, MIDI,
                // DMX): direkt abgeschlossen – das Kommando geht an die Engine.
                Some(EngineCommand::StopAll)
                | Some(EngineCommand::PushJson { .. })
                | Some(EngineCommand::SendNetwork { .. })
                | Some(EngineCommand::SendMidi { .. })
                | Some(EngineCommand::SendDmx { .. })
                | Some(EngineCommand::SendHttpPost { .. })
                | None => {
                    let _ = cue.transition_status(CueStatus::Completed);
                }
                Some(_) => {
                    let next = if cue.pre_wait > Duration::ZERO {
                        CueStatus::PreWait
                    } else {
                        CueStatus::Playing
                    };
                    let _ = cue.transition_status(next);
                }
            };
            if let Some(command) = command {
                // Fade auf eine Gruppe: wirkt auf alle laufenden Kinder – pro
                // Kind ein Fade-Kommando mit der ID des Fade-Cues; die Engine
                // zählt mit und meldet Finished erst nach dem letzten Kind.
                let mut group_children_cmds: Vec<EngineCommand> = Vec::new();
                if cue.cue_type == CueType::Fade && !fade_group_children.is_empty() {
                    if let EngineCommand::Fade {
                        from,
                        volume,
                        opacity,
                        duration,
                        curve,
                        stop_when_done,
                        ..
                    } = &command
                    {
                        for child_id in &fade_group_children {
                            group_children_cmds.push(EngineCommand::Fade {
                                cue_id: cue.id,
                                target_cue: Some(*child_id),
                                from: *from,
                                volume: *volume,
                                opacity: *opacity,
                                duration: *duration,
                                curve: *curve,
                                stop_when_done: *stop_when_done,
                            });
                        }
                    }
                }
                if !group_children_cmds.is_empty() {
                    commands.extend(group_children_cmds);
                } else {
                    commands.push(command);
                }
                push_volume_command(cue, commands);
                push_initial_html_data(cue, None, commands);
            }
        }
    }

    /// Triggert einen Group-Cue (Kaskadierung je nach [`GroupMode`]).
    pub(super) fn go_group(
        &mut self,
        index: usize,
        mode: GroupMode,
        commands: &mut Vec<EngineCommand>,
    ) {
        let start = commands.len();
        self.go_group_children(index, mode, commands);
        // Fade-In: die mit dem GO der Gruppe gestarteten Kinder einblenden.
        let fade_in = self.cues[index].group_fade_in;
        if !fade_in.is_zero() {
            let started: Vec<(Uuid, f32)> = commands[start..]
                .iter()
                .filter_map(|c| match c {
                    EngineCommand::Play { cue_id, .. } => Some(*cue_id),
                    _ => None,
                })
                .filter_map(|id| self.find_cue(id).map(|c| (id, c.volume)))
                .collect();
            for (id, volume) in started {
                commands.push(group_fade(id, Some(0.0), volume, 1.0, fade_in, false));
            }
        }
    }

    /// Startet die Kinder einer Gruppe je nach Modus (siehe [`Self::go_group`]).
    pub(super) fn go_group_children(
        &mut self,
        index: usize,
        mode: GroupMode,
        commands: &mut Vec<EngineCommand>,
    ) {
        let group_id = self.cues[index].id;
        match mode {
            GroupMode::Timeline => {
                // Alle armed Kinder werden in EINEM Go getriggert. Timeline
                // staffelt zusätzlich über die individuellen Pre-Waits der
                // Kinder (stecken bereits in den Commands).
                let inherited = self.effective_data(group_id);
                let cue = &mut self.cues[index];
                let mut any_running = false;
                for child in &mut cue.children {
                    if !child.is_armed || child.status != CueStatus::Standby {
                        continue;
                    }
                    child.parent_group = Some(group_id);
                    any_running |= trigger_child(child, inherited.as_ref(), commands);
                }
                let next = if any_running {
                    CueStatus::Playing
                } else {
                    CueStatus::Completed
                };
                let _ = cue.transition_status(next);
                self.close_group_if_done(group_id);
            }
            GroupMode::Sequential | GroupMode::Shuffle => {
                // Die Kinder bleiben in der Gruppe: das GO der Gruppe startet
                // das erste, danach nacheinander (Play through) bzw. je GO das
                // nächste. Shuffle spielt in gemischter Reihenfolge.
                let cue = &mut self.cues[index];
                cue.group_iterations_done = 0;
                cue.group_play_order = play_order(cue, 0);
                let go_per_child = cue.group_go_per_child;
                let _ = cue.transition_status(CueStatus::Playing);
                self.group_step(group_id, commands);
                self.close_group_if_done(group_id);
                // Ein GO pro Kind: Playhead bleibt auf der Gruppe, solange Kinder warten.
                if go_per_child && self.group_has_pending(group_id) {
                    self.cursor = index;
                }
            }
        }
    }

    /// GO auf eine laufende Gruppe mit „ein GO pro Kind" unter dem Playhead:
    /// startet ihr nächstes Kind. Danach wandert der Playhead weiter.
    pub(super) fn go_group_child(&mut self) -> Option<GoOutcome> {
        let index = self.cursor;
        let group = self.cues.get(index)?;
        let id = group.id;
        let stepping = group.cue_type == CueType::Group
            && group.status == CueStatus::Playing
            && group.group_go_per_child
            && matches!(group.group_mode, GroupMode::Sequential | GroupMode::Shuffle);
        if !stepping || !self.group_has_pending(id) {
            return None;
        }
        let mut commands = Vec::new();
        self.group_step(id, &mut commands);
        self.close_group_if_done(id);
        if !self.group_has_pending(id) {
            self.cursor = index + 1;
        }
        self.select_id(Some(id));
        Some(GoOutcome { index, commands })
    }

    /// Wartet in der Gruppe noch ein armed Kind auf seinen Start?
    pub(super) fn group_has_pending(&self, group_id: Uuid) -> bool {
        self.find_cue(group_id).is_some_and(|g| {
            g.status == CueStatus::Playing
                && g.children
                    .iter()
                    .any(|c| c.is_armed && c.status == CueStatus::Standby)
        })
    }

    /// Startet das nächste wartende Kind einer laufenden Sequential/Shuffle-
    /// Gruppe (in Abspielreihenfolge). Play through überspringt sofort fertige
    /// Kinder (Memo, MIDI, …), damit die Kette nicht hängen bleibt.
    pub(super) fn group_step(&mut self, group_id: Uuid, commands: &mut Vec<EngineCommand>) {
        let inherited = self.effective_data(group_id);
        let Some(group) = self.find_cue_mut(group_id) else {
            return;
        };
        if group.status != CueStatus::Playing {
            return;
        }
        let through = !group.group_go_per_child;
        // Play through: immer nur ein Kind zur Zeit.
        if through && group.children.iter().any(|c| c.status.is_active()) {
            return;
        }
        let order = group.group_play_order.clone();
        for id in order {
            let Some(child) = group.children.iter_mut().find(|c| c.id == id) else {
                continue;
            };
            if !child.is_armed || child.status != CueStatus::Standby {
                continue;
            }
            child.parent_group = Some(group_id);
            if trigger_child(child, inherited.as_ref(), commands) || !through {
                return;
            }
        }
    }

    /// Wirksame Startdaten eines Cues: Daten aller Eltern-Gruppen (von außen
    /// nach innen) ergänzt um die eigenen – so stehen z. B. die Daten einer
    /// Pause an der Gruppe, die HTML-Kinder ergänzen nur `layout` o. Ä.
    pub fn effective_data(&self, id: Uuid) -> Option<serde_json::Value> {
        // Kette vom Cue nach außen sammeln, dann von außen nach innen mischen.
        let mut chain = vec![id];
        let mut current = id;
        while let Some((Some(parent), _)) = locate(&self.cues, current) {
            chain.push(parent);
            current = parent;
        }
        chain
            .iter()
            .rev()
            .fold(None, |acc, cid| match self.find_cue(*cid) {
                Some(cue) => merge_data(acc, &cue.data_json_text),
                None => acc,
            })
    }

    /// Live-Update nach einer Daten-Änderung an `id`: für jeden laufenden
    /// HTML-Cue darin (der Cue selbst bzw. alle in der Gruppe) ein `PushJson`
    /// mit seinen wirksamen Daten.
    pub fn live_data_pushes(&self, id: Uuid) -> Vec<EngineCommand> {
        let Some(root) = self.find_cue(id) else {
            return Vec::new();
        };
        let mut running = Vec::new();
        collect_running_html(root, &mut running);
        running
            .into_iter()
            .filter_map(|cid| {
                self.effective_data(cid)
                    .map(|payload| EngineCommand::PushJson {
                        target: cid,
                        payload,
                    })
            })
            .collect()
    }
}
