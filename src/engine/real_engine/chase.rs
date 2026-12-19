//! Timecode-Chasing: Folgen, weiches Aufholen, Pause bei stehendem Timecode.

use super::*;

/// Bis zu dieser Verspätung holt Chasing weich auf (ohne Neuladen).
pub(super) const SOFT_CHASE_MAX: Duration = Duration::from_millis(500);

impl RealMediaEngine {
    /// Steht der Timecode (länger als [`CHASE_TIMECODE_TIMEOUT`] nichts
    /// empfangen), pausieren die Cues, die ihm folgen; der nächste Timecode
    /// setzt sie fort. Ohne je empfangenen Timecode läuft ein Cue normal.
    pub(super) fn pause_chasing_when_timecode_stops(&mut self, now: Duration) {
        let Some(last) = self.last_timecode_at else {
            return;
        };
        if now.saturating_sub(last) < CHASE_TIMECODE_TIMEOUT {
            return;
        }
        let to_pause: Vec<Uuid> = self
            .chasing
            .keys()
            .filter(|id| !self.chase_paused.contains(id))
            .filter(|id| {
                self.active.get(id).is_some_and(|p| {
                    p.started_at.is_some() && p.finished_at.is_none() && p.paused_since.is_none()
                })
            })
            .copied()
            .collect();
        for cue_id in to_pause {
            let _ = self.handle(EngineCommand::Pause { cue_id });
            self.chase_paused.insert(cue_id);
        }
    }

    /// Externer Timecode (LTC/MTC/OSC) einspeisen: alle chasing Cues springen
    /// auf `tc - timecode_in`, sobald der Sprung mehr als einen Frame beträgt.
    /// Media-Backends (Audio/Video) seeken passend mit (Video: ffmpeg-Neustart
    /// ab Position, Pause-Zustand bleibt), Wallclock-Kinds (Html/Diashow/Wait)
    /// nur ihre akkumulierte Position – gespiegelt an die Mock-Semantik.
    pub fn receive_timecode(&mut self, tc: Timecode) {
        let frame = tc.fps.frame_duration();
        let now = self.now();
        // Timecode läuft (wieder): vom Chasing pausierte Cues fortsetzen.
        self.last_timecode_at = Some(now);
        for cue_id in std::mem::take(&mut self.chase_paused) {
            if self.chasing.contains_key(&cue_id) {
                let _ = self.handle(EngineCommand::Resume { cue_id });
            }
        }
        let mut jumps: Vec<(Uuid, Duration, Duration)> = Vec::new();
        let wall = Instant::now();
        self.catching_up.retain(|_, until| *until > wall);
        for (cue_id, offset) in &self.chasing {
            let Some(playback) = self.active.get(cue_id) else {
                continue;
            };
            if self.catching_up.contains_key(cue_id) {
                continue;
            }
            if playback.started_at.is_none() || playback.finished_at.is_some() {
                continue;
            }
            // Offset in der Bildrate des eingehenden Timecodes (gleiche Anzeige):
            // so stimmt die echte Zeit auch bei 29,97/23,976.
            let target = tc
                .to_duration()
                .saturating_sub(offset.with_fps(tc.fps).to_duration());
            let current = Self::position_of(&self.audio, &self.video, playback, *cue_id, now);
            // Exakter Vergleich in Nanosekunden (Duration) – f64 wäre bei
            // genau einem Frame Toleranz durch Rundung unzuverlässig.
            let delta = target.abs_diff(current);
            if delta > frame {
                let clamped = target.min(playback.current_unit());
                jumps.push((*cue_id, current, clamped));
            }
        }
        for (cue_id, from, to) in jumps {
            // Kleine Verspätung vorwärts (Trigger ein paar Frames spät, kurze
            // Aussetzer): weich aufholen statt neu laden – der vorgeladene
            // Puffer bleibt, kein Tonloch, kein ffmpeg-Neustart.
            if to > from && to - from <= SOFT_CHASE_MAX && self.soft_chase(cue_id, to - from) {
                debug!(%cue_id, ?from, ?to, "timecode chase: weich aufgeholt");
                self.emit(EngineEvent::Position {
                    cue_id,
                    position: to,
                });
                continue;
            }
            if let Some(playback) = self.active.get_mut(&cue_id) {
                match &playback.kind {
                    PlaybackKind::Audio => {
                        if let Some(audio) = self.audio.as_mut() {
                            audio.seek(cue_id, to);
                        }
                        playback.seek_base = to;
                    }
                    PlaybackKind::Video => {
                        if let Some(path) = playback.path.clone() {
                            let was_paused = self.video.is_paused(cue_id);
                            let _ = self.video.play(cue_id, &path, to);
                            if was_paused {
                                self.video.pause(cue_id);
                            }
                        }
                        playback.seek_base = to;
                    }
                    // Wallclock-Kinds: Position direkt setzen.
                    _ => {
                        playback.accumulated = to;
                        playback.started_at = Some(now);
                    }
                }
            }
            debug!(%cue_id, ?from, ?to, "timecode chase jump (real)");
            self.emit(EngineEvent::TimecodeJump { cue_id, from, to });
            self.emit(EngineEvent::Position {
                cue_id,
                position: to,
            });
        }
        // Ein langsamer Sprung (ffmpeg-Neustart) zählt nicht als Timecode-Lücke.
        self.last_timecode_at = Some(self.now());
    }

    /// Holt `delta` ohne Neuladen auf (Audio: Puffer überspringen, Video:
    /// Uhr vorrücken). `false` = geht nicht, harter Sprung nötig.
    pub(super) fn soft_chase(&mut self, cue_id: Uuid, delta: Duration) -> bool {
        let Some(playback) = self.active.get(&cue_id) else {
            return false;
        };
        match playback.kind {
            PlaybackKind::Audio => self
                .audio
                .as_mut()
                .is_some_and(|a| a.skip_ahead(cue_id, delta)),
            PlaybackKind::Video => {
                if !self.video.nudge(cue_id, delta) {
                    return false;
                }
                // Tonspur mitziehen; reicht ihr Puffer nicht, hart nachsetzen.
                if let Some(audio) = self.audio.as_mut() {
                    if let Some(heard) = audio.position(cue_id) {
                        if !audio.skip_ahead(cue_id, delta) {
                            audio.seek(cue_id, playback.seek_base + heard + delta);
                        }
                    }
                }
                self.catching_up
                    .insert(cue_id, Instant::now() + delta + Duration::from_millis(200));
                true
            }
            _ => false,
        }
    }
}
