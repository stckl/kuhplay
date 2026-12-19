//! Show-Dateien: Speichern, Laden, Export mit Medien, Schließen.

use super::*;

impl ShowApp {
    /// Wechselt das Audio-Ausgabegerät (`None` = System-Standard). Übernommen
    /// wird es erst, wenn die Engine `AudioOutputChanged` meldet; schlägt der
    /// Wechsel fehl, bleibt das bisherige Gerät aktiv und der Footer zeigt den
    /// Fehler.
    pub fn set_audio_output(&mut self, device: Option<String>) {
        if device != self.audio_output {
            self.dispatch(vec![EngineCommand::SetAudioOutput { device }]);
        }
    }

    /// Übernimmt die Kanal-Zuordnung (Matrix: Kanal → mehrere Geräte-Ausgänge)
    /// und meldet sie an die Engine.
    pub fn set_audio_patch(&mut self, mut patch: crate::core::AudioPatch) {
        patch.migrate_legacy();
        self.audio_patch = patch.clone();
        self.dispatch(vec![EngineCommand::SetAudioPatch {
            patch: Box::new(patch),
        }]);
    }

    /// Aktives Audio-Ausgabegerät (`None` = System-Standard).
    pub fn audio_output(&self) -> Option<&str> {
        self.audio_output.as_deref()
    }

    /// Die Show als Dokument (wie sie gespeichert wird).
    pub(super) fn show_document(&self) -> ShowDocument {
        ShowDocument {
            name: self.show_name.clone(),
            // Laufende Sequential-Gruppen zusammengesetzt speichern.
            carts: self.carts.clone(),
            stages: self.stages.clone(),
            routes: self.routes.clone(),
            screens: self.screens.clone(),
            audio_output: self.audio_output.clone(),
            audio_patch: self.audio_patch.clone(),
            panic_duration_ms: self.panic_duration.as_millis() as u64,
            layouts: Some(self.mode_layouts()),
            output_mode: self.show_output_mode,
            dmx_remote: self.dmx_remote.clone(),
            timecode: self.timecode.clone(),
        }
    }

    /// Inhalt der Show ohne Laufzeit-Zustand (Status, Playhead, Auswahl) –
    /// Grundlage für „ungespeicherte Änderungen“.
    pub(super) fn edit_snapshot(&self) -> String {
        fn settle(cue: &mut Cue) {
            cue.status = CueStatus::Standby;
            cue.group_iterations_done = 0;
            cue.jump_done = 0;
            cue.children.iter_mut().for_each(settle);
        }
        let mut doc = self.show_document();
        for i in 0..doc.carts.cart_count() {
            let cart = doc.carts.cart_mut(i);
            cart.cues_mut().iter_mut().for_each(settle);
            cart.set_cursor(0);
            cart.select(None);
        }
        doc.to_json().unwrap_or_default()
    }

    /// Aktueller Stand gilt als gespeichert.
    pub(super) fn mark_saved(&mut self) {
        self.saved_snapshot = Some(self.edit_snapshot());
    }

    /// Hat die Show Änderungen seit dem letzten Speichern/Öffnen?
    pub fn has_unsaved_changes(&self) -> bool {
        self.saved_snapshot
            .as_ref()
            .is_none_or(|saved| *saved != self.edit_snapshot())
    }

    /// Speichert die Show als JSON-Datei (`.kuhplay`).
    pub fn save_show(&mut self, path: &Path) {
        let mut doc = self.show_document();
        // Medien im Ordner der Show relativ speichern (portabler Show-Ordner).
        if let Some(base) = path.parent() {
            doc.make_paths_relative(base);
        }
        let result = doc
            .to_json()
            .and_then(|json| std::fs::write(path, json).map_err(crate::core::ShowError::from));
        match result {
            Ok(()) => {
                self.current_file = Some(path.to_path_buf());
                self.last_error = None;
                self.mark_saved();
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
                tracing::error!(%err, "failed to save show");
            }
        }
    }

    /// Lädt eine Show aus einer JSON-Datei.
    pub fn load_show(&mut self, path: &Path) -> ShowResult<()> {
        let json = std::fs::read_to_string(path)?;
        let mut doc = ShowDocument::from_json(&json)?;
        // Relative Medienpfade (Show-Ordner, Export mit Medien) auflösen.
        if let Some(base) = path.parent() {
            doc.resolve_paths(base);
        }
        // Alte Shows (Screens/Stage.screen) migrieren: Routen + Regionen.
        // Vor der Übernahme der Felder, damit `doc` noch ganz ist.
        let displays: Vec<DisplayRefInfo> =
            self.displays.iter().map(DisplayRefInfo::from).collect();
        doc.migrate_legacy_screens(&displays);
        // Device-Referenzen gegen die Displays DIESES Rechners auflösen
        // (alte IDs können sich geändert haben).
        let _ = doc.routes.resolve_device_refs(&displays);
        self.show_name = doc.name;
        self.carts = doc.carts;
        // Laufzustände gehören nicht in die Datei: Eine mitten im Lauf
        // gespeicherte Show öffnet sonst mit „Playing"-Cues, die nichts
        // abspielen (und die ein GO nicht mehr startet).
        for index in 0..self.carts.cart_count() {
            for cue in self.carts.cart_mut(index).cues_mut() {
                cue.reset_status_recursive();
                cue.reset_jump_counters();
            }
        }
        // Stages + Screens übernehmen; bei leeren Defaults neu aufbauen.
        self.stages = if doc.stages.is_empty() {
            StageManager::new()
        } else {
            doc.stages.clone()
        };
        // Alte Shows: Stage-Crop, Stage-Edge und Extra-Placements gibt es nicht mehr.
        for stage in self.stages.stages_mut() {
            stage.crop = None;
            stage.edge = crate::core::EdgeBlend::ZERO;
            stage.placements.clear();
        }
        self.routes = doc.routes.clone();
        // Key/Fill alter Shows: Key ist jetzt eine eigene Region.
        for stage in self.stages.stages_mut() {
            if let Some(key_route) = stage.migrate_key_fill() {
                if let Some(route) = self.routes.find_mut(key_route) {
                    route.alpha = true;
                }
            }
            for region in &mut stage.regions {
                let is_key = region
                    .route
                    .and_then(|id| self.routes.find(id))
                    .is_some_and(|route| route.alpha);
                region.key = is_key;
            }
        }
        self.screens = if doc.screens.is_empty() {
            ScreenManager::from_displays(&self.displays)
        } else {
            doc.screens.clone()
        };
        self.set_audio_output(doc.audio_output);
        self.set_audio_patch(doc.audio_patch);
        self.panic_duration = Duration::from_millis(doc.panic_duration_ms);
        // Sichtbare Bereiche der Show (je Modus); ältere Shows: wie bisher.
        self.layouts = doc
            .layouts
            .unwrap_or_else(|| crate::core::ModeLayouts::both(self.panel_layout()));
        let layout = self.layouts.get(self.show_mode);
        self.apply_panel_layout(layout);
        self.stage_windows.clear();
        self.dmx_remote = doc.dmx_remote.clone();
        self.set_timecode_config(doc.timecode.clone());
        // Gespeicherte Ausgabe (Vollbild/Vorschau/Off) wiederherstellen.
        self.show_output_mode = doc.output_mode;
        if let Some(mode) = doc.output_mode {
            self.apply_saved_output_mode(mode);
        }
        // Alle Stages an die Engine melden.
        for stage in self.stages.stages().to_vec() {
            self.configure_stage(stage);
        }
        self.configure_routes();
        self.fit_regions_to_aspect();
        self.current_file = Some(path.to_path_buf());
        self.clear_timing();
        self.last_error = None;
        self.mark_saved();
        Ok(())
    }

    /// Neue leere Show (File → New Show).
    pub fn new_show(&mut self) {
        self.panic_duration = Duration::from_millis(crate::core::DEFAULT_PANIC_DURATION_MS);
        self.set_audio_output(None);
        self.set_audio_patch(crate::core::AudioPatch::default());
        self.carts = CartManager::new();
        self.stages = StageManager::new();
        self.screens = ScreenManager::from_displays(&self.displays);
        self.setup_default_routes();
        self.stage_windows.clear();
        self.show_output_mode = None;
        self.dmx_remote = Default::default();
        self.set_timecode_config(Default::default());
        // Default-Stages an die Engine melden.
        for stage in self.stages.stages().to_vec() {
            self.configure_stage(stage);
        }
        self.configure_routes();
        self.show_name = "Untitled Show".to_string();
        self.current_file = None;
        self.show_mode = false;
        self.clear_timing();
        self.mark_saved();
    }

    /// Öffnet den nativen Datei-Dialog und lädt die gewählte Show.
    ///
    /// **Hinweis:** `rfd` blockiert kurz den UI-Thread (macOS: native Dialoge
    /// laufen auf dem Main-Thread); die Engine arbeitet weiter.
    pub fn open_show_dialog(&mut self, _ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("KuhPlay Show", &["kuhplay", "json"])
            .set_title("Open Show")
            .pick_file()
        {
            if let Err(err) = self.load_show(&path) {
                self.last_error = Some(err.to_string());
                tracing::error!(%err, "failed to load show");
            }
        }
    }

    /// Speichert die Show; ohne geöffnete Datei → „Save As"-Dialog.
    pub fn save_show_dialog(&mut self, ctx: &egui::Context) {
        if let Some(path) = &self.current_file {
            let path = path.clone();
            self.save_show(&path);
        } else {
            self.save_show_as_dialog(ctx);
        }
    }

    /// Öffnet den „Save As"-Dialog und speichert die Show.
    pub fn save_show_as_dialog(&mut self, _ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("KuhPlay Show", &["kuhplay", "json"])
            .set_title("Save Show As")
            .set_file_name(format!("{}.kuhplay", self.show_name))
            .save_file()
        {
            self.save_show(&path);
        }
    }

    /// Schließen mit ungespeicherten Änderungen: erst nachfragen (Speichern /
    /// Nicht speichern / Abbrechen). Gilt für Fenster-Schließen und ⌘Q.
    pub(super) fn handle_close_request(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && !self.close_confirmed && self.has_unsaved_changes() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_prompt = true;
        }
        if !self.close_prompt {
            return;
        }
        let mut choice = None;
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!(
                    "Save changes to \"{}\" before closing?",
                    self.show_name
                ));
                ui.add_space(theme::size::SPACE_MEDIUM);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        choice = Some(CloseChoice::Save);
                    }
                    if ui.button("Don't Save").clicked() {
                        choice = Some(CloseChoice::Discard);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(CloseChoice::Cancel);
                    }
                });
            });
        match choice {
            Some(CloseChoice::Save) => {
                // Ohne Datei fragt „Save As“; abgebrochen → Nachfrage bleibt.
                self.save_show_dialog(ctx);
                if !self.has_unsaved_changes() {
                    self.close_now(ctx);
                }
            }
            Some(CloseChoice::Discard) => self.close_now(ctx),
            Some(CloseChoice::Cancel) => self.close_prompt = false,
            None => {}
        }
    }

    pub(super) fn close_now(&mut self, ctx: &egui::Context) {
        self.close_prompt = false;
        self.close_confirmed = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// „Export Show with Media…“: legt einen Ordner mit Show-Datei und allen
    /// verwendeten Medien (Unterordner `Media`) an – für Backups und andere
    /// Rechner. Die Pfade in der exportierten Show zeigen auf `Media/…`. Die
    /// geöffnete Show bleibt unverändert.
    pub fn export_show_with_media_dialog(&mut self) {
        let Some(picked) = rfd::FileDialog::new()
            .set_title("Export Show with Media")
            .set_file_name(&self.show_name)
            .save_file()
        else {
            return;
        };
        match self.export_show_with_media(&picked) {
            Ok(report) => {
                self.last_error = (!report.missing.is_empty()).then(|| {
                    format!(
                        "Exported {} files to {} – missing: {}",
                        report.copied,
                        report.folder.display(),
                        report.missing.join(", ")
                    )
                });
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open")
                    .arg(&report.folder)
                    .spawn();
            }
            Err(err) => self.last_error = Some(format!("Export failed: {err}")),
        }
    }

    /// Export in den Ordner `picked` (ohne Endung): `<Ordner>/<Name>.kuhplay`
    /// und `<Ordner>/Media/`. Gleiche Dateien werden nur einmal kopiert,
    /// Namenskonflikte bekommen eine Nummer.
    pub fn export_show_with_media(&mut self, picked: &Path) -> Result<ExportReport, String> {
        let folder = picked.with_extension("");
        let stem = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Show".to_string());
        let media = folder.join("Media");
        std::fs::create_dir_all(&media).map_err(|e| e.to_string())?;
        let mut doc = self.show_document();
        let mut copied: HashMap<PathBuf, PathBuf> = HashMap::new();
        let mut used: HashSet<String> = HashSet::new();
        let mut missing = Vec::new();
        let mut errors = Vec::new();
        doc.for_each_media_path(&mut |path| {
            let source = path.clone();
            if let Some(rel) = copied.get(&source) {
                *path = rel.clone();
                return;
            }
            if !source.is_file() {
                missing.push(source.display().to_string());
                return;
            }
            let name = source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "media".to_string());
            let mut unique = name.clone();
            let mut n = 2;
            while !used.insert(unique.to_lowercase()) {
                let p = Path::new(&name);
                let stem = p
                    .file_stem()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                unique = match p.extension() {
                    Some(ext) => format!("{stem} {n}.{}", ext.to_string_lossy()),
                    None => format!("{stem} {n}"),
                };
                n += 1;
            }
            match std::fs::copy(&source, media.join(&unique)) {
                Ok(_) => {
                    // Immer „/" – die Show soll auf jedem System laden.
                    let rel = PathBuf::from(format!("Media/{unique}"));
                    copied.insert(source, rel.clone());
                    *path = rel;
                }
                Err(e) => errors.push(format!("{}: {e}", source.display())),
            }
        });
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        let json = doc.to_json().map_err(|e| e.to_string())?;
        std::fs::write(folder.join(format!("{stem}.kuhplay")), json).map_err(|e| e.to_string())?;
        Ok(ExportReport {
            folder,
            copied: copied.len(),
            missing,
        })
    }

    /// Beendet die App (⌘Q / File → Quit).
    pub fn quit(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// Antwort auf „Änderungen speichern?“ beim Schließen.
pub(super) enum CloseChoice {
    Save,
    Discard,
    Cancel,
}

/// Ergebnis von [`ShowApp::export_show_with_media`].
#[derive(Debug)]
pub struct ExportReport {
    /// Angelegter Show-Ordner.
    pub folder: PathBuf,
    /// Anzahl kopierter Dateien.
    pub copied: usize,
    /// Fehlende Dateien (nicht kopiert, Pfad bleibt).
    pub missing: Vec<String>,
}
