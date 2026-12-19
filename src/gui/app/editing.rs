//! Edit-Aktionen: Cues anlegen, löschen, duplizieren, gruppieren, Eigenschaften kopieren.

use super::*;

impl ShowApp {
    /// Fügt einen Cue des Typs nach der Selektion ein,
    /// nummeriert ihn automatisch (höchste vorhandene Nummer + 1, nie
    /// doppelt) und selektiert ihn.
    pub fn add_cue(&mut self, cue_type: CueType) {
        let list = self.carts.active_mut();
        let at = list.selected_insert_index();
        let n = list.next_free_number();
        let mut cue = Cue::new(n.to_string(), format!("New Cue {n}"), cue_type);
        // Wait-Cue: sinnvolle Vorgabe-Dauer statt 0.
        if cue_type == CueType::Wait {
            cue.duration = std::time::Duration::from_secs(1);
        }
        // Fade-Cue: 3 s, dB-Kurve (docs/AUFTRAG-fade.md §2).
        if cue_type == CueType::Fade {
            cue.duration = std::time::Duration::from_secs(3);
            cue.fade_curve = crate::core::FadeCurve::Decibel;
        }
        // Text-Cue: leerer Text-Inhalt als Vorgabe (sonst „kaputt").
        if cue_type == CueType::Text {
            cue.text_content = Some(crate::core::TextContent::default());
        }
        // Network-Cue: leere Nachricht mit Platzhalter-Ziel als Vorgabe.
        if cue_type == CueType::Network {
            cue.network = Some(crate::core::NetworkMessage::default());
        }
        // MIDI-Cue: Note On C4 als Vorgabe.
        if cue_type == CueType::Midi {
            cue.midi = Some(crate::core::MidiMessage::default());
        }
        // Light-Cue: Universe 0, Kanal 1 auf 255 (Broadcast) als Vorgabe.
        if cue_type == CueType::Light {
            cue.light = Some(crate::core::LightMessage::default());
        }
        // Companion-Cue: localhost:8000, Seite 1, Button 0/0 press.
        if cue_type == CueType::Companion {
            cue.companion = Some(crate::core::CompanionTrigger::default());
        }
        // Timecode-Cue: Trigger 01:00:00:00 @ 25 fps als Vorgabe.
        if cue_type == CueType::Timecode {
            cue.tc_trigger = Some(crate::core::Timecode::from_hmsf(
                1,
                0,
                0,
                0,
                crate::core::Fps::Fps25,
            ));
        }
        // Script-Cue: Hallo-Welt-Vorgabe (sonst „kaputt" wegen leerem Script).
        if cue_type == CueType::Script {
            cue.script = "console.log(\"hello from kuhplay\");".to_string();
        }
        list.insert(at, cue);
        list.select(Some(at));
    }

    /// Legt aus einer Datei (Drag & Drop aus dem Finder, docs/TODO-offen.md Phase 6)
    /// einen passenden Cue an: Endung → Cue-Typ (siehe [`cue_type_for_file`]),
    /// Datei als Target, Dateiname als Cue-Name; neuer Cue wird selektiert.
    /// Im Show-Mode oder bei unbekannter Endung → `None`.
    /// Rückgabe: ID des neuen Cues. Public für headless GUI-Tests.
    /// Datei-Drop: legt je Datei einen Cue an der Drop-Position an (davor/
    /// dahinter bzw. in die Gruppe, wie beim Verschieben). Ohne Zeile unter
    /// dem Zeiger (macOS meldet beim Ziehen nicht immer die Position): hinter
    /// den ausgewählten Cue, sonst ans Ende. Mehrere Dateien bleiben in ihrer
    /// Reihenfolge zusammen. Rückgabe: IDs der neuen Cues.
    pub fn add_cues_from_files(
        &mut self,
        paths: &[PathBuf],
        target: Option<(Uuid, DropPlace)>,
    ) -> Vec<Uuid> {
        if self.show_mode {
            return Vec::new();
        }
        let list = self.carts.active();
        let mut at = target
            .filter(|(t, _)| list.find_cue(*t).is_some())
            .or_else(|| {
                list.primary_selection()
                    .filter(|id| list.find_cue(*id).is_some())
                    .map(|id| (id, DropPlace::After))
            });
        let mut added = Vec::new();
        for path in paths {
            let stage = self.stages.names().into_iter().next();
            let number = self.carts.active().next_free_number();
            let Some(cue) = cue_from_file(number, path, stage.as_deref()) else {
                continue;
            };
            let id = cue.id;
            self.carts.active_mut().insert_at(at, cue);
            // Die nächste Datei direkt dahinter (Reihenfolge bleibt).
            at = Some((id, DropPlace::After));
            added.push(id);
        }
        if let Some(last) = added.last() {
            self.carts.active_mut().select_id(Some(*last));
        }
        added
    }

    pub fn add_cue_from_file(&mut self, path: &Path) -> Option<Uuid> {
        if self.show_mode {
            return None;
        }
        let stage = self.stages.names().into_iter().next();
        let list = self.carts.active_mut();
        let cue = cue_from_file(list.next_free_number(), path, stage.as_deref())?;
        let at = list.cues().len();
        let id = cue.id;
        list.insert(at, cue);
        list.select(Some(at));
        Some(id)
    }

    /// Löscht den Cue an `index` (aktiver Cart) – ein laufender Cue wird
    /// vorher gestoppt (Engine `Stop`), sonst würde er nach dem Löschen
    /// weiterlaufen (gelöschte Cues werden mitgestoppt).
    pub fn delete_cue_at(&mut self, index: usize) {
        if let Some(cue) = self.carts.active().cues().get(index) {
            let id = cue.id;
            let commands = self.carts.stop_running(id);
            self.dispatch(commands);
        }
        let _ = self.carts.active_mut().remove(index);
    }

    /// Löscht einen Cue per ID (Top-Level oder Group-Kind, docs/TODO-offen.md Phase 3
    /// Item 7) – ein laufender Cue wird vorher gestoppt.
    pub fn delete_cue_by_id(&mut self, id: Uuid) {
        let commands = self.carts.stop_running(id);
        self.dispatch(commands);
        let _ = self.carts.active_mut().remove_by_id(id);
    }

    /// Löscht die primäre Selektion (stoppt sie vorher, siehe
    /// `delete_cue_by_id`; auch Group-Kind möglich).
    pub fn delete_selected(&mut self) {
        if let Some(id) = self.carts.active().primary_selection() {
            self.delete_cue_by_id(id);
        }
    }

    /// Dupliziert Cues per ID (Kontextmenü „Duplicate", Mehrfachauswahl).
    /// Rückgabe: IDs der Kopien.
    pub fn duplicate_cues(&mut self, ids: &[Uuid]) -> Vec<Uuid> {
        self.carts.active_mut().duplicate_ids(ids)
    }

    /// Zwischenablage für Cue-Properties gefüllt?
    pub fn has_properties_clipboard(&self) -> bool {
        self.properties_clipboard.is_some()
    }

    /// „Copy Cue Properties" (Edit-Menü): serialisiert die Properties des
    /// selektierten Cues (ohne ID/Nummer/Status/Kinder) in die Zwischenablage.
    pub fn copy_cue_properties(&mut self) {
        const PROTECTED: &[&str] = &[
            "id",
            "number",
            "status",
            "children",
            "parent_group",
            "group_iterations_done",
            "jump_done",
        ];
        if let Some(cue) = self.carts.selected() {
            if let Ok(mut json) = serde_json::to_value(cue) {
                if let Some(obj) = json.as_object_mut() {
                    for key in PROTECTED {
                        obj.remove(*key);
                    }
                }
                self.properties_clipboard = Some(json);
            }
        }
    }

    /// „Paste Cue Properties": Properties aus der Zwischenablage auf alle
    /// selektierten Cues mergen (ID/Nummer/Status bleiben).
    pub fn paste_cue_properties(&mut self) -> usize {
        let Some(props) = self.properties_clipboard.clone() else {
            return 0;
        };
        let ids = self.carts.active().selection().to_vec();
        let mut applied = 0;
        for id in ids {
            if self.remote_update_cue(id, props.clone()).is_ok() {
                applied += 1;
            }
        }
        applied
    }

    /// Gruppiert Cues per ID zu einem neuen Group-Cue (Kontextmenü
    /// „Group Cues"). Rückgabe: ID der neuen Gruppe.
    pub fn group_cues(&mut self, ids: &[Uuid]) -> Option<Uuid> {
        self.carts.active_mut().group_ids(ids)
    }

    /// Setzt den Armed-Zustand mehrerer Cues (Kontextmenü „Arm/Disarm",
    /// Mehrfachauswahl; auch Group-Kinder).
    pub fn set_cues_armed(&mut self, ids: &[Uuid], armed: bool) {
        let list = self.carts.active_mut();
        for id in ids {
            if let Some(cue) = list.find_cue_mut(*id) {
                cue.is_armed = armed;
            }
        }
    }

    /// Setzt die Anzeigefarbe mehrerer Cues (Kontextmenü „Set Color",
    /// Mehrfachauswahl; auch Group-Kinder).
    pub fn set_cues_color(&mut self, ids: &[Uuid], color: Option<[u8; 3]>) {
        let list = self.carts.active_mut();
        for id in ids {
            if let Some(cue) = list.find_cue_mut(*id) {
                cue.color = color;
            }
        }
    }

    /// Verschiebt den selektierten Cue um `delta` (−1 = hoch, +1 = runter).
    pub fn move_selected(&mut self, delta: i32) {
        let Some(i) = self.carts.selected_index() else {
            return;
        };
        let list = self.carts.active_mut();
        if delta < 0 {
            list.move_up(i);
        } else {
            list.move_down(i);
        }
    }

    /// Setzt den Armed-Zustand des selektierten Cues.
    pub fn set_selected_armed(&mut self, armed: bool) {
        if let Some(cue) = self.carts.selected_mut() {
            cue.is_armed = armed;
        }
    }

    /// Setzt die Anzeigefarbe des selektierten Cues („Cue Color",
    /// `None` = keine Farbe).
    pub fn set_selected_color(&mut self, color: Option<[u8; 3]>) {
        if let Some(cue) = self.carts.selected_mut() {
            cue.color = color;
        }
    }

    /// Waveform-Peaks für eine Datei (gecacht; `None` bei Dekodierfehler).
    pub fn waveform_for(&mut self, path: &Path) -> Option<std::sync::Arc<Waveform>> {
        self.waveforms.get_or_compute(path, WAVEFORM_BUCKETS)
    }

    /// Zuletzt aufgetretener Fehler (für die Footer-Fehleranzeige + Tests).
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Verwirft die angezeigte Fehlermeldung (Footer „×").
    pub fn dismiss_error(&mut self) {
        self.last_error = None;
    }
}

/// Cue für eine gedroppte Datei (Typ aus der Endung; `None` = nicht abspielbar).
pub(super) fn cue_from_file(
    number: impl std::fmt::Display,
    path: &Path,
    stage: Option<&str>,
) -> Option<Cue> {
    let cue_type = cue_type_for_file(path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let mut cue = Cue::new(number.to_string(), name, cue_type);
    // Bild-Cues gleich auf die erste Stage (sonst wären sie nirgends zu sehen),
    // alle auf denselben Layer: der zuletzt gestartete liegt dann obenauf.
    if let Some(stage) = stage {
        let layer = match cue_type {
            CueType::Video | CueType::Image | CueType::Html => Some(1),
            _ => None,
        };
        if let Some(layer) = layer {
            cue = cue
                .with_stage(stage)
                .with_layer(layer)
                .with_surface(crate::core::SurfaceGeometry::fit());
        }
    }
    Some(match cue_type {
        // HTML: Seite als Datei-Quelle (der Renderer lädt sie).
        CueType::Html => cue.with_html_source(crate::core::HtmlSource::file(path)),
        _ => cue.with_target(path.to_string_lossy()),
    })
}
