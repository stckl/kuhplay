//! Diashow-Takt und Vorladen der Slides.

use super::*;

impl RealMediaEngine {
    /// Aktualisiert die Diashow (Auto-Advance/Crossfade) und schreibt das
    /// aktuelle Frame in den Store. Assoziierte Funktion (Feld-Referenzen).
    pub(super) fn tick_slideshow(
        events: &Sender<EngineEvent>,
        frames: &FrameStore,
        cue_id: Uuid,
        state: &mut SlideShowState,
        now: Duration,
    ) {
        if let Some(at) = state.next_advance_at {
            if now >= at {
                match state.show.next_index(state.index) {
                    Some(next) => {
                        state.switch_to(next, now);
                        state.next_advance_at = if state.show.auto_advance {
                            Some(at + state.show.hold_at(next))
                        } else {
                            None
                        };
                        let _ = events.send(EngineEvent::SlideChanged {
                            cue_id,
                            index: next,
                            at: now,
                        });
                    }
                    None => {
                        state.next_advance_at = None;
                    }
                }
            }
        }
        // Ken Burns / dynamische Übergänge: Bild pro Tick neu rechnen.
        if let Some(frame) = state.render_fx(now) {
            frames.lock_safe().insert(cue_id, frame);
            return;
        }
        let current = match state.frames.get(state.index) {
            Some(frame) => frame.clone(),
            None => return,
        };
        let frame = match state.crossfade {
            Some((prev, started)) if !state.show.crossfade.is_zero() => {
                let t = (now.saturating_sub(started).as_secs_f32()
                    / state.show.crossfade.as_secs_f32())
                .clamp(0.0, 1.0);
                if t >= 1.0 {
                    state.crossfade = None;
                    current
                } else if let Some(prev_frame) = state.frames.get(prev) {
                    match state.show.transition {
                        crate::core::SlideTransition::DipToBlack => {
                            // Erst auf Schwarz ab-, dann einblenden.
                            let black = Arc::new(VideoFrame::black(current.width, current.height));
                            if t < 0.5 {
                                Arc::new(VideoFrame::blend(prev_frame, &black, t * 2.0))
                            } else {
                                Arc::new(VideoFrame::blend(&black, &current, (t - 0.5) * 2.0))
                            }
                        }
                        _ => Arc::new(VideoFrame::blend(prev_frame, &current, t)),
                    }
                } else {
                    current
                }
            }
            _ => current,
        };
        frames.lock_safe().insert(cue_id, frame);
    }

    /// Lädt die Slides einer Diashow vor (einmalig, `image`-Decode).
    pub(super) fn preload_slideshow(
        &self,
        show: &SlideShow,
    ) -> Result<Vec<Arc<VideoFrame>>, String> {
        let mut frames = Vec::with_capacity(show.slides.len());
        for slide in &show.slides {
            let path = slide.path.display().to_string();
            if !Path::new(&path).exists() {
                return Err(format!("slide image not found: {path}"));
            }
            let img = image::open(&path)
                .map_err(|e| format!("cannot decode slide {path}: {e}"))?
                .to_rgba8();
            let (w, h) = img.dimensions();
            frames.push(Arc::new(VideoFrame::new(w, h, img.into_raw())));
        }
        Ok(frames)
    }

    /// Markiert die Stage eines Cues als dirty (Compositor).
    /// Assoziierte Funktion (Feld-Referenz auf den Compositor).
    pub(super) fn mark_stage_dirty(compositor: &mut Compositor, playback: &ActivePlayback) {
        if let Some(stage) = &playback.stage {
            let stage = stage.clone();
            compositor.mark_dirty(&stage);
        }
    }
}
