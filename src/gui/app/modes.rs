//! Show-Mode, Panel-Layouts und Testgrid.

use super::*;

impl ShowApp {
    /// Schaltet den Show-Mode um (Editing deaktiviert/aktiviert).
    pub fn set_show_mode(&mut self, show_mode: bool) {
        // Sichtbare Bereiche je Modus: alte Anordnung merken, neue herstellen.
        if show_mode != self.show_mode {
            let current = self.panel_layout();
            self.layouts.set(self.show_mode, current);
            let next = self.layouts.get(show_mode);
            self.apply_panel_layout(next);
        }
        self.show_mode = show_mode;
        if show_mode {
            // Show-Mode: Test-Grid immer aus (kein Overlay im Playout).
            self.set_test_grid(false);
        }
        self.remote_dirty = true;
    }

    /// Aktuell sichtbare Bereiche.
    pub fn panel_layout(&self) -> crate::core::PanelLayout {
        crate::core::PanelLayout {
            masthead: self.ui.masthead_visible,
            toolbar: self.ui.toolbar_visible,
            toolbox: self.ui.toolbox_visible,
            sidebar: self.ui.sidebar_visible,
            inspector: self.ui.inspector_visible,
        }
    }

    /// Bereiche ein-/ausblenden.
    pub fn apply_panel_layout(&mut self, layout: crate::core::PanelLayout) {
        self.ui.masthead_visible = layout.masthead;
        self.ui.toolbar_visible = layout.toolbar;
        self.ui.toolbox_visible = layout.toolbox;
        self.ui.sidebar_visible = layout.sidebar;
        self.ui.inspector_visible = layout.inspector;
    }

    /// Anordnungen für Edit und Show inkl. der gerade sichtbaren (fürs Speichern).
    pub fn mode_layouts(&self) -> crate::core::ModeLayouts {
        let mut layouts = self.layouts;
        layouts.set(self.show_mode, self.panel_layout());
        layouts
    }

    /// Test-Grid über der ganzen Stage an/aus (Footer-Icon), für alle Stages.
    pub fn set_test_grid(&mut self, on: bool) {
        self.ui.test_grid = on;
        for stage in self.stages.stages_mut() {
            stage.grid = on;
            // Show-Mode: auch die Raster einzelner Regionen gehen aus.
            if self.show_mode {
                for region in &mut stage.regions {
                    region.grid = false;
                }
            }
            let _ = self.engine.send(EngineCommand::ConfigureStage {
                stage: stage.clone(),
            });
        }
        self.configure_routes();
        self.remote_dirty = true;
    }

    /// Toggelt den Show-Mode.
    pub fn toggle_show_mode(&mut self) {
        self.set_show_mode(!self.show_mode);
    }
}
