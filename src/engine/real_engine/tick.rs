//! Der Engine-Takt: Fortschritt, Fades, Pre-/Post-Wait, Ende-Erkennung, Rendern.

use super::*;

impl RealMediaEngine {
    pub(in crate::engine) fn tick_engine(&mut self) {
        self.poll_preloads();
        let now = self.now();
        let mut out: Vec<EngineEvent> = Vec::new();

        // Fades: Zwischenwerte + Abschluss (linear, dB oder Equal-Power).
        let mut fades_done: Vec<(Uuid, FadeParam)> = Vec::new();
        for ((target, param), fade) in &mut self.fades {
            let elapsed = now.saturating_sub(fade.started_at);
            let progress = if fade.duration.is_zero() {
                1.0
            } else {
                (elapsed.as_secs_f32() / fade.duration.as_secs_f32()).clamp(0.0, 1.0)
            };
            let value = match fade.curve {
                FadeCurve::Linear => fade.from + (fade.target - fade.from) * progress,
                FadeCurve::Decibel => {
                    let from_db = linear_to_db_clamped(fade.from);
                    let to_db = linear_to_db_clamped(fade.target);
                    db_to_linear(from_db + (to_db - from_db) * progress)
                }
                // Equal-Power für Crossfade-Ton: cos(t·π/2) abwärts, sin(t·π/2) aufwärts.
                FadeCurve::EqualPowerDown => {
                    fade.target
                        + (fade.from - fade.target) * (progress * std::f32::consts::FRAC_PI_2).cos()
                }
                FadeCurve::EqualPowerUp => {
                    fade.from
                        + (fade.target - fade.from) * (progress * std::f32::consts::FRAC_PI_2).sin()
                }
            };
            if value != fade.last_value {
                fade.last_value = value;
                self.pending_fade_values
                    .push((*target, fade.fade_cue, *param, value));
                out.push(EngineEvent::FadeProgress {
                    cue_id: fade.fade_cue,
                    param: *param,
                    value,
                });
            }
            if progress >= 1.0 {
                fades_done.push((*target, *param));
            }
        }
        // Erst die Werte anwenden (Endwert sitzt), dann abrechnen:
        // Stop-when-done stoppt das Ziel, bevor Finished gemeldet wird.
        let pending_fades = std::mem::take(&mut self.pending_fade_values);
        for (target, _fade_cue, param, value) in pending_fades {
            self.apply_fade_value(target, param, value);
        }
        // settle_fade meldet direkt – Progress-Events vorher raus (Reihenfolge).
        for event in out.drain(..) {
            self.emit(event);
        }
        for (target, param) in fades_done {
            if let Some(fade) = self.fades.remove(&(target, param)) {
                self.settle_fade(fade.fade_cue, true);
            }
        }

        // Playbacks: Pre-Wait → Laufend → Loops/Slices → Finished → Post-Wait.
        let mut finished_now = Vec::new();
        let mut post_wait_elapsed = Vec::new();
        let mut html_starts: Vec<(Uuid, HtmlSource, Option<String>, u32)> = Vec::new();
        let mut restarts: Vec<Uuid> = Vec::new();
        // Backend-Startfehler (werden nach dem Loop gemeldet/gemeldet+entfernt).
        let mut start_errors: Vec<(Uuid, String)> = Vec::new();

        let active_ids: Vec<Uuid> = self.active.keys().copied().collect();
        for cue_id in active_ids {
            let Some(playback) = self.active.get_mut(&cue_id) else {
                continue;
            };
            // Post-Wait-Phase nach Finished.
            if let Some(finished_at) = playback.finished_at {
                if !playback.post_wait_done && now.saturating_sub(finished_at) >= playback.post_wait
                {
                    playback.post_wait_done = true;
                    post_wait_elapsed.push(cue_id);
                }
                continue;
            }
            // Pre-Wait-Phase.
            if playback.started_at.is_none() && playback.paused_since.is_none() {
                if now.saturating_sub(playback.received_at) >= playback.pre_wait {
                    playback.started_at = Some(now);
                    let kind = playback.kind.clone();
                    let path = playback.path.clone();
                    let route = playback.route;
                    // `seek_base`: vor dem Start vorgemerkter Seek (sonst 0).
                    let offset = playback.plan_offset.first().copied().unwrap_or_default()
                        + playback.in_at.unwrap_or(Duration::ZERO)
                        + playback.seek_base;
                    match &mut playback.kind {
                        PlaybackKind::Audio | PlaybackKind::Video => {
                            match Self::start_media_backend(
                                &mut self.audio,
                                &mut self.video,
                                &mut self.audio_broken_reported,
                                cue_id,
                                &kind,
                                &path,
                                offset,
                                route,
                            ) {
                                Ok(media_duration) => {
                                    if playback.media_duration.is_none() {
                                        playback.media_duration = media_duration;
                                    }
                                    self.audio_voices.lock_safe().insert(cue_id);
                                    // Vor dem Start gesetzte Lautstärke (Cue-Volume,
                                    // Fade-In ab 0) gleich übernehmen – sonst startet
                                    // die Stimme einen Tick lang mit voller Lautstärke.
                                    if let (Some(audio), Some(volume)) =
                                        (self.audio.as_mut(), self.current_volumes.get(&cue_id))
                                    {
                                        audio.set_volume(cue_id, *volume);
                                    }
                                }
                                // Fehler: nach dem Loop melden + Playback entfernen.
                                Err(message) => start_errors.push((cue_id, message)),
                            }
                        }
                        PlaybackKind::Html(source) => {
                            html_starts.push((
                                cue_id,
                                source.clone(),
                                playback.stage.clone(),
                                playback.layer,
                            ));
                        }
                        PlaybackKind::SlideShow(state) => {
                            state.index = 0;
                            state.started_at = now;
                            state.slide_started = now;
                            state.crossfade = None;
                            state.next_advance_at = if state.show.auto_advance {
                                Some(now + state.show.hold_at(0))
                            } else {
                                None
                            };
                            out.push(EngineEvent::SlideChanged {
                                cue_id,
                                index: 0,
                                at: now,
                            });
                            if let Some(frame) = state.frames.first().cloned() {
                                self.frames.lock_safe().insert(cue_id, frame);
                            }
                        }
                        // Wait-Cue: kein Backend-Start, Position läuft über die Wanduhr.
                        PlaybackKind::Wait => {}
                    }
                    // Started erst nach Backend-Start: Medien-Dauer ist dann bekannt.
                    out.push(EngineEvent::Started {
                        cue_id,
                        duration: playback.media_duration,
                    });
                } else {
                    continue;
                }
            }
            // Pausiert → nichts zu tun.
            if playback.paused_since.is_some() {
                continue;
            }

            let unit = playback.current_unit();
            let position = Self::position_of(&self.audio, &self.video, playback, cue_id, now);
            out.push(EngineEvent::Position {
                cue_id,
                position: position.min(unit),
            });

            // Diashow: Auto-Advance + Frame-Update.
            if matches!(playback.kind, PlaybackKind::SlideShow(_)) {
                let mut state = match &mut playback.kind {
                    PlaybackKind::SlideShow(state) => state.clone(),
                    _ => unreachable!(),
                };
                Self::tick_slideshow(&self.events, &self.frames, cue_id, &mut state, now);
                if let PlaybackKind::SlideShow(s) = &mut playback.kind {
                    *s = state;
                }
                Self::mark_stage_dirty(&mut self.compositor, playback);
            }

            // Einheiten-Ende: Position ≥ Unit ODER Backend-EOF.
            let eof = Self::backend_eof(&self.audio, &self.video, playback, cue_id);
            let media_kind = matches!(playback.kind, PlaybackKind::Audio | PlaybackKind::Video);
            if position >= unit || (eof && media_kind) {
                if !playback.plan.is_empty() {
                    playback.plan_index += 1;
                    playback.iterations_done += 1;
                    if playback.plan_index >= playback.plan.len() {
                        playback.finished_at = Some(now);
                        finished_now.push(cue_id);
                        if playback.post_wait.is_zero() {
                            post_wait_elapsed.push(cue_id);
                        }
                    } else {
                        playback.restart_unit(now);
                        restarts.push(cue_id);
                        out.push(EngineEvent::LoopIteration {
                            cue_id,
                            iteration: playback.iterations_done,
                        });
                    }
                } else {
                    // HTML5 mit Dauer: erst die Out-Animation des Templates
                    // (Trigger „out"), fertig erst danach – wie beim Stop.
                    if matches!(playback.kind, PlaybackKind::Html(_)) {
                        if let Some(html) = self.html.get_mut(&cue_id) {
                            if html.closing_since.is_some() {
                                continue;
                            }
                            if html.loaded {
                                if let Some(webview) = &mut html.webview {
                                    if webview.trigger("out", serde_json::Value::Null).is_ok() {
                                        html.closing_since = Some(now);
                                        html.finish_on_close = true;
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                    let total = playback.loop_mode.total_iterations();
                    if playback.loop_mode.is_infinite() || playback.iterations_done + 1 < total {
                        playback.iterations_done += 1;
                        playback.restart_unit(now);
                        restarts.push(cue_id);
                        out.push(EngineEvent::LoopIteration {
                            cue_id,
                            iteration: playback.iterations_done,
                        });
                    } else {
                        playback.finished_at = Some(now);
                        finished_now.push(cue_id);
                        if playback.post_wait.is_zero() {
                            post_wait_elapsed.push(cue_id);
                        }
                    }
                }
            }
        }

        // Backend-Startfehler: Playback entfernen + Error-Event (nach dem Loop,
        // damit keine Borrows von `active` mehr leben).
        for (cue_id, message) in start_errors {
            self.active.remove(&cue_id);
            self.chasing.remove(&cue_id);
            out.push(EngineEvent::Error {
                cue_id: Some(cue_id),
                message,
            });
        }

        // Loop-Neustarts im Backend (nach dem Iterations-Loop, Borrows frei).
        for cue_id in restarts {
            if let Some(playback) = self.active.get(&cue_id) {
                Self::restart_backend(&mut self.audio, &mut self.video, cue_id, playback);
                Self::mark_stage_dirty(&mut self.compositor, playback);
            }
        }

        // WebView-Instanzen aktivieren: echtes Subprocess-Backend, wenn das
        // Binary verfügbar ist, sonst virtueller Fallback.
        for (cue_id, source, stage, _layer) in html_starts {
            let webview = self.renderer_bin.as_deref().and_then(
                |bin| match WebviewInstance::spawn(bin, cue_id, &source) {
                    Ok(instance) => Some(instance),
                    Err(err) => {
                        warn!(%cue_id, %err, "webview spawn fehlgeschlagen – virtueller Fallback");
                        None
                    }
                },
            );
            self.html.insert(
                cue_id,
                ActiveHtml {
                    stage,
                    webview,
                    // Snapshots erst nach bestätigtem Load anfordern.
                    next_snapshot_at: None,
                    snapshot_failures: 0,
                    snapshot_pending_since: None,
                    loaded: false,
                    pending_data: self.pending_html_data.remove(&cue_id).unwrap_or_default(),
                    closing_since: None,
                    finish_on_close: false,
                },
            );
            out.push(EngineEvent::HtmlLoaded { cue_id });
        }
        self.video.tick_seeks();
        // WebView-Snapshots anfordern (Compositing) und Events pollen.
        // Fehler werden als Engine-Events gemeldet; Erfolgs-Bestätigungen
        // werden bereits beim Command emittiert.
        let mut closing_done: Vec<Uuid> = Vec::new();
        for (cue_id, html) in &mut self.html {
            let Some(webview) = &mut html.webview else {
                continue;
            };
            if html
                .closing_since
                .is_some_and(|since| now.saturating_sub(since) >= HTML_OUT_TIMEOUT)
            {
                closing_done.push(*cue_id);
            }
            // Fälligen Snapshot anfordern (nach Load). Bei Fehlern kein
            // dauerhaftes Stoppen, sondern Backoff – sonst friert das HTML
            // nach ein paar Snapshot-Fehlern ein (z. B. Offscreen-Fenster).
            let snapshot_free = html
                .snapshot_pending_since
                .is_none_or(|since| now.saturating_sub(since) >= WEBVIEW_SNAPSHOT_TIMEOUT);
            if let Some(due) = html.next_snapshot_at.filter(|_| snapshot_free) {
                if now >= due {
                    html.snapshot_pending_since = Some(now);
                    let (w, h) = match &html.stage {
                        Some(stage) => canvas_size(&self.stages, stage),
                        None => WEBVIEW_SNAPSHOT_DEFAULT,
                    };
                    if let Err(err) = webview.request_snapshot(w, h) {
                        warn!(%cue_id, %err, "webview snapshot request fehlgeschlagen");
                        html.snapshot_failures += 1;
                    }
                    let interval = if html.snapshot_failures > 0 {
                        WEBVIEW_SNAPSHOT_RETRY_INTERVAL
                    } else {
                        WEBVIEW_SNAPSHOT_INTERVAL
                    };
                    html.next_snapshot_at = Some(now + interval);
                }
            }
            while let Some(event) = webview.poll_event() {
                match event {
                    crate::engine::webview_backend::WebviewEvent::Frame {
                        width,
                        height,
                        rgba,
                    } => {
                        html.snapshot_failures = 0;
                        html.snapshot_pending_since = None;
                        let frame = Arc::new(VideoFrame::new(width, height, rgba));
                        self.frames.lock_safe().insert(*cue_id, frame);
                    }
                    crate::engine::webview_backend::WebviewEvent::Loaded => {
                        // Erst nach bestätigtem Load Snapshots anfordern.
                        if html.next_snapshot_at.is_none() {
                            html.next_snapshot_at = Some(now);
                        }
                        // Gepufferte Daten zustellen, dann Trigger „in".
                        if !html.loaded {
                            html.loaded = true;
                            for payload in std::mem::take(&mut html.pending_data) {
                                let _ = webview.push_json(&payload);
                            }
                            let _ = webview.trigger("in", serde_json::Value::Null);
                        }
                    }
                    crate::engine::webview_backend::WebviewEvent::TriggerDone(name) => {
                        if name == "out" && html.closing_since.is_some() {
                            closing_done.push(*cue_id);
                        }
                    }
                    crate::engine::webview_backend::WebviewEvent::Error(message) => {
                        if message.starts_with("snapshot:") {
                            html.snapshot_pending_since = None;
                            // Snapshot-Fehler: einmal melden, dann Backoff (Retry).
                            html.snapshot_failures += 1;
                            if html.snapshot_failures == 1 {
                                out.push(EngineEvent::Error {
                                    cue_id: Some(*cue_id),
                                    message,
                                });
                            }
                        } else {
                            out.push(EngineEvent::Error {
                                cue_id: Some(*cue_id),
                                message,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        // Out-Animation fertig (oder Timeout): jetzt wirklich stoppen – bzw.
        // nach abgelaufener Dauer als fertig melden (Gruppen laufen weiter).
        for cue_id in closing_done {
            let finishes = self.html.get(&cue_id).is_some_and(|h| h.finish_on_close);
            if !finishes {
                let _ = self.handle(EngineCommand::Stop { cue_id });
                continue;
            }
            // Letztes Bild kurz halten, bis der nächste Inhalt da ist.
            self.hold_html_frame(cue_id);
            self.html.remove(&cue_id);
            if let Some(playback) = self.active.remove(&cue_id) {
                self.frames.lock_safe().remove(&cue_id);
                self.opacities.lock_safe().remove(&cue_id);
                self.drop_fades_on(cue_id);
                self.current_volumes.remove(&cue_id);
                Self::mark_stage_dirty(&mut self.compositor, &playback);
            }
            out.push(EngineEvent::Finished { cue_id });
            out.push(EngineEvent::PostWaitElapsed { cue_id });
        }
        // Script-Cues: WebView-Events pollen – nach Loaded/Fehler ist das
        // Script fertig → Finished + PostWaitElapsed (Cue endet).
        let script_ids: Vec<Uuid> = self.scripts.keys().copied().collect();
        for cue_id in script_ids {
            let mut finish_now = false;
            let mut error: Option<String> = None;
            if let Some(state) = self.scripts.get_mut(&cue_id) {
                while let Some(event) = state.webview.poll_event() {
                    match event {
                        // Review E12: Loaded startet nur die Settle-Frist –
                        // asynchrones JS läuft in der Frist weiter, die Instanz
                        // wird erst danach per Drop beendet.
                        crate::engine::webview_backend::WebviewEvent::Loaded => {
                            if state.finish_at.is_none() {
                                state.finish_at = Some(now + script_settle());
                            }
                        }
                        crate::engine::webview_backend::WebviewEvent::Done => finish_now = true,
                        // Späte JS-Events (z. B. asynchrones Script-JS) werden
                        // an die UI durchgereicht, solange die Instanz lebt (E12).
                        crate::engine::webview_backend::WebviewEvent::JsExecuted => {
                            out.push(EngineEvent::JsExecuted {
                                cue_id,
                                script: String::new(),
                                at: now,
                            });
                        }
                        crate::engine::webview_backend::WebviewEvent::Error(msg) => {
                            finish_now = true;
                            error = Some(msg);
                        }
                        _ => {}
                    }
                }
                if !finish_now {
                    if let Some(deadline) = state.finish_at {
                        if now >= deadline {
                            finish_now = true;
                        }
                    }
                }
            }
            if finish_now {
                self.scripts.remove(&cue_id);
                if let Some(message) = error {
                    out.push(EngineEvent::Error {
                        cue_id: Some(cue_id),
                        message: format!("script cue: {message}"),
                    });
                }
                out.push(EngineEvent::Finished { cue_id });
                out.push(EngineEvent::PostWaitElapsed { cue_id });
            }
        }
        // Natürliches Ende: Backends stoppen (Video-Bild + Audio-Voice).
        // Erst halten: Das Stoppen löscht das Bild. Ohne Halten wird die Stage neu
        // aufgebaut, das Bild verschwindet also wirklich.
        for cue_id in &finished_now {
            self.hold_frame_if_wanted(*cue_id);
            if let Some(stage) = self.active.get(cue_id).and_then(|p| p.stage.clone()) {
                self.compositor.mark_dirty(&stage);
            }
        }
        for cue_id in &finished_now {
            self.video.stop(*cue_id);
            if let Some(audio) = self.audio.as_mut() {
                audio.stop_voice(*cue_id);
            }
            self.audio_voices.lock_safe().remove(cue_id);
        }
        for cue_id in finished_now {
            out.push(EngineEvent::Finished { cue_id });
        }
        for cue_id in post_wait_elapsed {
            out.push(EngineEvent::PostWaitElapsed { cue_id });
            self.active.remove(&cue_id);
            self.chasing.remove(&cue_id);
            self.html.remove(&cue_id);
            self.audio_voices.lock_safe().remove(&cue_id);
        }

        self.tick_deferred_stops(now);
        self.release_expired_holds(now);
        self.release_covered_holds();
        self.pause_chasing_when_timecode_stops(now);

        // Compositor: geänderte Stages neu aufbauen.
        self.composite_dirty_stages();
        // Routen neu rendern, deren Stage-Canvas sich geaendert hat.
        self.render_dirty_routes();

        // Decklink: aktuelles Stage-Frame im konfigurierten Takt pushen.
        self.tick_decklink(now);

        for event in out {
            self.emit(event);
        }
    }
}
