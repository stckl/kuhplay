//! Stages zusammensetzen und Output-Routen rendern.

use super::*;

impl RealMediaEngine {
    /// Kompiliert alle Stages neu, deren Surfaces sich geändert haben.
    pub(super) fn composite_dirty_stages(&mut self) {
        // Dirty-Prüfung: Frame-Pointer oder Opacity geändert → Stage neu.
        let frames = self.frames.lock_safe();
        let opacities = self.opacities.lock_safe();
        for (cue_id, playback) in &self.active {
            let Some(stage) = &playback.stage else {
                continue;
            };
            // HTML5-Cues compositen über WebView-Snapshots (Frame-Store).
            if !matches!(
                playback.kind,
                PlaybackKind::Video | PlaybackKind::SlideShow(_) | PlaybackKind::Html(_)
            ) {
                continue;
            }
            let frame = frames.get(cue_id).filter(|_| playback.shows_picture());
            let opacity = opacities.get(cue_id).copied().unwrap_or(1.0);
            if self.compositor.is_dirty(stage, *cue_id, frame, opacity) {
                let stage = stage.clone();
                self.compositor.mark_dirty(&stage);
            }
        }
        drop(frames);
        drop(opacities);

        // Konfigurierte Stages ohne Canvas: einmalig leeren Canvas anlegen.
        let stage_names: Vec<String> = self.stages.keys().cloned().collect();
        let have_canvas: HashSet<String> = self.stage_frames.lock_safe().keys().cloned().collect();
        for name in stage_names {
            if !have_canvas.contains(&name) {
                self.compositor.mark_dirty(&name);
            }
        }

        let dirty = self.compositor.take_dirty();
        if dirty.is_empty() {
            return;
        }
        // Phase 1: Jobs sammeln (Canvas + Surfaces pro Stage, immutable Borrows).
        let mut jobs: Vec<(String, (u32, u32), Vec<SurfaceEntry>)> = Vec::new();
        for stage_name in dirty {
            let canvas = canvas_size(&self.stages, &stage_name);
            let surfaces = self.surfaces_of_stage(&stage_name);
            jobs.push((stage_name, canvas, surfaces));
        }
        // Phase 2: parallel komponieren (reine Funktion, std::thread::scope).
        let rendered: Vec<(String, (u32, u32), Vec<u8>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = jobs
                .iter()
                .map(|(name, canvas, surfaces)| {
                    scope.spawn(move || {
                        (
                            name.clone(),
                            *canvas,
                            crate::engine::compositor::composite_canvas(*canvas, surfaces),
                        )
                    })
                })
                .collect();
            // Scheitert eine Stage, läuft der Rest weiter: Die Engine bleibt am Leben.
            handles
                .into_iter()
                .filter_map(|h| match h.join() {
                    Ok(rendered) => Some(rendered),
                    Err(_) => {
                        tracing::error!("stage composite thread panicked, frame skipped");
                        None
                    }
                })
                .collect()
        });
        // Phase 3: in den Store legen + Dirty-Tracking + Routen markieren.
        for (stage_name, canvas, rgba) in rendered {
            let (cw, ch) = (canvas.0.max(1), canvas.1.max(1));
            self.stage_frames
                .lock_safe()
                .insert(stage_name.clone(), Arc::new(VideoFrame::new(cw, ch, rgba)));
            // Surfaces für note_composited nachziehen.
            let surfaces = self.surfaces_of_stage(&stage_name);
            let frames = self.frames.lock_safe();
            let opacities = self.opacities.lock_safe();
            self.compositor
                .note_composited(&stage_name, &surfaces, &frames, &opacities);
            drop(frames);
            drop(opacities);
            // Stage-Canvas hat sich geaendert -> alle Routen dieser Stage
            // neu rendern (Regionen verweisen auf Routen).
            if let Some(stage) = self.stages.get(&stage_name) {
                for region in &stage.regions {
                    if let Some(route) = region.route {
                        self.route_dirty.insert(route);
                    }
                }
            }
        }
    }

    /// Rendert alle als dirty markierten Routen in den Route-Frame-Store
    /// (nur bei Aenderung: keine Stage geaendert -> keine Arbeit). Routen
    /// ohne Bild einmalig anlegen (schwarzer Raster).
    pub(super) fn render_dirty_routes(&mut self) {
        let have: HashSet<Uuid> = self.route_frames.lock_safe().keys().copied().collect();
        for route in self.routes.routes() {
            if !have.contains(&route.id) {
                self.route_dirty.insert(route.id);
            }
        }
        let dirty = std::mem::take(&mut self.route_dirty);
        if dirty.is_empty() {
            return;
        }
        // Jobs: Route klonen; fehlende Route → aus dem Store nehmen.
        let mut jobs: Vec<OutputRoute> = Vec::new();
        {
            let mut route_frames = self.route_frames.lock_safe();
            for route_id in dirty {
                match self.routes.find(route_id).cloned() {
                    Some(route) => jobs.push(route),
                    None => {
                        route_frames.remove(&route_id);
                    }
                }
            }
        }
        if jobs.is_empty() {
            return;
        }
        // render_route sortiert die Stages selbst (Layer-Regel); reine Funktion
        // → parallel über alle dirty Routen rendern.
        let stages: Vec<Stage> = self.stages.values().cloned().collect();
        let stage_frames = self.stage_frames.lock_safe().clone();
        let stages_ref = &stages;
        let frames_ref = &stage_frames;
        let rendered: Vec<(Uuid, VideoFrame)> = std::thread::scope(|scope| {
            let handles: Vec<_> = jobs
                .iter()
                .map(|route| {
                    scope.spawn(move || {
                        (
                            route.id,
                            route_renderer::render_route(route, stages_ref, frames_ref),
                        )
                    })
                })
                .collect();
            // Stürzt das Rendern einer Route ab, fehlt nur ihr Bild in
            // diesem Takt – die Engine (und damit die Show) läuft weiter.
            handles
                .into_iter()
                .filter_map(|h| match h.join() {
                    Ok(frame) => Some(frame),
                    Err(_) => {
                        warn!("Route-Rendern abgestürzt – Bild ausgelassen");
                        None
                    }
                })
                .collect::<Vec<(Uuid, VideoFrame)>>()
        });
        let mut route_frames = self.route_frames.lock_safe();
        for (route_id, frame) in rendered {
            route_frames.insert(route_id, Arc::new(frame));
        }
    }
}
