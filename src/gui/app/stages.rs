//! Stages, Screens, Output-Routen und Ausgabe-Modus.

use super::*;

impl ShowApp {
    /// Übernimmt eine Stage-Änderung: im Manager speichern und an die
    /// Engine melden (`ConfigureStage`).
    pub fn configure_stage(&mut self, stage: Stage) {
        let name = stage.name.clone();
        if let Some(existing) = self.stages.find_mut(&name) {
            *existing = stage;
        } else {
            self.stages.add(stage);
        }
        if let Some(found) = self.stages.find(&name) {
            let _ = self.engine.send(EngineCommand::ConfigureStage {
                stage: found.clone(),
            });
        }
    }

    /// Baut das Default-Video-Setup einer neuen Show: pro Display
    /// eine Route ("Display n", Aufloesung in echten Pixeln) und pro
    /// weiterem Display eine Stage in dessen Pixelgroesse mit einer Region
    /// ueber die ganze Flaeche. Stage 1 bleibt fuer die Demo-Cues bestehen
    /// und liegt mit einer Full-Canvas-Region auf dem ersten Display.
    pub fn setup_default_routes(&mut self) {
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        self.routes = default_routes_for_displays(&displays);
        let route_ids = self.routes.ids();
        let Some(first) = route_ids.first().copied() else {
            return;
        };
        if let Some(stage) = self.stages.find_mut("Stage 1") {
            let (w, h) = (
                stage.geometry.width.max(1.0),
                stage.geometry.height.max(1.0),
            );
            let mut region = Region::full_stage(w, h);
            region.route = Some(first);
            stage.regions = vec![region];
        }
        for (i, id) in route_ids.iter().enumerate().skip(1) {
            let Some(route) = self.routes.find(*id) else {
                continue;
            };
            let (w, h) = (route.width as f32, route.height as f32);
            let mut stage = Stage::new(format!("Stage {}", i + 1), StageGeometry::new(w, h));
            let mut region = Region::full_stage(w, h);
            region.route = Some(*id);
            stage.regions = vec![region];
            self.stages.add(stage);
        }
        self.resolve_device_refs();
        // Stages mit den neuen Regionen erneut an die Engine melden: Die
        // Startupschleife in new() laeuft VOR dieser Methode, die Engine
        // kennt die Regionen sonst nicht (Route-Bild bliebe schwarz).
        for stage in self.stages.stages().to_vec() {
            self.configure_stage(stage);
        }
        self.configure_routes();
        self.fit_regions_to_aspect();
    }

    /// Eine Region behält das Seitenverhältnis ihres Ausschnitts: Passt es auf dem
    /// Display nicht, wird die Größe korrigiert statt das Bild zu verzerren.
    pub fn fit_regions_to_aspect(&mut self) {
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        let mut changed = false;
        for stage in self.stages.stages() {
            for region in &stage.regions {
                let Some(route) = region.route.and_then(|id| self.routes.find_mut(id)) else {
                    continue;
                };
                let Some(crate::core::DeviceRef::Display { id, .. }) = &route.device else {
                    continue;
                };
                let Some(display) = displays.iter().find(|d| d.id == *id) else {
                    continue;
                };
                let device = display.pixel_size();
                let ratio = crate::gui::stage_editor::picture_ratio(region, route.rotation);
                if let Some(rect) =
                    crate::gui::stage_editor::corrected_area(route.device_area, ratio, device)
                {
                    crate::gui::stage_editor::set_placement(route, rect, device);
                    changed = true;
                }
            }
        }
        if changed {
            self.configure_routes();
        }
    }

    /// Stellt sicher, dass eine Stage existiert (Default 1920×1080) und
    /// meldet sie an die Engine. Rückgabe: `true` bei Neuanlage.
    pub fn ensure_stage(&mut self, name: &str) -> bool {
        let created = self.stages.ensure(name);
        if created {
            if let Some(found) = self.stages.find(name) {
                let _ = self.engine.send(EngineCommand::ConfigureStage {
                    stage: found.clone(),
                });
            }
        }
        created
    }

    /// Legt eine neue leere Stage an (1920×1080, ohne Regionen).
    pub fn add_empty_stage(&mut self) {
        let mut number = self.stages.len() + 1;
        while self.stages.find(&format!("Stage {number}")).is_some() {
            number += 1;
        }
        self.configure_stage(Stage::new(
            format!("Stage {number}"),
            StageGeometry::new(1920.0, 1080.0),
        ));
    }

    /// Legt eine Stage mit Ausgabe an: neue Route (ohne Device) und eine
    /// Region über die ganze Fläche („New Stage with Output“).
    pub fn add_stage_with_output(&mut self) {
        let mut number = self.stages.len() + 1;
        while self.stages.find(&format!("Stage {number}")).is_some() {
            number += 1;
        }
        let mut route_number = self.routes.len() + 1;
        while self
            .routes
            .find_by_name(&format!("Route {route_number}"))
            .is_some()
        {
            route_number += 1;
        }
        let route = OutputRoute::new(format!("Route {route_number}"), 1920, 1080);
        let route_id = route.id;
        if self.routes.add(route).is_err() {
            return;
        }
        let mut stage = Stage::new(
            format!("Stage {number}"),
            StageGeometry::new(1920.0, 1080.0),
        );
        let mut region = Region::full_stage(1920.0, 1080.0);
        region.route = Some(route_id);
        stage.regions = vec![region];
        self.configure_stage(stage);
        self.configure_routes();
    }

    /// Multi-Output-Stage: `count` Routen (Projektoren) mit `width`×`height`,
    /// horizontal mit `overlap` Pixeln Überlappung; eine Stage, deren
    /// Regionen die Stage in Projektionsbreite aufteilen (Auto-Blend an).
    pub fn add_multi_output_stage(&mut self, wizard: &MultiOutputWizard) {
        let cols = wizard.cols.clamp(1, 6);
        let rows = wizard.rows.clamp(1, 6);
        let (w, h) = (wizard.width.clamp(1, 30000), wizard.height.clamp(1, 30000));
        let overlap_x = wizard.overlap_x.min(w.saturating_sub(1));
        let overlap_y = wizard.overlap_y.min(h.saturating_sub(1));
        let mut number = self.stages.len() + 1;
        while self.stages.find(&format!("Stage {number}")).is_some() {
            number += 1;
        }
        // Routen: „Route n“ (je Projektor, zeilenweise von links oben).
        let mut route_ids = Vec::new();
        for _ in 0..(cols * rows) {
            let mut route_number = self.routes.len() + 1;
            while self
                .routes
                .find_by_name(&format!("Route {route_number}"))
                .is_some()
            {
                route_number += 1;
            }
            let route = OutputRoute::new(format!("Route {route_number}"), w, h);
            let id = route.id;
            if self.routes.add(route).is_ok() {
                route_ids.push(id);
            }
        }
        // Stage: Raster-Gesamtgröße = cols·w − (cols−1)·overlap_x bzw. Zeilen.
        let stage_w = (cols as f32 * w as f32 - (cols as f32 - 1.0) * overlap_x as f32).max(1.0);
        let stage_h = (rows as f32 * h as f32 - (rows as f32 - 1.0) * overlap_y as f32).max(1.0);
        let mut stage = Stage::new(
            format!("Stage {number}"),
            StageGeometry::new(stage_w, stage_h),
        );
        // Regionen zeilenweise (row-major): oben links → rechts, dann nächste Zeile.
        for (index, id) in route_ids.iter().enumerate() {
            let col = (index as u32) % cols;
            let row = (index as u32) / cols;
            let x = col as f32 * (w as f32 - overlap_x as f32);
            let y = row as f32 * (h as f32 - overlap_y as f32);
            let mut region = Region::new(x, y, w as f32, h as f32);
            region.route = Some(*id);
            region.auto_blend = true;
            stage.regions.push(region);
        }
        self.configure_stage(stage);
        self.configure_routes();
    }

    /// Legt eine neue Route an (ohne Device). Rückgabe: ID.
    pub fn add_route(&mut self) -> Uuid {
        let mut route_number = self.routes.len() + 1;
        while self
            .routes
            .find_by_name(&format!("Route {route_number}"))
            .is_some()
        {
            route_number += 1;
        }
        let route = OutputRoute::new(format!("Route {route_number}"), 1920, 1080);
        let id = route.id;
        let _ = self.routes.add(route);
        self.configure_routes();
        id
    }

    /// Legt eine neue Route für ein Display an (Auflösung in echten
    /// Pixeln, Name „Display n“). Rückgabe: ID.
    pub fn add_route_for_display(&mut self, display: &DisplayRefInfo) -> Uuid {
        let (w, h) = display.pixel_size();
        let mut route = OutputRoute::new(display.name.clone(), w, h);
        route.device = Some(DeviceRef::Display {
            id: display.id,
            name: display.name.clone(),
            width: display.width,
            height: display.height,
        });
        let id = route.id;
        let _ = self.routes.add(route);
        self.configure_routes();
        id
    }

    /// Entfernt eine Route; Regionen, die sie nutzen, verlieren ihre
    /// Zuweisung ( betroffene Stages werden neu gemeldet).
    pub fn remove_route(&mut self, id: Uuid) {
        self.routes.remove(id);
        let mut affected: Vec<Stage> = Vec::new();
        for stage in self.stages.stages_mut() {
            let mut changed = false;
            for region in &mut stage.regions {
                if region.route == Some(id) {
                    region.route = None;
                    changed = true;
                }
            }
            if changed {
                affected.push(stage.clone());
            }
        }
        for stage in affected {
            self.configure_stage(stage);
        }
        self.configure_routes();
    }

    /// Meldet die Output Routes an die Engine (nach jeder Änderung an
    /// `self.routes` oder den Regionen einer Stage).
    pub fn configure_routes(&mut self) {
        let _ = self.engine.send(EngineCommand::ConfigureRoutes {
            routes: self.routes.clone(),
        });
    }

    /// Setzt die Farbe eines Ausgangs (Regionen in Editor und Test-Grid).
    pub fn set_route_color(&mut self, id: Uuid, color: [u8; 3]) {
        if let Some(route) = self.routes.find_mut(id) {
            route.color = color;
            self.configure_routes();
        }
    }

    /// Ordnet eine Stage einem Screen zu (`None` = nur In-App-Vorschau) und
    /// meldet die Änderung an die Engine (Legacy-Screen-Modell).
    pub fn assign_stage_to_screen(&mut self, stage_name: &str, screen: Option<Uuid>) {
        if let Some(stage) = self.stages.find_mut(stage_name) {
            stage.screen = screen;
            let stage = stage.clone();
            let _ = self.engine.send(EngineCommand::ConfigureStage { stage });
        }
    }

    /// Aktiviert/deaktiviert das Testbild eines Screens. Das Screen-Modell
    /// ist Legacy (Migration in Routen); das Route-Testbild haengt an der
    /// Route selbst (siehe `Self::configure_routes`).
    pub fn set_screen_test_pattern(&mut self, screen: Uuid, enabled: bool) {
        if let Some(s) = self.screens.find_mut(screen) {
            s.test_pattern = enabled;
        }
    }

    /// Schaltet das Testbild für **alle** Screens an/aus (LED-Wand-Setup).
    pub fn set_all_test_patterns(&mut self, enabled: bool) {
        let ids = self.screens.ids();
        for id in ids {
            self.set_screen_test_pattern(id, enabled);
        }
    }

    /// Benennt eine Stage um, auch in allen Cues. Leere oder vergebene Namen
    /// werden ignoriert.
    pub fn rename_stage(&mut self, old: &str, new: &str) {
        let new = new.trim();
        if new.is_empty() || self.stages.find(new).is_some() {
            return;
        }
        let Some(stage) = self.stages.find_mut(old) else {
            return;
        };
        stage.name = new.to_string();
        let stage = stage.clone();
        self.carts.rename_stage(old, new);
        if self.stage_windows.remove(old) {
            self.stage_windows.insert(new.to_string());
        }
        self.configure_stage(stage);
    }

    /// Löscht eine Stage, sofern kein Cue sie nutzt.
    pub fn remove_stage(&mut self, name: &str) -> bool {
        if self.carts.stage_in_use(name) {
            return false;
        }
        self.stage_windows.remove(name);
        self.stages.remove(name)
    }

    /// Beim App-Start: Stages ohne Screen auf den ersten Screen legen, damit
    /// GO ein Bild zeigt; mit nur einem Display Vorschau statt Vollbild, das
    /// Beim App-Start: Mit nur einem Display Vorschau statt Vollbild, das
    /// sonst die App selbst verdecken wuerde. Das Default-Routing (pro
    /// Display eine Route, Stage 1 mit Region auf dem ersten Display)
    /// liefert bereits ein Bild.
    ///
    /// Hat die Show eine Ausgabe gespeichert, gilt diese (Vollbild bleibt
    /// Vollbild) – nur ohne zweites Display wird aus Vollbild die Vorschau,
    /// gespeichert bleibt trotzdem „Displays".
    pub fn apply_startup_output(&mut self) {
        match self.show_output_mode {
            Some(mode) => self.apply_saved_output_mode(mode),
            None if self.displays.len() <= 1 => self.apply_output_mode(OutputMode::Preview),
            None => {}
        }
    }

    /// Gespeicherte Ausgabe übernehmen (Vollbild nur mit mehr als einem
    /// Display, sonst verdeckt es die App).
    pub(super) fn apply_saved_output_mode(&mut self, mode: OutputMode) {
        let mode = if mode == OutputMode::Displays && self.displays.len() <= 1 {
            OutputMode::Preview
        } else {
            mode
        };
        self.apply_output_mode(mode);
    }

    /// In der Show gespeicherte Ausgabe (`None` = ältere Show ohne Angabe).
    pub fn saved_output_mode(&self) -> Option<OutputMode> {
        self.show_output_mode
    }

    /// Wechselt die Video-Ausgabe. „Displays" öffnet alle zugeordneten Stages
    /// Wechselt die Video-Ausgabe: `Displays` oeffnet randlose Fenster auf
    /// allen belegten Displays, `Preview` ein Vorschau-Fenster pro Stage.
    /// Ein Wechsel schliesst von Hand geschlossene Fenster wieder auf.
    /// Die Wahl wird mit der Show gespeichert.
    pub fn set_output_mode(&mut self, mode: OutputMode) {
        self.show_output_mode = Some(mode);
        self.apply_output_mode(mode);
    }

    /// Vollbild-Ausgabe verlassen (⇧Esc): zurück in die Vorschau-Fenster.
    /// Nur für diese Sitzung – die Show merkt sich weiter „Displays".
    pub fn close_fullscreen_output(&mut self) {
        if self.output_mode == OutputMode::Displays {
            self.apply_output_mode(OutputMode::Preview);
        }
    }

    /// Schaltet die Ausgabe um, ohne die gespeicherte Wahl zu ändern.
    pub(super) fn apply_output_mode(&mut self, mode: OutputMode) {
        self.output_mode = mode;
        self.closed_previews.lock_safe().clear();
        self.closed_device_outputs.lock_safe().clear();
    }

    /// Liest die verfügbaren Displays neu ein und löst die Display-Referenzen
    /// der Routen auf (ID weg → per Name+Auflösung neu finden). Bleibt etwas
    /// „(missing)“, bleibt die UUID-Verknüpfung Region→Route stabil — das
    /// restliche Video-Patching verschiebt sich nicht.
    pub fn refresh_displays(&mut self) {
        self.displays = stage_view::detect_displays();
        self.resolve_device_refs();
    }

    /// Löst alle Display-Referenzen der Routen gegen die erkannten Displays
    /// auf (siehe []) und
    /// meldet geänderte Routen an die Engine.
    pub fn resolve_device_refs(&mut self) {
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        if self.routes.resolve_device_refs(&displays) > 0 {
            self.configure_routes();
        }
    }
}
