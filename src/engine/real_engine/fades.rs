//! Fades: Startwert, Fortschritt, Abschluss und Abbruch.

use super::*;

impl RealMediaEngine {
    /// Aktueller Wert eines Parameters am Ziel (für from=None: kein Sprung).
    pub(super) fn current_value(&self, target: Uuid, param: FadeParam) -> f32 {
        match param {
            FadeParam::Volume => self.current_volumes.get(&target).copied().unwrap_or(1.0),
            FadeParam::Opacity => self
                .opacities
                .lock_safe()
                .get(&target)
                .copied()
                .unwrap_or(1.0),
            FadeParam::Rate => 1.0,
        }
    }

    /// Trägt einen Fade ein. Ersetzt er einen laufenden Fade eines anderen
    /// Fade-Cues auf dasselbe Ziel/denselben Parameter, gilt dieser als fertig
    /// (AUFTRAG §3) – sonst bliebe der alte Fade-Cue ewig „läuft".
    pub(super) fn insert_fade(&mut self, key: (Uuid, FadeParam), fade: ActiveFade) {
        let new_cue = fade.fade_cue;
        if let Some(old) = self.fades.insert(key, fade) {
            if old.fade_cue != new_cue {
                self.settle_fade(old.fade_cue, false);
            }
        }
    }

    /// Ein Fade von `fade_cue` ist beendet. Sind alle seine Fades durch,
    /// meldet der Fade-Cue genau einmal: `completed` (regulär zu Ende) →
    /// Stop when done stoppt die Ziele, dann `Finished`; sonst (ersetzt oder
    /// Ziel gestoppt) `Stopped` – ohne Auto-Continue.
    pub(super) fn settle_fade(&mut self, fade_cue: Uuid, completed: bool) {
        let Some(pending) = self.fade_pending.get_mut(&fade_cue) else {
            return;
        };
        *pending = pending.saturating_sub(1);
        if *pending > 0 {
            return;
        }
        self.fade_pending.remove(&fade_cue);
        let targets = self.fade_stop_target.remove(&fade_cue).unwrap_or_default();
        if completed {
            for target in targets {
                self.stop_cue_simple(target);
            }
            self.emit(EngineEvent::Finished { cue_id: fade_cue });
        } else {
            self.emit(EngineEvent::Stopped { cue_id: fade_cue });
        }
    }

    /// Entfernt alle Fades, die auf `target` wirken, und rechnet sie bei
    /// ihren Fade-Cues ab (Ziel gestoppt → Fade endet ohne Stop-when-done).
    pub(super) fn drop_fades_on(&mut self, target: Uuid) {
        let keys: Vec<(Uuid, FadeParam)> = self
            .fades
            .keys()
            .filter(|(t, _)| *t == target)
            .copied()
            .collect();
        for key in keys {
            if let Some(fade) = self.fades.remove(&key) {
                self.settle_fade(fade.fade_cue, false);
            }
        }
    }

    /// Bricht einen Fade-Cue ab (Stop auf den Fade-Cue selbst): seine Fades
    /// bleiben beim aktuellen Wert stehen, kein Finished.
    pub(super) fn cancel_fade_cue(&mut self, fade_cue: Uuid) -> bool {
        let had = self.fade_pending.remove(&fade_cue).is_some();
        self.fade_stop_target.remove(&fade_cue);
        self.fades.retain(|_, f| f.fade_cue != fade_cue);
        had
    }

    /// Stoppt einen Cue intern (Stop-when-done): Backends zu,
    /// Status-Maps raus, Stopped-Event.
    pub(super) fn stop_cue_simple(&mut self, cue_id: Uuid) {
        self.drop_fades_on(cue_id);
        if let Some(playback) = self.active.remove(&cue_id) {
            Self::stop_backend(&mut self.audio, &mut self.video, cue_id, &playback);
            self.audio_voices.lock_safe().remove(&cue_id);
            self.chasing.remove(&cue_id);
            self.html.remove(&cue_id);
            self.frames.lock_safe().remove(&cue_id);
            self.opacities.lock_safe().remove(&cue_id);
            self.current_volumes.remove(&cue_id);
            if let Some(stage) = &playback.stage {
                let stage = stage.clone();
                self.compositor.mark_dirty(&stage);
            }
            self.emit(EngineEvent::Stopped { cue_id });
        }
    }

    /// Wendet einen Fade-Zwischenwert auf die Backends/Stores an.
    pub(super) fn apply_fade_value(&mut self, cue_id: Uuid, param: FadeParam, value: f32) {
        match param {
            FadeParam::Volume => {
                // Aktuellen Wert merken: der nächste Fade (from=None) setzt
                // hier an, ohne Sprung.
                self.current_volumes.insert(cue_id, value);
                if let Some(audio) = self.audio.as_mut() {
                    audio.set_volume(cue_id, value);
                }
            }
            FadeParam::Opacity => {
                self.opacities.lock_safe().insert(cue_id, value);
                if let Some(playback) = self.active.get(&cue_id) {
                    if let Some(stage) = &playback.stage {
                        let stage = stage.clone();
                        self.compositor.mark_dirty(&stage);
                    }
                }
            }
            // Rate wird nicht mehr unterstützt (aus UI/Command entfernt).
            FadeParam::Rate => {}
        }
    }
}
