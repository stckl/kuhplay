//! Status-Feedback der Engine: Übergänge, Auto-Continue/Follow, Gruppen-Fortschritt.

use super::*;

impl CueList {
    /// Setzt den Status eines Cues (State-Machine wird erzwungen).
    /// Bei Children wird nach dem Update die Eltern-Gruppe geprüft
    /// (Close-if-done bzw. Loop-Re-Arm).
    pub fn set_status(&mut self, id: Uuid, status: CueStatus) -> ShowResult<()> {
        // `Stopped` der alten Instanz eines per GO neu gestarteten Cues.
        if status == CueStatus::Stopped && self.restarted.remove(&id) {
            return Ok(());
        }
        let parent_group = {
            let cue = self
                .find_cue_mut(id)
                .ok_or_else(|| ShowError::CueNotFound(id.to_string()))?;
            // Verspätete Fertig-Meldung (z. B. `PostWaitElapsed` nach
            // `Finished`) für einen Cue, der inzwischen wieder bereit ist –
            // etwa ein Gruppen-Kind nach dem Re-Arm der Wiederholung: ignorieren,
            // sonst gilt er als gespielt und die Gruppe startet das nächste Kind.
            if status == CueStatus::Completed && cue.status == CueStatus::Standby {
                return Ok(());
            }
            cue.transition_status(status)?;
            cue.parent_group
        };
        if let Some(group_id) = parent_group {
            self.close_group_if_done(group_id);
        }
        Ok(())
    }

    /// Wie [`CueList::set_status`], triggert aber zusätzlich die
    /// Continue-Modi am richtigen Zeitpunkt:
    /// * **Auto-Follow** feuert den nächsten Cue, sobald dieser Cue **startet**
    ///   (`Playing` nach Pre-Wait) – „starts as soon as this cue starts".
    /// * **Auto-Continue** feuert den nächsten Cue, wenn dieser Cue
    ///   **abgeschlossen** ist (`Completed` inkl. Post-Wait) –
    ///   „starts when this cue completes".
    ///
    /// Rückgabe: Status-Ergebnis + die dabei erzeugten Engine-Commands.
    pub fn set_status_with_follow(
        &mut self,
        id: Uuid,
        status: CueStatus,
    ) -> (ShowResult<()>, Vec<EngineCommand>) {
        // Nur bei echter Statusänderung folgen: `transition_status` ist idempotent
        // (same→same = Ok ohne Änderung). Ohne diese Prüfung feuert z. B. bei
        // Post-Wait 0 sowohl `Finished` (→ Completed) als auch `PostWaitElapsed`
        // (→ Completed) und der Folge-Cue würde doppelt gefeuert (Review B6).
        let prev = self.find_cue(id).map(|c| c.status);
        let result = self.set_status(id, status);
        let changed = result.is_ok() && prev.is_some_and(|p| p != status);
        let mut commands = Vec::new();
        // Kinder einer Sequential/Shuffle-Gruppe folgen der Gruppe, nicht der Liste.
        let sequence = self.find_cue(id).and_then(|c| c.parent_group).filter(|g| {
            self.find_cue(*g)
                .is_some_and(|g| matches!(g.group_mode, GroupMode::Sequential | GroupMode::Shuffle))
        });
        let follow = changed
            && sequence.is_none()
            && self
                .find_cue(id)
                .map(|c| match status {
                    CueStatus::Playing => c.continue_mode == ContinueMode::AutoFollow,
                    CueStatus::Completed => c.continue_mode == ContinueMode::AutoContinue,
                    _ => false,
                })
                .unwrap_or(false);
        if follow {
            if let Some(outcome) = self.go() {
                commands = outcome.commands;
            }
        } else if changed && matches!(status, CueStatus::Completed | CueStatus::Error) {
            // Kind fertig → Gruppe weiterschalten (Play through: nächstes Kind,
            // bei Wiederholung nach dem Re-Arm wieder das erste; verschachtelte
            // Gruppen melden sich danach bei ihrer Eltern-Gruppe). Ein Kind mit
            // Fehler (z. B. Datei fehlt) wird gestoppt und übersprungen – sonst
            // bliebe die Gruppe stehen und im Live-Betrieb passierte nichts.
            if let Some(group_id) = self.find_cue(id).and_then(|c| c.parent_group) {
                if status == CueStatus::Error {
                    commands.push(EngineCommand::Stop { cue_id: id });
                }
                self.advance_group(group_id, &mut commands);
            }
        }
        (result, commands)
    }

    /// Ein Kind der Gruppe `group_id` ist fertig: Play-through-Gruppen starten
    /// das nächste Kind, fertige Gruppen schließen ab. Ist die Gruppe damit
    /// selbst fertig und Kind einer Gruppe (verschachtelt), geht es dort weiter.
    pub(super) fn advance_group(&mut self, group_id: Uuid, commands: &mut Vec<EngineCommand>) {
        let mut current = group_id;
        // Schutz gegen kaputte Eltern-Verweise (Zyklen): max. Tiefe.
        for _ in 0..32 {
            let Some(group) = self.find_cue(current) else {
                return;
            };
            let through = matches!(group.group_mode, GroupMode::Sequential | GroupMode::Shuffle)
                && !group.group_go_per_child;
            if through {
                self.group_step(current, commands);
            }
            self.close_group_if_done(current);
            // Nach dem Re-Arm einer Wiederholung gleich mit dem ersten Kind weiter.
            if through {
                let idle = self.find_cue(current).is_some_and(|g| {
                    g.status == CueStatus::Playing
                        && !g.children.iter().any(|c| c.status.is_active())
                });
                if idle {
                    self.group_step(current, commands);
                }
            }
            let Some(group) = self.find_cue(current) else {
                return;
            };
            if !matches!(group.status, CueStatus::Completed | CueStatus::Error) {
                return;
            }
            let Some(parent) = group.parent_group else {
                return;
            };
            current = parent;
        }
    }

    /// Triggert den Cue an `index` (Dispatch wie in [`CueList::go`], aber ohne
    /// Cursor-/Selektions-Update – für Auto-Continue-Ketten ab Mit-Cue).
    pub(super) fn trigger_at(&mut self, index: usize, commands: &mut Vec<EngineCommand>) {
        let cue_type = self.cues[index].cue_type;
        let group_mode = self.cues[index].group_mode;
        match cue_type {
            CueType::Group => self.go_group(index, group_mode, commands),
            CueType::Control => self.go_control(index, commands),
            _ => self.go_single(index, commands),
        }
    }

    /// Follow-Kette ab Cue `index`: feuert den nächsten armed Standby-Cue, solange
    /// der aktuelle Cue seine Folge selbst feuert – `Completed` + AutoContinue bzw.
    /// `Playing` + AutoFollow. Läuft synchron in der Liste, weil Sofort-Cues
    /// (Memo/MIDI/Network/Light/Companion) kein Engine-Event erzeugen (Review B7)
    /// und weil `go()` den Status Playing schon direkt setzt (das spätere
    /// Engine-`Started`-Event ist dann keine Statusänderung mehr und feuert dank
    /// der Änderungsprüfung in `set_status_with_follow` nicht doppelt, Review B6).
    /// Schutz vor Endlosketten: max. 100 Verkettungen.
    /// Rückgabe: Index des letzten per Kette gefeuerten Cues (für den Playhead).
    pub(super) fn continue_chain_from(
        &mut self,
        index: usize,
        commands: &mut Vec<EngineCommand>,
    ) -> Option<usize> {
        self.continue_chain_until(index, usize::MAX, commands)
    }

    /// Wie [`Self::continue_chain_from`], feuert aber nur Cues vor `limit`
    /// (Loop-Sprung: die Kette endet vor dem Sprung-Cue).
    pub(super) fn continue_chain_until(
        &mut self,
        index: usize,
        limit: usize,
        commands: &mut Vec<EngineCommand>,
    ) -> Option<usize> {
        const MAX_CHAIN: usize = 100;
        let mut current = index;
        let mut last_fired: Option<usize> = None;
        for _ in 0..MAX_CHAIN {
            let Some(cue) = self.cues.get(current) else {
                return last_fired;
            };
            let should_follow = matches!(
                (cue.status, cue.continue_mode),
                (CueStatus::Completed, ContinueMode::AutoContinue)
                    | (CueStatus::Playing, ContinueMode::AutoFollow)
            );
            if !should_follow {
                return last_fired;
            }
            let Some(next) = self
                .cues
                .iter()
                .enumerate()
                .skip(current + 1)
                .find(|(_, c)| c.is_armed && c.status == CueStatus::Standby)
                .map(|(i, _)| i)
                .filter(|&i| i < limit)
            else {
                return last_fired;
            };
            self.trigger_at(next, commands);
            last_fired = Some(next);
            match self.cues[next].status {
                // Folge-Cue läuft oder ist sofort fertig → Kette läuft weiter.
                CueStatus::Playing | CueStatus::Completed => current = next,
                _ => return last_fired,
            }
        }
        last_fired
    }

    /// Schließt eine Gruppe, wenn alle getriggerten Kinder abgeschlossen
    /// sind. Gruppen mit Wiederholung armen ihre Kinder erneut, bis die
    /// Iterationen aufgebraucht sind.
    pub(super) fn close_group_if_done(&mut self, group_id: Uuid) {
        let Some(group) = self.find_cue(group_id) else {
            return;
        };
        // Unarmed Standby-Kinder blockieren nicht (nie getriggert).
        let mut triggered = group
            .children
            .iter()
            .filter(|c| c.status != CueStatus::Standby || c.is_armed)
            .peekable();
        // Kinder mit Fehler zählen als fertig (übersprungen), sonst bliebe die
        // Gruppe für immer „Playing" stehen.
        let done = |c: &Cue| matches!(c.status, CueStatus::Completed | CueStatus::Error);
        if triggered.peek().is_none() || !triggered.all(done) {
            return;
        }
        // Ist in dieser Runde jedes Kind fehlgeschlagen, nicht wiederholen –
        // eine Endlosschleife aus lauter Fehlern hilft niemandem.
        let any_ok = group
            .children
            .iter()
            .any(|c| c.status == CueStatus::Completed);

        // Wiederholung (Sequential/Shuffle mit Repeat): Kinder erneut armen,
        // bis die Iterationen aufgebraucht sind.
        let repeats = matches!(group.group_mode, GroupMode::Sequential | GroupMode::Shuffle)
            && group.status == CueStatus::Playing
            && any_ok
            && group.group_iterations_done + 1 < group.loop_mode.total_iterations();
        let Some(group) = self.find_cue_mut(group_id) else {
            return;
        };
        if repeats {
            for child in &mut group.children {
                if done(child) {
                    // Rekursiv: verschachtelte Gruppen samt Kindern neu armen.
                    child.reset_status_recursive();
                }
            }
            group.group_iterations_done += 1;
            group.group_play_order = play_order(group, group.group_iterations_done);
            // Ein GO pro Kind: Playhead zurück auf die Gruppe.
            if group.group_go_per_child {
                if let Some(index) = self.index_of_id(group_id) {
                    self.cursor = index;
                }
            }
            return;
        }
        if group.status == CueStatus::Playing {
            let _ = group.transition_status(CueStatus::Completed);
        }
    }
}
