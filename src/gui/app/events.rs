//! Engine-Events → Cue-Status, Trigger (Uhrzeit, Hotkey …), Live-Daten.

use super::*;

impl ShowApp {
    /// `true`, wenn in irgendeinem Cart ein Cue aktiv ist
    /// (Pre-Wait/Playing/Paused/Post-Wait) – steuert den Repaint-Takt.
    pub fn any_cue_running(&self) -> bool {
        (0..self.carts.cart_count()).any(|i| self.carts.cart(i).running_count() > 0)
    }

    /// Feuert Clock-Trigger (Datum+Uhrzeit one-shot; Uhrzeit+Wochentage
    /// wiederkehrend), deren Zeitpunkt seit der letzten Prüfung erreicht ist.
    pub fn fire_clock_triggers(&mut self) {
        self.fire_clock_triggers_at(std::time::SystemTime::now());
    }

    /// Wie [`Self::fire_clock_triggers`] mit vorgegebener Uhrzeit (Tests).
    /// Feuert genau die Zeitpunkte im Fenster (letzte Prüfung, `now`] – ein
    /// Termin, der beim Öffnen der Show schon vorbei ist, feuert also nicht.
    pub fn fire_clock_triggers_at(&mut self, now: std::time::SystemTime) {
        use crate::core::CueTrigger;
        let Some(last) = self.clock_last_check.replace(now) else {
            return; // erste Prüfung: nur Startpunkt merken
        };
        if now <= last {
            return; // Uhr steht oder wurde zurückgestellt
        }
        // Uhrzeit erreicht = GO auf diesen Cue: Playhead dorthin und GO (mit
        // Kill-Switch/„Vorherige beenden", Playhead rückt weiter). Der Cue
        // darf schon gespielt haben – das Setzen des Playheads macht ihn
        // wieder bereit. Cues anderer Carts starten direkt.
        let due = |t: &CueTrigger| match t {
            CueTrigger::Clock(ct) => ct.next_after(last).is_some_and(|at| at <= now),
            _ => false,
        };
        let mut fire: Vec<(usize, Uuid)> = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if cue.triggers.iter().any(due) {
                    fire.push((ci, cue.id));
                }
            }
        }
        for (ci, id) in fire {
            let index = self.carts.cart(ci).index_of_id(id);
            match index {
                Some(index) if ci == self.carts.active_index() => {
                    let running = self.carts.active().cues()[index].status.is_active();
                    if !running {
                        self.carts.set_cursor(index);
                        self.go_now();
                    }
                }
                _ => {
                    let cmds = self.carts.cart_mut(ci).trigger_id(id);
                    self.dispatch(cmds);
                }
            }
        }
    }

    /// Feuert Timecode-/MIDI-/Hotkey-/OSC-Trigger, die `match` erfüllen – in
    /// dem Cart, zu dem der Cue gehört.
    pub fn fire_matching_triggers(&mut self, pred: impl Fn(&crate::core::CueTrigger) -> bool) {
        let mut fire: Vec<(usize, Uuid)> = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if cue.triggers.iter().any(&pred) {
                    fire.push((ci, cue.id));
                }
            }
        }
        for (ci, id) in fire {
            let cmds = self.carts.cart_mut(ci).trigger_id(id);
            self.dispatch(cmds);
        }
    }

    /// Pollt Engine-Events. Rückgabe: `true`, wenn mindestens ein Event anlag
    /// (dann ist ein sofortiges Repaint sinnvoll – siehe `update`).
    pub fn poll_engine_events(&mut self) -> bool {
        let mut got_event = false;
        if self
            .panic_deadline
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            self.panic_now();
        }
        self.finish_selected_panic();
        while let Some(event) = self.engine.try_recv_event() {
            got_event = true;
            if let EngineEvent::Started { cue_id, .. }
            | EngineEvent::Finished { cue_id }
            | EngineEvent::PostWaitElapsed { cue_id } = &event
            {
                if self.panic_fade_ids.contains(cue_id) {
                    continue;
                }
                self.loaded_cues.remove(cue_id);
            }
            if let EngineEvent::Loaded { cue_id } = &event {
                self.loaded_cues.insert(*cue_id);
            }
            if let EngineEvent::Unloaded { cue_id } = &event {
                self.loaded_cues.remove(cue_id);
            }
            // Ein Load-Cue hält nur bis zum Start fest (wie QLab).
            if let EngineEvent::Started { cue_id, .. } = &event {
                self.pinned_loads.remove(cue_id);
            }
            match event {
                EngineEvent::Started { cue_id, duration } => {
                    // Auto-Follow feuert beim Start.
                    self.apply_status_with_follow(cue_id, CueStatus::Playing);
                    self.note_started(cue_id);
                    if let Some(d) = duration {
                        self.media_durations.insert(cue_id, d);
                    }
                    let (number, name) = self.cue_label(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueStarted {
                        id: cue_id,
                        number,
                        name,
                    });
                    self.remote_dirty = true;
                }
                EngineEvent::Paused { cue_id } => {
                    self.apply_status(cue_id, CueStatus::Paused);
                    self.note_paused(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CuePaused { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::Resumed { cue_id } => {
                    self.apply_status(cue_id, CueStatus::Playing);
                    self.note_resumed(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueResumed { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::Finished { cue_id } => {
                    // Post-Wait-Phase oder direkt Completed (je nach Cue).
                    // Über alle Carts gesucht (Engine-Events betreffen auch
                    // Cues in nicht-aktiven Carts).
                    let post_wait = self
                        .carts
                        .find_cue_any(cue_id)
                        .map(|c| c.post_wait)
                        .unwrap_or_default();
                    let target = if post_wait > Duration::ZERO {
                        CueStatus::PostWait
                    } else {
                        CueStatus::Completed
                    };
                    self.apply_status_with_follow(cue_id, target);
                    if target == CueStatus::Completed {
                        self.note_finished(cue_id);
                    }
                    self.broadcast_remote_event(RemoteEvent::CueFinished { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::PostWaitElapsed { cue_id } => {
                    self.apply_status_with_follow(cue_id, CueStatus::Completed);
                    self.note_finished(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueFinished { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::FrameHeld { cue_id } => {
                    self.holding.insert(cue_id);
                    self.remote_dirty = true;
                }
                EngineEvent::HoldEnded { cue_id } => {
                    self.holding.remove(&cue_id);
                    self.remote_dirty = true;
                }
                EngineEvent::Stopped { cue_id } => {
                    self.apply_status(cue_id, CueStatus::Stopped);
                    self.note_finished(cue_id);
                    self.broadcast_remote_event(RemoteEvent::CueStopped { id: cue_id });
                    self.remote_dirty = true;
                }
                EngineEvent::AudioOutputChanged { device } => {
                    self.audio_output = device;
                }
                EngineEvent::Error { cue_id, message } => {
                    if let Some(id) = cue_id {
                        // Mit Follow: ein kaputtes Kind einer Play-through-Gruppe
                        // wird übersprungen, statt die Gruppe anzuhalten.
                        self.apply_status_with_follow(id, CueStatus::Error);
                        self.note_finished(id);
                        self.broadcast_remote_event(RemoteEvent::CueError {
                            id,
                            message: message.clone(),
                        });
                    }
                    self.last_error = Some(message);
                    self.remote_dirty = true;
                }
                EngineEvent::HtmlLoaded { cue_id } => {
                    tracing::debug!(%cue_id, "html5 webview instance loaded");
                }
                EngineEvent::JsExecuted { cue_id, at, .. } => {
                    tracing::debug!(%cue_id, ?at, "js executed in webview");
                }
                EngineEvent::JsonReceived { target, at, .. } => {
                    tracing::debug!(%target, ?at, "json payload pushed to webview");
                }
                EngineEvent::SlideChanged { cue_id, index, at } => {
                    tracing::debug!(%cue_id, index, ?at, "slideshow changed slide");
                }
                // Spulen (Seek): elapsed-Uhr an die Sprungposition hängen.
                // Neuer Durchlauf: Uhr auf den Anfang des Mediums (Active Cues
                // zählen bei Loops den Durchlauf, ohne über viele Runden zu driften).
                EngineEvent::LoopIteration { cue_id, .. } => {
                    if self.started_at.contains_key(&cue_id) {
                        self.banked.insert(cue_id, Duration::ZERO);
                        self.started_at.insert(cue_id, Instant::now());
                    }
                }
                EngineEvent::TimecodeJump { cue_id, to, .. } => {
                    if self
                        .carts
                        .find_cue_any(cue_id)
                        .map(|c| c.status.is_active())
                        .unwrap_or(false)
                    {
                        self.banked.insert(cue_id, to);
                        if self.started_at.contains_key(&cue_id) {
                            self.started_at.insert(cue_id, Instant::now());
                        }
                    }
                }
                // Informative Events (V1 ohne UI-Anzeige, über Events abgedeckt).
                EngineEvent::Position { .. }
                | EngineEvent::FadeProgress { .. }
                | EngineEvent::FrameDrop { .. }
                | EngineEvent::Loaded { .. }
                | EngineEvent::Unloaded { .. }
                | EngineEvent::StageConfigured { .. }
                | EngineEvent::Pong(_) => {}
            }
        }
        got_event
    }

    /// Wendet einen Status an (State-Machine validiert; Fehler werden geloggt,
    /// nie gepanict – Live-Betrieb).
    pub(super) fn apply_status(&mut self, cue_id: Uuid, status: CueStatus) {
        if let Err(err) = self.carts.set_status(cue_id, status) {
            tracing::warn!(%cue_id, %err, "status update rejected by state machine");
        }
    }

    /// Status anwenden + Auto-Follow („Cue Sequences": bei `Completed`
    /// feuert der nächste Cue, wenn dieser auf Auto-Follow steht).
    pub(super) fn apply_status_with_follow(&mut self, cue_id: Uuid, status: CueStatus) {
        // Vorschau (V): Status ja, Auto-Continue/-Follow nein.
        if self.is_previewing(cue_id) {
            if !status.is_active() {
                self.previewing.remove(&cue_id);
            }
            if let Err(err) = self.carts.set_status(cue_id, status) {
                tracing::warn!(%cue_id, %err, "status update rejected by state machine");
            }
            return;
        }
        let (result, follow_commands) = self.carts.set_status_with_follow(cue_id, status);
        if let Err(err) = result {
            tracing::warn!(%cue_id, %err, "status update rejected by state machine");
        }
        self.dispatch(follow_commands);
    }

    /// Startdaten live senden: Ist die letzte Eingabe in den Startdaten eines
    /// Cues (HTML oder Gruppe) [`DATA_EDIT_SETTLE`] her und das JSON gültig,
    /// bekommen alle laufenden HTML-Cues darin ihre neuen Daten (PushJson).
    pub fn flush_data_edits(&mut self) {
        if self.data_edits.is_empty() {
            return;
        }
        let due: Vec<Uuid> = self
            .data_edits
            .iter()
            .filter(|(_, at)| at.elapsed() >= DATA_EDIT_SETTLE)
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.data_edits.remove(&id);
            self.send_live_data(id);
        }
    }

    /// Startdaten von `id` sofort an alle laufenden HTML-Cues darin senden
    /// (nur bei gültigem JSON). Rückgabe: Anzahl erreichter HTML-Cues.
    pub fn send_live_data(&mut self, id: Uuid) -> usize {
        let valid = self.carts.find_cue_any(id).is_some_and(|c| {
            c.data_json_text.trim().is_empty()
                || serde_json::from_str::<serde_json::Value>(&c.data_json_text).is_ok()
        });
        if !valid {
            return 0;
        }
        let commands: Vec<EngineCommand> = (0..self.carts.cart_count())
            .flat_map(|i| self.carts.cart(i).live_data_pushes(id))
            .collect();
        let count = commands.len();
        self.dispatch(commands);
        count
    }
}
