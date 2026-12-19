//! Tastatur: globale Hotkeys und Textfeld-Gate.

use super::*;

impl ShowApp {
    /// Wählt den vorherigen oder nächsten Top-Level-Cue aus.
    pub fn select_relative(&mut self, delta: i32) {
        let cues = self.carts.active().cues();
        let Some(last) = cues.len().checked_sub(1) else {
            return;
        };
        let index = match self.carts.selected_index() {
            Some(index) => (index as i64 + i64::from(delta)).clamp(0, last as i64) as usize,
            None => 0,
        };
        let id = cues[index].id;
        self.carts.select_id(Some(id));
    }

    /// Löscht die Nummern der ausgewählten Cues.
    pub fn delete_selected_numbers(&mut self) {
        for id in self.carts.active().selection().to_vec() {
            if let Some(cue) = self.carts.find_cue_any_mut(id) {
                cue.number.clear();
            }
        }
        self.remote_dirty = true;
    }

    /// Schaltet das Flag der ausgewählten Cues um.
    pub fn toggle_selected_flags(&mut self) {
        for id in self.carts.active().selection().to_vec() {
            if let Some(cue) = self.carts.find_cue_any_mut(id) {
                cue.flagged = !cue.flagged;
            }
        }
        self.remote_dirty = true;
    }

    /// Globale Hotkeys (docs/TODO-offen.md Phase 5): liest die zentrale
    /// Tabelle [`shortcuts::ALL`] – Space = GO, Esc = Panic, ↑/↓ = Playhead,
    /// ⌘+↑/↓ = Cue auswählen, ⇧⌘+↑/↓ = Playhead, ⌥⌘+↑/↓ = Cue verschieben,
    /// ⌘+Ziffer = neue Cues, ⌘F/⌘G = Find, ⇧⌘D = Duplicate, ⌘D = Nummern löschen, ⌘I/L/K = Panels, ⌘N/O/S/⇧⌘S/Q = Datei.
    /// Public für headless GUI-Tests (tests/gui_interaction.rs).
    ///
    /// Gate: Nur ein fokussiertes **Textfeld** blockiert Space/Esc (dort
    /// sollen die Tasten im Feld wirken). egui 0.30 kann das nicht selbst
    /// erkennen (Slider fordern genau wie Textfelder Fokus beim Klick),
    /// daher registrieren die Zeichenfunktionen ihre Textfeld-IDs in
    /// [`ShowApp::text_field_ids`] und der Gate-Wert wird pro Frame in
    /// [`ShowApp::text_field_active`] gecacht (Esc löscht den Fokus bereits
    /// in egui's `begin_pass`, bevor die Hotkeys laufen – eine Live-Abfrage
    /// wäre auf der Esc-Frame daher immer leer). Pfeiltasten blockiert
    /// zusätzlich JEDES fokussierte Widget, weil Slider/Textfelder Pfeile
    /// selbst konsumieren (Wert/Cursor ändern).
    pub fn handle_hotkeys(&mut self, ctx: &egui::Context) {
        let text_input = self.text_field_active;
        let any_focus = ctx.memory(|m| m.focused().is_some());
        // WICHTIG: Innerhalb von `ctx.input` darf KEINE andere
        // `ctx`-Methode aufgerufen werden (`Context::input` hält den
        // Write-Lock – `ctx.memory_mut`/`send_viewport_cmd` im Closure
        // deadlocken). Daher: erst matchende Aktionen sammeln, dann
        // außerhalb des Closures dispatchen.
        let mut matched: Vec<ShortcutAction> = Vec::new();
        // Cue-Hotkey-Trigger (unabhängig vom Playhead).
        let pressed_names: Vec<String> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if !(modifiers.command || modifiers.ctrl || modifiers.alt) => {
                        Some(format!("{key:?}"))
                    }
                    _ => None,
                })
                .collect()
        });
        // Nicht beim Tippen in Textfeldern; ⌘/Ctrl/Alt-Kombinationen (oben
        // gefiltert) sind App-Shortcuts.
        if !pressed_names.is_empty() && !text_input {
            let names = pressed_names.clone();
            self.fire_matching_triggers(
                |t| matches!(t, crate::core::CueTrigger::Hotkey(h) if names.iter().any(|n| n == h)),
            );
        }
        // Einzeltasten wie S/P/L/V: ein Cue-Hotkey auf derselben Taste hat
        // Vorrang (sonst würde beides auslösen).
        let cue_hotkeys = self.cue_hotkey_names();
        ctx.input(|i| {
            // Eine zentrale Tabelle (docs/TODO-offen.md Phase 5): Menüanzeige,
            // Shortcuts-Fenster und dieses Verhalten lesen alle aus
            // `shortcuts::ALL` – so kann nichts auseinanderlaufen.
            for sc in shortcuts::ALL {
                let Some(key) = sc.key else { continue };
                // `=`, `-`, `>`, `<` kommen layoutunabhängig als Zeichen (unten).
                if sc.action.typed_char().is_some() {
                    continue;
                }
                if !i.key_pressed(key) || !sc.matches(key, &i.modifiers) {
                    continue;
                }
                let plain = !(sc.modifiers.command || sc.modifiers.alt || sc.modifiers.ctrl);
                if plain && key != Key::Space && cue_hotkeys.contains(&format!("{key:?}")) {
                    continue;
                }
                // Esc wie in QLab: einmal = Panic, zweimal = harter Stopp.
                // Eine gehaltene Taste (Auto-Repeat) ist kein zweites Drücken.
                if key == Key::Escape && !fresh_press(i, key) {
                    continue;
                }
                matched.push(sc.action);
            }
            if !(i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt) {
                for event in &i.events {
                    let egui::Event::Text(text) = event else {
                        continue;
                    };
                    for sc in shortcuts::ALL {
                        if sc.action.typed_char() == Some(text.as_str())
                            && !matched.contains(&sc.action)
                        {
                            matched.push(sc.action);
                        }
                    }
                }
            }
        });
        // Esc im Vollbild-Ausgabefenster (eigener Fokus) zählt wie Esc hier.
        let output_panics = self
            .output_panic_requests
            .swap(0, std::sync::atomic::Ordering::Relaxed);
        for _ in 0..output_panics {
            self.panic();
        }
        if self
            .output_leave_requests
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.close_fullscreen_output();
        }
        let mut consume_space = false;
        for action in matched {
            let editable = !self.show_mode;
            match action {
                // Space = GO – auch wenn z. B. ein Slider fokussiert ist;
                // nur Textfelder (Tippen) blockieren. Das Event
                // wird konsumiert, damit ein fokussierter Button
                // (Tab-Fokus) nicht zusätzlich feuert (kein Doppel-GO).
                ShortcutAction::Go => {
                    if text_input {
                        continue;
                    }
                    self.pending_go = true;
                    consume_space = true;
                }
                // Esc = Panic – nicht während Texteingabe (Esc beendet
                // dort die Eingabe und räumt den Fokus auf).
                ShortcutAction::PanicAll => {
                    if text_input {
                        continue;
                    }
                    self.panic();
                }
                // ⇧Esc: Vollbild-Ausgabe verlassen (Esc selbst ist immer Panic).
                ShortcutAction::CloseOutput => {
                    if text_input {
                        continue;
                    }
                    self.close_fullscreen_output();
                }
                // Nackte Klammern: Pause All / Resume All –
                // nicht während Texteingabe.
                ShortcutAction::PauseAll => {
                    if text_input {
                        continue;
                    }
                    self.pause_all();
                }
                ShortcutAction::ResumeAll => {
                    if text_input {
                        continue;
                    }
                    self.resume_all();
                }
                ShortcutAction::ResetAll => {
                    if text_input {
                        continue;
                    }
                    self.reset_all();
                }
                // Pfeile: Playhead bewegen (nackt) bzw. selektierten Cue
                // verschieben (⌘/⌥⌘). Pfeiltasten blockiert zusätzlich
                // JEDES fokussierte Widget (Slider/Textfelder konsumieren
                // Pfeile selbst).
                ShortcutAction::PlayheadUp => {
                    if any_focus {
                        continue;
                    }
                    let c = self.carts.cursor().saturating_sub(1);
                    self.carts.set_cursor(c);
                }
                ShortcutAction::PlayheadDown => {
                    if any_focus {
                        continue;
                    }
                    self.carts.set_cursor(self.carts.cursor() + 1);
                }
                ShortcutAction::SelectPrevious => {
                    if any_focus {
                        continue;
                    }
                    self.select_relative(-1);
                }
                ShortcutAction::SelectNext => {
                    if any_focus {
                        continue;
                    }
                    self.select_relative(1);
                }
                ShortcutAction::DeleteCueNumbers => {
                    if !editable || text_input {
                        continue;
                    }
                    self.delete_selected_numbers();
                }
                ShortcutAction::ToggleFlag => {
                    if !editable || text_input {
                        continue;
                    }
                    self.toggle_selected_flags();
                }
                ShortcutAction::MoveCueUp => {
                    if any_focus || !editable {
                        continue;
                    }
                    self.move_selected(-1);
                }
                ShortcutAction::MoveCueDown => {
                    if any_focus || !editable {
                        continue;
                    }
                    self.move_selected(1);
                }
                // ⌘0–⌘9: neuen Cue des Typs anlegen (Cues-Menü).
                ShortcutAction::NewCue(cue_type) => {
                    if !editable {
                        continue;
                    }
                    self.add_cue(cue_type);
                }
                ShortcutAction::ToggleInspector => {
                    self.ui.inspector_visible = !self.ui.inspector_visible;
                }
                ShortcutAction::ToggleSidebar => {
                    self.ui.sidebar_visible = !self.ui.sidebar_visible;
                }
                ShortcutAction::ToggleToolbox => {
                    self.ui.toolbox_visible = !self.ui.toolbox_visible;
                }
                ShortcutAction::NewShow => self.new_show(),
                ShortcutAction::OpenShow => self.open_show_dialog(ctx),
                ShortcutAction::SaveShow => self.save_show_dialog(ctx),
                ShortcutAction::SaveShowAs => self.save_show_as_dialog(ctx),
                ShortcutAction::WorkspaceSettings => {
                    self.ui.workspace_settings_open = true;
                }
                ShortcutAction::Quit => self.quit(ctx),
                // ⌘F: Find-Leiste toggeln + Fokus; ⌘G: nächster Treffer.
                ShortcutAction::Find => {
                    // F1.6: Find ist im Show-Mode gesperrt.
                    if self.show_mode {
                        continue;
                    }
                    self.ui.find.open = !self.ui.find.open;
                    if self.ui.find.open {
                        ctx.memory_mut(|m| m.request_focus(cue_table::find_bar_id()));
                    } else {
                        self.ui.find.query.clear();
                        self.ui.find.current = 0;
                    }
                }
                ShortcutAction::FindNext => {
                    if !self.ui.find.open {
                        self.ui.find.open = true;
                        ctx.memory_mut(|m| m.request_focus(cue_table::find_bar_id()));
                    }
                    self.find_next();
                }
                // ⌫/Delete/⌘⌫: selektierten Cue löschen – nur Edit-Mode
                // und nie während Texteingabe/anderem Fokus.
                ShortcutAction::DeleteCue => {
                    if text_input || any_focus || !editable {
                        continue;
                    }
                    self.delete_selected();
                }
                ShortcutAction::DuplicateCues => {
                    if !editable {
                        continue;
                    }
                    let ids = self.carts.active().selection().to_vec();
                    if !ids.is_empty() {
                        self.duplicate_cues(&ids);
                    }
                }
                ShortcutAction::GroupCues => {
                    if !editable {
                        continue;
                    }
                    let ids = self.carts.active().selection().to_vec();
                    if !ids.is_empty() {
                        self.group_cues(&ids);
                    }
                }
                // Wie QLab (Einzeltasten und ⌘-Kürzel): nie beim Tippen.
                other => {
                    if text_input {
                        continue;
                    }
                    if other == ShortcutAction::AuditionGo {
                        consume_space = true;
                    }
                    self.run_qlab_action(other, ctx);
                }
            }
        }
        if consume_space {
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key {
                            key: Key::Space,
                            pressed: true,
                            ..
                        }
                    )
                });
            });
        }
    }

    /// Find (⌘F/⌘G, docs/TODO-offen.md Phase 5): nächster Treffer – Playhead +
    /// Selektion springen dorthin (Auto-Scroll scrollt zur Cursor-Zeile).
    /// Public für headless GUI-Tests.
    pub fn find_next(&mut self) {
        let list = self.carts.active_mut();
        cue_table::find_next_hit(list, &mut self.ui.find);
    }

    /// Führt ein ausstehendes Space-GO aus (in `update` nach den Panels,
    /// damit Hotkeys nicht mit fokussierten Buttons kollidieren).
    /// Public für headless GUI-Tests (tests/gui_interaction.rs).
    pub fn flush_pending_go(&mut self) {
        if self.pending_go {
            self.pending_go = false;
            self.go_now();
        }
    }

    /// `true`, wenn aktuell ein Textfeld fokussiert ist (Hotkey-Gate:
    /// Textfelder sollen die Tasten selbst bekommen). Nutzt die
    /// Textfeld-Registrierung des vorherigen Frames (siehe
    /// [`ShowApp::text_field_ids`]) – plus den Zellen-Editor der Cue-Tabelle
    /// (docs/TODO-offen.md Phase 3: Esc bricht den Inline-Edit ab statt Panic).
    pub fn text_field_focused(&self, ctx: &egui::Context) -> bool {
        let Some(focused) = ctx.memory(|m| m.focused()) else {
            return false;
        };
        if self.text_field_ids_prev.contains(&focused) {
            return true;
        }
        ctx.data_mut(|d| d.get_temp::<egui::Id>(crate::gui::cue_table::cell_edit_active_id()))
            .is_some_and(|edit_id| edit_id == focused)
    }

    /// Übernimmt die Textfeld-Registrierung: das aktuelle Frame wird zum
    /// „vorherigen" (die Hotkeys lesen die Registrierung des Vor-Frames –
    /// ein Frame Verzögerung ist unkritisch, da Felder vor dem Anklicken
    /// bereits existieren müssen). Public für headless GUI-Tests.
    pub fn swap_text_field_registry(&mut self) {
        std::mem::swap(&mut self.text_field_ids_prev, &mut self.text_field_ids);
        self.text_field_ids.clear();
    }
}

/// Wurde `key` in diesem Frame neu gedrückt (kein Auto-Repeat)?
pub(super) fn fresh_press(input: &egui::InputState, key: egui::Key) -> bool {
    input.events.iter().any(|e| {
        matches!(
            e,
            egui::Event::Key { key: k, pressed: true, repeat: false, .. } if *k == key
        )
    })
}
