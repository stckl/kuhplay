//! Engine-Commands ausführen (Play, Stop, Fade, Seek, HTML, Netzwerk …).

use super::*;

impl RealMediaEngine {
    pub(in crate::engine) fn handle_command(&mut self, command: EngineCommand) -> ShowResult<()> {
        let now = self.now();
        match command {
            EngineCommand::Play {
                cue_id,
                path,
                duration,
                pre_wait,
                post_wait,
                loop_mode,
                slices,
                route,
                timecode_in,
                stage,
                layer,
                surface,
                in_point,
                out_point,
            } => {
                debug!(%cue_id, ?path, ?duration, ?stage, layer, "play (real)");
                self.release_held(cue_id);
                for slice in &slices {
                    if let Err(err) = slice.validate() {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message: err.to_string(),
                        });
                        return Ok(());
                    }
                }
                if let Some(route) = &route {
                    if let Err(err) = route.validate() {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message: err.to_string(),
                        });
                        return Ok(());
                    }
                }
                if let Some(surface) = &surface {
                    if let Err(err) = surface.validate() {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message: err.to_string(),
                        });
                        return Ok(());
                    }
                }
                // Audio vs. Video aus dem Medium ableiten: ffprobe findet
                // einen Video-Stream → Video, sonst Audio.
                let kind = match &path {
                    Some(path) if !path.trim().is_empty() => {
                        if crate::engine::video_backend::probe(path).is_ok() {
                            PlaybackKind::Video
                        } else {
                            PlaybackKind::Audio
                        }
                    }
                    _ => PlaybackKind::Audio,
                };
                // Slice-Plan abflachen (Dauer + Startposition pro Segment).
                let mut plan = Vec::new();
                let mut plan_offset = Vec::new();
                for slice in &slices {
                    for _ in 0..slice.play_count.max(1) {
                        plan.push(slice.duration());
                        plan_offset.push(slice.start);
                    }
                }
                if let Some(tc) = timecode_in {
                    self.chasing.insert(cue_id, tc);
                }
                let media_duration = if matches!(kind, PlaybackKind::Video) {
                    path.as_ref()
                        .and_then(|p| crate::engine::video_backend::probe(p).ok())
                        .and_then(|info| info.duration)
                } else {
                    None
                };
                let playback = ActivePlayback {
                    kind,
                    path,
                    route,
                    stage: stage.clone(),
                    layer,
                    surface,
                    received_at: now,
                    pre_wait,
                    started_at: None,
                    accumulated: Duration::ZERO,
                    paused_since: None,
                    in_at: in_point,
                    out_at: out_point,
                    duration: duration.unwrap_or(Duration::ZERO),
                    loop_mode,
                    plan,
                    plan_offset,
                    plan_index: 0,
                    iterations_done: 0,
                    finished_at: None,
                    post_wait,
                    post_wait_done: false,
                    media_duration,
                    seek_base: Duration::ZERO,
                };
                Self::mark_stage_dirty(&mut self.compositor, &playback);
                self.active.insert(cue_id, playback);
            }
            EngineCommand::Wait {
                cue_id,
                duration,
                pre_wait,
                post_wait,
            } => {
                debug!(%cue_id, ?duration, ?pre_wait, ?post_wait, "wait (real)");
                self.active.insert(
                    cue_id,
                    ActivePlayback {
                        kind: PlaybackKind::Wait,
                        path: None,
                        route: None,
                        stage: None,
                        layer: 0,
                        surface: None,
                        in_at: None,
                        out_at: None,
                        received_at: now,
                        pre_wait,
                        started_at: None,
                        accumulated: Duration::ZERO,
                        paused_since: None,
                        duration,
                        loop_mode: LoopMode::Once,
                        plan: Vec::new(),
                        plan_offset: Vec::new(),
                        plan_index: 0,
                        iterations_done: 0,
                        finished_at: None,
                        post_wait,
                        post_wait_done: false,
                        media_duration: None,
                        seek_base: Duration::ZERO,
                    },
                );
            }
            EngineCommand::Pause { cue_id } => {
                if let Some(playback) = self.active.get_mut(&cue_id) {
                    if let Some(start) = playback.started_at {
                        if playback.paused_since.is_none() && playback.finished_at.is_none() {
                            playback.accumulated += now.saturating_sub(start);
                            playback.started_at = None;
                            playback.paused_since = Some(now);
                            match &playback.kind {
                                PlaybackKind::Audio => {
                                    if let Some(audio) = self.audio.as_mut() {
                                        audio.pause(cue_id);
                                    }
                                }
                                PlaybackKind::Video => {
                                    self.video.pause(cue_id);
                                    if let Some(audio) = self.audio.as_mut() {
                                        audio.pause(cue_id);
                                    }
                                }
                                _ => {}
                            }
                            self.emit(EngineEvent::Paused { cue_id });
                        }
                    }
                }
            }
            EngineCommand::Resume { cue_id } => {
                if let Some(playback) = self.active.get_mut(&cue_id) {
                    if let Some(since) = playback.paused_since.take() {
                        playback.started_at = Some(now);
                        // Diashow: Ken Burns / Auto-Advance ab der Pause weiter.
                        if let PlaybackKind::SlideShow(state) = &mut playback.kind {
                            state.shift(now.saturating_sub(since));
                        }
                        match &playback.kind {
                            PlaybackKind::Audio => {
                                if let Some(audio) = self.audio.as_mut() {
                                    audio.resume(cue_id);
                                }
                            }
                            PlaybackKind::Video => {
                                self.video.resume(cue_id);
                                if let Some(audio) = self.audio.as_mut() {
                                    audio.resume(cue_id);
                                }
                            }
                            _ => {}
                        }
                        self.emit(EngineEvent::Resumed { cue_id });
                    }
                }
            }
            EngineCommand::HoldLastFrame { cue_id } => {
                self.hold_on_end.insert(cue_id);
            }
            EngineCommand::StopWhenVisible {
                cue_id,
                stops,
                wait_for_picture,
                fade,
            } => {
                if wait_for_picture {
                    // Bild eines früheren Laufs zählt nicht.
                    self.frames.lock_safe().remove(&cue_id);
                    self.deferred_stops.push(DeferredStop {
                        cue_id,
                        stops,
                        fade,
                    });
                } else {
                    self.end_others(stops, fade);
                }
            }
            EngineCommand::Stop { cue_id } => {
                // HTML5 mit geladener Seite: erst Trigger „out" (Animation),
                // gestoppt wird nach TriggerDone/Timeout – ein zweites Stop
                // (closing läuft schon) beendet sofort.
                if let Some(html) = self.html.get_mut(&cue_id) {
                    if html.closing_since.is_none() && html.loaded {
                        if let Some(webview) = &mut html.webview {
                            if webview.trigger("out", serde_json::Value::Null).is_ok() {
                                html.closing_since = Some(now);
                                return Ok(());
                            }
                        }
                    }
                }
                self.hold_on_end.remove(&cue_id);
                self.release_held(cue_id);
                self.deferred_stops.retain(|d| d.cue_id != cue_id);
                // Script-Cue: WebView-Instanz schließen (Drop killt Subprocess).
                self.scripts.remove(&cue_id);
                self.pending_html_data.remove(&cue_id);
                if let Some(playback) = self.active.remove(&cue_id) {
                    Self::stop_backend(&mut self.audio, &mut self.video, cue_id, &playback);
                    self.audio_voices.lock_safe().remove(&cue_id);
                    self.chasing.remove(&cue_id);
                    self.html.remove(&cue_id);
                    self.drop_fades_on(cue_id);
                    self.current_volumes.remove(&cue_id);
                    self.frames.lock_safe().remove(&cue_id);
                    self.opacities.lock_safe().remove(&cue_id);
                    Self::mark_stage_dirty(&mut self.compositor, &playback);
                    self.emit(EngineEvent::Stopped { cue_id });
                } else if self.cancel_fade_cue(cue_id) {
                    // Laufender Fade-Cue gestoppt: Fades anhalten.
                    self.emit(EngineEvent::Stopped { cue_id });
                }
            }
            EngineCommand::StopAll => {
                self.hold_on_end.clear();
                self.deferred_stops.clear();
                for cue_id in self.held.keys().copied().collect::<Vec<_>>() {
                    self.release_held(cue_id);
                }
                let stopped: Vec<Uuid> = self.active.keys().copied().collect();
                let stages: Vec<String> = self
                    .active
                    .values()
                    .filter_map(|p| p.stage.clone())
                    .collect();
                self.active.clear();
                self.fades.clear();
                self.fade_pending.clear();
                self.fade_stop_target.clear();
                self.current_volumes.clear();
                self.chasing.clear();
                self.chase_paused.clear();
                self.html.clear();
                self.pending_html_data.clear();
                self.scripts.clear();
                if let Some(audio) = self.audio.as_mut() {
                    for cue_id in &stopped {
                        audio.stop_voice(*cue_id);
                    }
                }
                for cue_id in &stopped {
                    self.video.stop(*cue_id);
                }
                self.frames.lock_safe().clear();
                self.opacities.lock_safe().clear();
                for stage in stages {
                    self.compositor.mark_dirty(&stage);
                }
                for cue_id in stopped {
                    self.emit(EngineEvent::Stopped { cue_id });
                }
            }
            EngineCommand::Fade {
                cue_id,
                target_cue,
                from,
                volume,
                opacity,
                duration,
                curve,
                stop_when_done,
            } => {
                let target = target_cue.unwrap_or(cue_id);
                let running = self.active.contains_key(&target) || self.html.contains_key(&target);
                if !running {
                    // Ziel läuft nicht: Fade endet sofort ohne Wirkung und ohne
                    // Engine-Fehler (AUFTRAG §2.5) – außer derselbe Fade-Cue hat
                    // noch Fades auf anderen Gruppen-Kindern laufen. Ein
                    // stehendes letztes Bild (Hold) geht mit Stop weg.
                    if stop_when_done {
                        let _ = self.handle(EngineCommand::Stop { cue_id: target });
                    }
                    if !self.fade_pending.contains_key(&cue_id) {
                        self.emit(EngineEvent::Finished { cue_id });
                    }
                    return Ok(());
                }
                let mut n = 0u32;
                for (param, to) in [(FadeParam::Volume, volume), (FadeParam::Opacity, opacity)] {
                    let Some(to) = to else { continue };
                    if duration.is_zero() {
                        self.apply_fade_value(target, param, to);
                        continue;
                    }
                    // from=None: aktueller Wert des Ziels (kein Sprung).
                    let from_v = from.unwrap_or_else(|| self.current_value(target, param));
                    // Opacity läuft immer linear, die Kurve gilt nur für Volume.
                    let curve = match param {
                        FadeParam::Volume => curve,
                        _ => FadeCurve::Linear,
                    };
                    self.insert_fade(
                        (target, param),
                        ActiveFade {
                            fade_cue: cue_id,
                            from: from_v,
                            target: to,
                            duration,
                            curve,
                            started_at: now,
                            last_value: from_v,
                        },
                    );
                    self.apply_fade_value(target, param, from_v);
                    n += 1;
                }
                if n == 0 {
                    // Duration 0 (Werte schon gesetzt) oder weder Volume noch
                    // Opacity aktiv: sofort fertig.
                    if stop_when_done {
                        self.stop_cue_simple(target);
                    }
                    if !self.fade_pending.contains_key(&cue_id) {
                        self.emit(EngineEvent::Finished { cue_id });
                    }
                } else {
                    // Gruppen-Ziel: mehrere Fade-Kommandos desselben Fade-Cues
                    // (eins je Kind) – Finished erst, wenn alle durch sind.
                    *self.fade_pending.entry(cue_id).or_insert(0) += n;
                    if stop_when_done {
                        self.fade_stop_target
                            .entry(cue_id)
                            .or_default()
                            .push(target);
                    }
                }
            }
            EngineCommand::Seek { cue_id, position } => {
                let mut jump = None;
                if let Some(playback) = self.active.get_mut(&cue_id) {
                    if playback.finished_at.is_some() {
                        return Ok(());
                    }
                    // Noch nicht gestartet (Pre-Wait / gerade getriggert, z. B.
                    // Gruppen-Sprung ins nächste Kind): Startposition vormerken,
                    // der Start beginnt dann dort.
                    if playback.started_at.is_none() && playback.paused_since.is_none() {
                        let to = position.min(playback.current_unit());
                        match &playback.kind {
                            PlaybackKind::Audio | PlaybackKind::Video => playback.seek_base = to,
                            _ => playback.accumulated = to,
                        }
                        jump = Some((Duration::ZERO, to));
                    } else {
                        let from =
                            Self::position_of(&self.audio, &self.video, playback, cue_id, now);
                        let to = position.min(playback.current_unit());
                        // Position im Medium = Unit-Start (Slice/In-Point) + Unit-Position.
                        let media_at = playback
                            .plan_offset
                            .get(playback.plan_index)
                            .copied()
                            .unwrap_or_default()
                            + playback.in_at.unwrap_or(Duration::ZERO)
                            + to;
                        match &playback.kind {
                            PlaybackKind::Audio => {
                                if let Some(audio) = self.audio.as_mut() {
                                    audio.seek(cue_id, media_at);
                                }
                                playback.seek_base = to;
                            }
                            PlaybackKind::Video => {
                                if let Some(path) = &playback.path {
                                    let _ = self.video.seek(cue_id, path, media_at);
                                }
                                if let Some(audio) = self.audio.as_mut() {
                                    audio.seek(cue_id, media_at);
                                }
                                playback.seek_base = to;
                            }
                            // Wallclock-Kinds (HTML5/Diashow/Wait): die Laufzeit-Uhr
                            // selbst versetzen – sonst endet der Cue (und startet
                            // der Follow-Cue) weiterhin zur ursprünglichen Zeit.
                            _ => {
                                playback.accumulated = to;
                                if playback.paused_since.is_none() {
                                    playback.started_at = Some(now);
                                }
                            }
                        }
                        jump = Some((from, to));
                    }
                }
                if let Some((from, to)) = jump {
                    self.emit(EngineEvent::TimecodeJump { cue_id, from, to });
                    self.emit(EngineEvent::Position {
                        cue_id,
                        position: to,
                    });
                }
            }
            EngineCommand::SetVolume { cue_id, volume } => {
                self.current_volumes.insert(cue_id, volume);
                if let Some(audio) = self.audio.as_mut() {
                    audio.set_volume(cue_id, volume);
                }
            }
            EngineCommand::PreloadNext { cue_id, path } => {
                self.set_preloads(vec![crate::engine::PreloadItem {
                    cue_id,
                    path,
                    seek: Duration::ZERO,
                    route: None,
                }]);
            }
            EngineCommand::Preload { items } => self.set_preloads(items),
            EngineCommand::Unload { cue_id } => {
                let unloaded: Vec<Uuid> = match cue_id {
                    Some(id) => self.unload_media(id).then_some(id).into_iter().collect(),
                    None => {
                        let mut ids = self.video.unload_all();
                        if let Some(audio) = self.audio.as_mut() {
                            ids.extend(audio.unload_all_voices());
                        }
                        ids.sort();
                        ids.dedup();
                        self.preload_pending.clear();
                        ids
                    }
                };
                for cue_id in unloaded {
                    self.emit(EngineEvent::Unloaded { cue_id });
                }
            }
            EngineCommand::Load { cue_id, path } => match &path {
                Some(path) if Path::new(path).exists() => {
                    self.preload_media(cue_id, path, Duration::ZERO, None, true);
                }
                _ => {
                    self.emit(EngineEvent::Error {
                        cue_id: Some(cue_id),
                        message: format!(
                            "cannot load media: {}",
                            path.as_deref().unwrap_or("<no path>")
                        ),
                    });
                }
            },
            EngineCommand::Devamp { cue_id } => {
                let was_running = self
                    .active
                    .get(&cue_id)
                    .map(|p| p.finished_at.is_none())
                    .unwrap_or(false);
                if was_running {
                    if let Some(playback) = self.active.get_mut(&cue_id) {
                        playback.finished_at = Some(now);
                    }
                    // Backend stoppen (Loop sofort beenden) – vor dem Entfernen.
                    if let Some(playback) = self.active.get(&cue_id) {
                        Self::stop_backend(&mut self.audio, &mut self.video, cue_id, playback);
                    }
                    self.emit(EngineEvent::Finished { cue_id });
                    // Post-Wait 0 → sofort entfernen + PostWaitElapsed.
                    let post_wait_zero = self
                        .active
                        .get(&cue_id)
                        .map(|p| p.post_wait.is_zero())
                        .unwrap_or(false);
                    if post_wait_zero {
                        let stage = self.active.get(&cue_id).and_then(|p| p.stage.clone());
                        self.active.remove(&cue_id);
                        self.chasing.remove(&cue_id);
                        self.html.remove(&cue_id);
                        if let Some(stage) = &stage {
                            let stage = stage.clone();
                            self.compositor.mark_dirty(&stage);
                        }
                        self.emit(EngineEvent::PostWaitElapsed { cue_id });
                    }
                }
            }
            EngineCommand::DevampAll => {
                let ids: Vec<Uuid> = self
                    .active
                    .iter()
                    .filter(|(_, p)| p.finished_at.is_none())
                    .map(|(id, _)| *id)
                    .collect();
                for cue_id in ids {
                    self.handle(EngineCommand::Devamp { cue_id })?;
                }
            }
            EngineCommand::ChaseTimecode {
                cue_id,
                timecode_in,
            } => match timecode_in {
                Some(tc) => {
                    self.chasing.insert(cue_id, tc);
                }
                None => {
                    self.chasing.remove(&cue_id);
                }
            },
            EngineCommand::SetAudioPatch { patch } => {
                self.audio_patch = (*patch).clone();
                self.apply_audio_patch();
            }
            EngineCommand::SetAudioOutput { device } => {
                // Laufende Voices lassen sich nicht umziehen; ein Wechsel würde
                // sie mitten in der Show abreißen.
                let audio_running = self
                    .active
                    .values()
                    .any(|playback| matches!(playback.kind, PlaybackKind::Audio));
                if audio_running {
                    self.emit(EngineEvent::Error {
                        cue_id: None,
                        message: "Stop running audio cues before changing the output.".to_string(),
                    });
                    return Ok(());
                }
                // Primäres Gerät neu aufbauen; Mixer (Voices) und Patch mitnehmen.
                let opened = match &self.audio {
                    Some(old) => {
                        let mixer = old.mixer();
                        AudioBackend::with_shared_mixer(device.as_deref(), mixer)
                    }
                    None => AudioBackend::with_device(device.as_deref()),
                };
                match opened {
                    Ok(backend) => {
                        backend.set_channel_outputs(self.audio_patch.device_output_mask(None));
                        self.audio = Some(backend);
                        self.audio_broken_reported = false;
                        self.emit(EngineEvent::AudioOutputChanged { device });
                    }
                    Err(message) => self.emit(EngineEvent::Error {
                        cue_id: None,
                        message,
                    }),
                }
            }
            EngineCommand::ConfigureStage { stage } => {
                if let Err(err) = stage.validate() {
                    self.emit(EngineEvent::Error {
                        cue_id: None,
                        message: err.to_string(),
                    });
                    return Ok(());
                }
                let name = stage.name.clone();
                let regions = stage.regions.clone();
                self.stages.insert(name.clone(), stage);
                // Videos nicht größer dekodieren als die größte Stage.
                let (mw, mh) = self.stages.values().fold((0u32, 0u32), |(w, h), s| {
                    (
                        w.max(s.geometry.width as u32),
                        h.max(s.geometry.height as u32),
                    )
                });
                self.video.set_max_frame(mw, mh);
                self.compositor.mark_dirty(&name);
                for region in regions {
                    if let Some(route) = region.route {
                        self.route_dirty.insert(route);
                    }
                }
                // Decklink: Stage-Auflösung != Karte → Frames werden per
                // Nearest-Neighbor skaliert (siehe tick_decklink).
                if self.decklink.is_some() && name == self.decklink_stage {
                    let (cw, ch) = canvas_size(&self.stages, &name);
                    if let Some(out) = &self.decklink {
                        if (cw, ch) != (out.width(), out.height()) {
                            info!(
                                stage = %name,
                                canvas = %format!("{cw}x{ch}"),
                                decklink = %format!("{}x{}", out.width(), out.height()),
                                "decklink: Stage-Auflösung != Decklink-Auflösung – wird skaliert"
                            );
                        }
                    }
                }
                self.emit(EngineEvent::StageConfigured { stage_name: name });
            }
            EngineCommand::ConfigureRoutes { routes } => {
                debug!(count = routes.len(), "configure routes");
                for route in routes.routes() {
                    if let Err(err) = route.validate() {
                        self.emit(EngineEvent::Error {
                            cue_id: None,
                            message: err.to_string(),
                        });
                        return Ok(());
                    }
                }
                self.routes = routes;
                // Konfiguration geaendert -> alle Routen neu rendern.
                for route in self.routes.routes() {
                    self.route_dirty.insert(route.id);
                }
            }
            EngineCommand::PlayHtml {
                cue_id,
                source,
                stage,
                layer,
                duration,
                pre_wait,
                post_wait,
            } => {
                debug!(%cue_id, source = %source.describe(), ?stage, layer, "play html (real)");
                if let Err(err) = source.validate() {
                    self.emit(EngineEvent::Error {
                        cue_id: Some(cue_id),
                        message: err.to_string(),
                    });
                    return Ok(());
                }
                if let HtmlSource::File(path) = &source {
                    let path = path.display().to_string();
                    if !Path::new(&path).exists() {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message: format!("html file not found: {path}"),
                        });
                        return Ok(());
                    }
                }
                self.active.insert(
                    cue_id,
                    ActivePlayback {
                        kind: PlaybackKind::Html(source),
                        path: None,
                        route: None,
                        stage,
                        layer,
                        surface: None,
                        in_at: None,
                        out_at: None,
                        received_at: now,
                        pre_wait,
                        started_at: None,
                        accumulated: Duration::ZERO,
                        paused_since: None,
                        duration: duration.unwrap_or(Duration::ZERO),
                        loop_mode: LoopMode::Once,
                        plan: Vec::new(),
                        plan_offset: Vec::new(),
                        plan_index: 0,
                        iterations_done: 0,
                        finished_at: None,
                        post_wait,
                        post_wait_done: false,
                        media_duration: None,
                        seek_base: Duration::ZERO,
                    },
                );
            }
            EngineCommand::PlaySlideShow {
                cue_id,
                show,
                stage,
                layer,
                duration,
                pre_wait,
                post_wait,
                surface,
            } => {
                debug!(%cue_id, slides = show.slide_count(), "play slideshow (real)");
                if let Err(err) = show.validate() {
                    self.emit(EngineEvent::Error {
                        cue_id: Some(cue_id),
                        message: err.to_string(),
                    });
                    return Ok(());
                }
                if let Some(surface) = &surface {
                    if let Err(err) = surface.validate() {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message: err.to_string(),
                        });
                        return Ok(());
                    }
                }
                match self.preload_slideshow(&show) {
                    Ok(frames) => {
                        let canvas = crate::engine::slide_fx::canvas_size(&frames);
                        let playback = ActivePlayback {
                            in_at: None,
                            out_at: None,
                            kind: PlaybackKind::SlideShow(SlideShowState {
                                show,
                                frames,
                                index: 0,
                                started_at: now,
                                next_advance_at: None,
                                crossfade: None,
                                slide_started: now,
                                prev_started: now,
                                canvas,
                            }),
                            path: None,
                            route: None,
                            stage: stage.clone(),
                            layer,
                            surface,
                            received_at: now,
                            pre_wait,
                            started_at: None,
                            accumulated: Duration::ZERO,
                            paused_since: None,
                            duration: duration.unwrap_or(Duration::ZERO),
                            loop_mode: LoopMode::Once,
                            plan: Vec::new(),
                            plan_offset: Vec::new(),
                            plan_index: 0,
                            iterations_done: 0,
                            finished_at: None,
                            post_wait,
                            post_wait_done: false,
                            media_duration: None,
                            seek_base: Duration::ZERO,
                        };
                        Self::mark_stage_dirty(&mut self.compositor, &playback);
                        self.active.insert(cue_id, playback);
                    }
                    Err(message) => {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message,
                        });
                    }
                }
            }
            EngineCommand::EvalJs { cue_id, script } => {
                if let Some(html) = self.html.get_mut(&cue_id) {
                    // Echtes WebView-Backend: Script an den Subprocess senden.
                    if let Some(webview) = &mut html.webview {
                        if let Err(err) = webview.eval_js(&script) {
                            warn!(%cue_id, %err, "webview eval_js fehlgeschlagen");
                        }
                    }
                    self.emit(EngineEvent::JsExecuted {
                        cue_id,
                        script,
                        at: now,
                    });
                } else {
                    self.emit(EngineEvent::Error {
                        cue_id: Some(cue_id),
                        message: "no active html instance for this cue".to_string(),
                    });
                }
            }
            EngineCommand::PushJson { target, payload } => {
                if let Some(html) = self.html.get_mut(&target) {
                    // Echtes Backend: Payload pushen – vor dem Laden puffern,
                    // sonst ginge sie an die noch leere Seite verloren.
                    if let Some(webview) = &mut html.webview {
                        if !html.loaded {
                            html.pending_data.push(payload.clone());
                        } else if let Err(err) = webview.push_json(&payload) {
                            warn!(%target, %err, "webview push_json fehlgeschlagen");
                        }
                    }
                    self.emit(EngineEvent::JsonReceived {
                        target,
                        payload,
                        at: now,
                    });
                } else if self
                    .active
                    .get(&target)
                    .is_some_and(|p| matches!(p.kind, PlaybackKind::Html(_)))
                {
                    // HTML-Cue gestartet, Instanz kommt im nächsten Tick.
                    self.pending_html_data
                        .entry(target)
                        .or_default()
                        .push(payload.clone());
                    self.emit(EngineEvent::JsonReceived {
                        target,
                        payload,
                        at: now,
                    });
                } else {
                    self.emit(EngineEvent::Error {
                        cue_id: Some(target),
                        message: "no active html instance for target cue".to_string(),
                    });
                }
            }
            EngineCommand::SlideNav { cue_id, nav } => {
                let now = self.now();
                let mut new_index: Option<usize> = None;
                let mut err: Option<String> = None;
                if let Some(playback) = self.active.get_mut(&cue_id) {
                    if let PlaybackKind::SlideShow(state) = &mut playback.kind {
                        let target = match nav {
                            SlideNav::Next => state.show.next_index(state.index),
                            SlideNav::Prev => Some(state.show.prev_index(state.index)),
                        };
                        if let Some(next) = target {
                            if next != state.index {
                                state.switch_to(next, now);
                                // Frame sofort aktualisieren.
                                if let Some(frame) = state.frames.get(next).cloned() {
                                    self.frames.lock_safe().insert(cue_id, frame);
                                }
                                let stage = playback.stage.clone();
                                if let Some(stage) = &stage {
                                    let stage = stage.clone();
                                    self.compositor.mark_dirty(&stage);
                                }
                            }
                        }
                        // Nächsten Auto-Advance ab dem manuell gewählten Dia.
                        state.next_advance_at = if state.show.auto_advance {
                            Some(now + state.show.hold_at(state.index))
                        } else {
                            None
                        };
                        new_index = Some(state.index);
                    } else {
                        err = Some(format!("cue {cue_id} is not a running slideshow"));
                    }
                } else {
                    err = Some(format!("no running playback for cue {cue_id}"));
                }
                match new_index {
                    Some(index) => self.emit(EngineEvent::SlideChanged {
                        cue_id,
                        index,
                        at: now,
                    }),
                    None => self.emit(EngineEvent::Error {
                        cue_id: Some(cue_id),
                        message: err.unwrap_or_default(),
                    }),
                }
            }
            EngineCommand::SendNetwork {
                cue_id,
                protocol,
                host,
                port,
                message,
            } => {
                debug!(%cue_id, ?protocol, %host, port, "send network (real)");
                // Fire-and-forget in einem eigenen Thread: ein blockierendes
                // Ziel (TCP-Connect-Timeout, DNS) darf den Engine-Thread nicht
                // aufhalten. Fehler landen als Error-Event.
                let events = self.events.clone();
                if protocol == crate::core::NetworkProtocol::Udp {
                    spawn_udp_send(
                        events,
                        cue_id,
                        "network cue",
                        host,
                        port,
                        message.into_bytes(),
                    );
                    return Ok(());
                }
                std::thread::spawn(move || {
                    let result: Result<(), String> = {
                        use std::io::Write;
                        let addr = match (host.as_str(), port).to_socket_addrs() {
                            Ok(mut addrs) => match addrs.next() {
                                Some(addr) => addr,
                                None => {
                                    return finish_send(
                                        events,
                                        cue_id,
                                        "network cue",
                                        Err("no address resolved".to_string()),
                                    );
                                }
                            },
                            Err(err) => {
                                return finish_send(
                                    events,
                                    cue_id,
                                    "network cue",
                                    Err(err.to_string()),
                                );
                            }
                        };
                        std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500))
                            .and_then(|mut stream| {
                                stream.write_all(message.as_bytes())?;
                                stream.flush()?;
                                Ok(())
                            })
                            .map_err(|err| err.to_string())
                    };
                    finish_send(events, cue_id, "network cue", result);
                });
            }
            EngineCommand::SendDmx { cue_id, message } => {
                // Paket aus dem Universe-Stand bauen (start_channel wird
                // eingemischt, Kanäle davor bleiben auf ihrem letzten Wert).
                let state = self
                    .dmx_state
                    .entry((message.protocol, message.universe))
                    .or_insert([0u8; crate::core::light::DMX_CHANNELS]);
                message.apply_to(state);
                let (packet, port) = match message.protocol {
                    crate::core::LightProtocol::ArtNet => (
                        crate::core::light::artnet_packet(message.universe, state, 0),
                        message.protocol.port(),
                    ),
                    crate::core::LightProtocol::Sacn => {
                        let seq = self.sacn_seq.entry(message.universe).or_insert(0);
                        *seq = seq.wrapping_add(1);
                        (
                            crate::core::light::sacn_packet(
                                message.universe,
                                state,
                                *seq,
                                &self.sacn_cid,
                                "KuhPlay",
                            ),
                            message.protocol.port(),
                        )
                    }
                };
                debug!(%cue_id, host = %message.host, port, packet_len = packet.len(), "send dmx (real)");
                // Art-Net/sACN: UDP an Protokoll-Port, fire-and-forget wie Network-UDP.
                spawn_udp_send(
                    self.events.clone(),
                    cue_id,
                    "light cue",
                    message.host.clone(),
                    port,
                    packet,
                );
            }
            EngineCommand::SendMidi { cue_id, bytes } => {
                debug!(%cue_id, ?bytes, "send midi (real)");
                // Ausgang lazy öffnen (erstes SendMidi); Fehler → Error-Event.
                if self.midi_out.is_none() {
                    match crate::engine::midi_out::open_midi_output(
                        crate::engine::midi_out::midi_out_device_from_env().as_deref(),
                    ) {
                        Ok(guard) => {
                            info!(port = %guard.port_name, "midi output connected");
                            self.midi_out = Some(guard);
                        }
                        Err(err) => {
                            self.emit(EngineEvent::Error {
                                cue_id: Some(cue_id),
                                message: format!("midi cue: {err}"),
                            });
                            return Ok(());
                        }
                    }
                }
                if let Some(out) = self.midi_out.as_mut() {
                    if let Err(err) = out.send(&bytes) {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message: format!("midi cue send failed: {err}"),
                        });
                    }
                }
            }
            EngineCommand::InjectTimecode { tc } => {
                self.receive_timecode(tc);
            }
            EngineCommand::RunScript { cue_id, script } => {
                debug!(%cue_id, script_len = script.len(), "run script (real)");
                // User-JS in eine Inline-Seite kapseln (</script> escapen).
                let escaped = script.replace("</script>", "<\\/script>");
                let html =
                    format!("<!DOCTYPE html><html><body><script>{escaped}</script></body></html>");
                let Some(bin) = self.renderer_bin.clone() else {
                    self.emit(EngineEvent::Error {
                        cue_id: Some(cue_id),
                        message: "script cue: no cef binary (build with --features cef)"
                            .to_string(),
                    });
                    return Ok(());
                };
                match crate::engine::webview_backend::WebviewInstance::spawn(
                    &bin,
                    cue_id,
                    &crate::core::HtmlSource::Inline(html),
                ) {
                    Ok(instance) => {
                        self.scripts.insert(
                            cue_id,
                            ScriptState {
                                webview: instance,
                                finish_at: None,
                            },
                        );
                    }
                    Err(err) => {
                        self.emit(EngineEvent::Error {
                            cue_id: Some(cue_id),
                            message: format!("script cue: webview spawn failed: {err}"),
                        });
                    }
                }
            }
            EngineCommand::SendHttpPost {
                cue_id,
                host,
                port,
                path,
            } => {
                debug!(%cue_id, %host, port, %path, "http post (real)");
                // Fire-and-forget im eigenen Thread (Connect-Timeout 500 ms).
                let events = self.events.clone();
                std::thread::spawn(move || {
                    use std::io::{Read, Write};
                    let result: Result<(), String> = (|| {
                        let addr = (host.as_str(), port)
                            .to_socket_addrs()
                            .map_err(|e| e.to_string())?
                            .next()
                            .ok_or_else(|| "no address resolved".to_string())?;
                        let mut stream =
                            std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500))
                                .map_err(|e| e.to_string())?;
                        let request = format!(
                            "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        stream
                            .write_all(request.as_bytes())
                            .map_err(|e| e.to_string())?;
                        stream.flush().map_err(|e| e.to_string())?;
                        // Statuszeile auswerten: Companion meldet z. B. 404 für
                        // einen unbekannten Button – sonst schiene alles ok.
                        stream
                            .set_read_timeout(Some(Duration::from_millis(1000)))
                            .ok();
                        let mut buf = [0u8; 256];
                        let n = stream
                            .read(&mut buf)
                            .map_err(|e| format!("no answer: {e}"))?;
                        let answer = String::from_utf8_lossy(&buf[..n]);
                        let status = answer.lines().next().unwrap_or_default();
                        match status.split_whitespace().nth(1) {
                            Some(code) if code.starts_with('2') => Ok(()),
                            Some(_) => Err(format!("{host}:{port}{path} → {status}")),
                            None => Err(format!("{host}:{port}{path}: no HTTP answer")),
                        }
                    })();
                    finish_send(events, cue_id, "companion cue", result);
                });
            }
            EngineCommand::TimecodeGenerator { .. } => {}
            EngineCommand::Ping(seq) => {
                self.emit(EngineEvent::Pong(seq));
            }
        }
        Ok(())
    }
}
