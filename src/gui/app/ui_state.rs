//! UI-Layout-Persistenz und Workspace-Vorlagen.

use super::*;

impl ShowApp {
    /// Speichert den UI-Zustand (Panel-Sichtbarkeit, Tabs, Fenster) als
    /// JSON im `eframe::Storage` (wird von `eframe::App::save` aufgerufen).
    pub fn save_ui_state(&self, storage: &mut dyn eframe::Storage) {
        storage.set_string(crate::gui::state::UI_STATE_STORAGE_KEY, self.ui.to_json());
    }

    /// Lädt den UI-Zustand aus dem `eframe::Storage` (fehlend/ungültig →
    /// die bisherigen Werte bleiben; `from_json` liefert Defaults).
    pub fn load_ui_state(&mut self, storage: &dyn eframe::Storage) {
        if let Some(json) = storage.get_string(crate::gui::state::UI_STATE_STORAGE_KEY) {
            self.ui = crate::gui::state::UiState::from_json(&json);
            // Jeder Start zeigt zuerst, was gerade läuft.
            self.ui.sidebar_tab = SidebarTab::ActiveCues;
        }
    }

    /// Merkt sich die aktuelle Show-Datei für den nächsten Start (ohne Datei,
    /// z. B. nach „New Show": startet wieder leer).
    pub fn save_last_show(&self, storage: &mut dyn eframe::Storage) {
        let path = self
            .current_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        storage.set_string(crate::gui::state::LAST_SHOW_STORAGE_KEY, path);
    }

    /// Start-Show: die zuletzt geöffnete aus dem Storage, sonst eine leere
    /// (nicht die Demo-Show). Fehlt die Datei, startet die App leer.
    pub fn open_startup_show(&mut self, storage: Option<&dyn eframe::Storage>) {
        // Auto-Demo (Screen-Tests) spielt die Demo-Show.
        if self.autodemo.is_some() {
            return;
        }
        let last = storage
            .and_then(|s| s.get_string(crate::gui::state::LAST_SHOW_STORAGE_KEY))
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        if let Some(path) = last {
            match self.load_show(&path) {
                Ok(()) => return,
                Err(err) => tracing::warn!(%err, ?path, "letzte Show nicht geladen"),
            }
        }
        self.new_show();
    }

    /// Speichert die Workspace-Templates als JSON im `eframe::Storage`
    /// (wird von `eframe::App::save` aufgerufen).
    pub fn save_ui_templates(&self, storage: &mut dyn eframe::Storage) {
        storage.set_string(
            crate::gui::state::UI_TEMPLATES_STORAGE_KEY,
            crate::gui::state::templates_to_json(&self.workspace_templates),
        );
    }

    /// Speichert das aktuelle UI-Layout als Workspace-Template
    /// („Workspace Templates"). Gleicher Name → ersetzt (Rename-Semantik);
    /// leerer Name → ignoriert.
    pub fn save_workspace_template(&mut self, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let layout = self.ui.clone();
        self.workspace_templates.retain(|t| t.name != name);
        self.workspace_templates
            .push(crate::gui::state::WorkspaceTemplate { name, layout });
    }

    /// Wendet ein Workspace-Template an (Layout wiederherstellen).
    /// Laufzeit-Zustand (Find-Leiste) bleibt erhalten.
    pub fn apply_workspace_template(&mut self, index: usize) {
        if let Some(template) = self.workspace_templates.get(index) {
            let find = self.ui.find.clone();
            let mut layout = template.layout.clone();
            layout.find = find;
            self.ui = layout;
        }
    }

    /// Löscht ein Workspace-Template.
    pub fn delete_workspace_template(&mut self, index: usize) {
        if index < self.workspace_templates.len() {
            self.workspace_templates.remove(index);
        }
    }
}
