//! Stage-Flächen, gehaltene Bilder (nahtlose Übergänge) und verzögerte Stopps.

use super::*;

impl RealMediaEngine {
    /// Sammelt die Surfaces einer Stage (laufende Video-/Diashow-Cues).
    pub(super) fn surfaces_of_stage(&self, stage_name: &str) -> Vec<SurfaceEntry> {
        let mut surfaces = Vec::new();
        for (cue_id, playback) in &self.active {
            if playback.finished_at.is_some() {
                continue;
            }
            if playback.stage.as_deref() != Some(stage_name) {
                continue;
            }
            // HTML5-Cues compositen über WebView-Snapshots (Frame-Store).
            if !matches!(
                playback.kind,
                PlaybackKind::Video | PlaybackKind::SlideShow(_) | PlaybackKind::Html(_)
            ) {
                continue;
            }
            let surface = playback.surface.unwrap_or_else(SurfaceGeometry::fit);
            let frame = playback
                .shows_picture()
                .then(|| self.frames.lock_safe().get(cue_id).cloned())
                .flatten();
            let fade_opacity = self
                .opacities
                .lock_safe()
                .get(cue_id)
                .copied()
                .unwrap_or(1.0);
            surfaces.push((*cue_id, playback.layer, surface, frame, fade_opacity));
        }
        // Gehaltene Bilder: Startzeit 0, ein laufender Cue liegt also darüber.
        for (cue_id, held) in &self.held {
            if held.stage == stage_name {
                let fade_opacity = self
                    .opacities
                    .lock_safe()
                    .get(cue_id)
                    .copied()
                    .unwrap_or(1.0);
                surfaces.push((
                    *cue_id,
                    held.layer,
                    held.surface,
                    Some(held.frame.clone()),
                    fade_opacity,
                ));
            }
        }
        // Layer-Regel: höheres Layer liegt oben; gleiches Layer: später
        // gestarteter Cue liegt oben (neuester Content sichtbar).
        surfaces.sort_by_key(|(cue_id, layer, _, _, _)| {
            let started = self
                .active
                .get(cue_id)
                .map(|p| p.started_at.unwrap_or(p.received_at))
                .unwrap_or_default();
            (*layer, started)
        });
        surfaces
    }

    /// Hält das letzte Bild eines gerade beendeten Cues, wenn der das will.
    pub(super) fn hold_frame_if_wanted(&mut self, cue_id: Uuid) {
        if !self.hold_on_end.remove(&cue_id) {
            return;
        }
        self.hold_frame(cue_id, None);
    }

    /// Hält das letzte Bild eines HTML-Cues nach dem regulären Ende kurz
    /// stehen (siehe [`HTML_HOLD_MAX`]); ein gewolltes Halten bleibt unbegrenzt.
    pub(super) fn hold_html_frame(&mut self, cue_id: Uuid) {
        let expires = if self.hold_on_end.remove(&cue_id) {
            None
        } else {
            Some(self.now() + HTML_HOLD_MAX)
        };
        self.hold_frame(cue_id, expires);
    }

    pub(super) fn hold_frame(&mut self, cue_id: Uuid, expires: Option<Duration>) {
        let Some(playback) = self.active.get(&cue_id) else {
            return;
        };
        let Some(stage) = playback.stage.clone() else {
            return;
        };
        if !matches!(
            playback.kind,
            PlaybackKind::Video | PlaybackKind::SlideShow(_) | PlaybackKind::Html(_)
        ) {
            return;
        }
        let Some(frame) = self.frames.lock_safe().get(&cue_id).cloned() else {
            return;
        };
        let layer = playback.layer;
        let surface = playback.surface.unwrap_or_else(SurfaceGeometry::fit);
        // Ein neues Standbild ersetzt das alte auf demselben Layer.
        let replaced: Vec<Uuid> = self
            .held
            .iter()
            .filter(|(_, h)| h.stage == stage && h.layer == layer)
            .map(|(id, _)| *id)
            .collect();
        for id in replaced {
            self.release_held(id);
        }
        self.compositor.mark_dirty(&stage);
        self.held.insert(
            cue_id,
            HeldFrame {
                stage,
                layer,
                surface,
                frame,
                expires,
            },
        );
        tracing::debug!(%cue_id, ?expires, "letztes Bild gehalten");
        self.emit(EngineEvent::FrameHeld { cue_id });
    }

    /// Nimmt ein gehaltenes Bild weg. `true`, wenn es eines gab.
    pub(super) fn release_held(&mut self, cue_id: Uuid) -> bool {
        let Some(held) = self.held.remove(&cue_id) else {
            return false;
        };
        self.compositor.mark_dirty(&held.stage);
        self.opacities.lock_safe().remove(&cue_id);
        tracing::debug!(%cue_id, "gehaltenes Bild losgelassen");
        self.emit(EngineEvent::HoldEnded { cue_id });
        true
    }

    /// Befristete Standbilder (HTML-Übergang) nach Ablauf loslassen.
    pub(super) fn release_expired_holds(&mut self, now: Duration) {
        let expired: Vec<Uuid> = self
            .held
            .iter()
            .filter(|(_, held)| held.expires.is_some_and(|until| now >= until))
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.release_held(id);
        }
    }

    /// Ein laufendes Bild auf demselben Layer löst das Standbild ab.
    pub(super) fn release_covered_holds(&mut self) {
        let frames = self.frames.lock_safe();
        let covered: Vec<Uuid> = self
            .held
            .iter()
            .filter(|(id, held)| {
                self.active.iter().any(|(other, playback)| {
                    other != *id
                        && playback.finished_at.is_none()
                        && playback.layer == held.layer
                        && playback.stage.as_deref() == Some(held.stage.as_str())
                        && playback.shows_picture()
                        && frames.contains_key(other)
                })
            })
            .map(|(id, _)| *id)
            .collect();
        drop(frames);
        for id in covered {
            self.release_held(id);
        }
    }

    /// Stoppt die alten Cues, sobald der neue ein Bild zeigt.
    pub(super) fn tick_deferred_stops(&mut self, now: Duration) {
        for deferred in std::mem::take(&mut self.deferred_stops) {
            let has_picture = self.frames.lock_safe().contains_key(&deferred.cue_id)
                && self
                    .active
                    .get(&deferred.cue_id)
                    .is_some_and(ActivePlayback::shows_picture);
            let playback = self.active.get(&deferred.cue_id);
            let timed_out = playback
                .and_then(|p| p.started_at)
                .is_some_and(|started| now.saturating_sub(started) >= STOP_WHEN_VISIBLE_TIMEOUT);
            if has_picture || timed_out {
                self.end_others(deferred.stops, deferred.fade);
            } else if playback.is_some() {
                self.deferred_stops.push(deferred);
            }
            // Sonst ist der neue Cue ausgefallen: Die alten laufen weiter.
        }
    }

    /// Beendet die alten Cues eines Kill-Switches: sofort oder über `fade`
    /// ausgeblendet (eigener Fade je Cue, stoppt am Ende).
    pub(super) fn end_others(&mut self, stops: Vec<Uuid>, fade: Duration) {
        for cue_id in stops {
            let command = if fade.is_zero() {
                EngineCommand::Stop { cue_id }
            } else {
                EngineCommand::Fade {
                    cue_id: Uuid::new_v4(),
                    target_cue: Some(cue_id),
                    from: None,
                    volume: Some(0.0),
                    opacity: Some(0.0),
                    duration: fade,
                    curve: FadeCurve::Decibel,
                    stop_when_done: true,
                }
            };
            let _ = self.handle(command);
        }
    }
}
