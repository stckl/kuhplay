//! Broken Cues: Warnungs-Zähler, Sprung zum ersten Problem.

use super::*;

impl ShowApp {
    /// Aktualisiert den Broken-Cache (max. alle 2 s – Dateisystem-Checks
    /// nicht jeden Frame; siehe [`crate::gui::problems::cue_problems`]).
    /// Gruppen-Kinder werden einzeln gecacht (✕ in der eingerückten Zeile);
    /// der Footer-Zähler zählt nur Top-Level-Cues (kein Doppelzählen).
    pub fn refresh_problems(&mut self) {
        let stale = self
            .problems_at
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(2));
        if !stale {
            return;
        }
        self.problems_at = Some(Instant::now());
        let mut found = Vec::new();
        for cart_idx in 0..self.carts.cart_count() {
            let list = self.carts.cart(cart_idx);
            for (index, cue) in list.cues().iter().enumerate() {
                let cue_problems = crate::gui::problems::cue_problems(cue, self);
                if !cue_problems.is_empty() {
                    found.push(BrokenCue {
                        cart: cart_idx,
                        index,
                        id: cue.id,
                        child: false,
                        problems: cue_problems,
                    });
                }
                // Alle Nachfahren (auch verschachtelte Gruppen).
                let mut stack: Vec<&Cue> = cue.children.iter().collect();
                while let Some(child) = stack.pop() {
                    let child_problems = crate::gui::problems::cue_problems(child, self);
                    if !child_problems.is_empty() {
                        found.push(BrokenCue {
                            cart: cart_idx,
                            index,
                            id: child.id,
                            child: true,
                            problems: child_problems,
                        });
                    }
                    stack.extend(child.children.iter());
                }
            }
        }
        self.problems = found;
    }

    /// Anzahl kaputter Cues (Footer: „⚠ N"; Top-Level-Cues, Gruppen-
    /// Kinder zählen nicht doppelt).
    /// Anzeige-Name der Engine (Workspace-Status-Fenster, Footer).
    pub fn engine_name(&self) -> &str {
        &self.engine_label
    }

    /// DeckLink-Statistik aus dem EngineHandle (frames, late, dropped, queued) – G4.
    pub fn engine_decklink_stats(&self) -> (u64, u64, u64, u64) {
        let st = self.engine.decklink_stats.lock_safe();
        (st.frames, st.late, st.dropped, st.queued)
    }

    pub fn broken_count(&mut self) -> usize {
        self.refresh_problems();
        self.problems.iter().filter(|b| !b.child).count()
    }

    /// Probleme des ersten kaputten Cues (Tooltip des Footer-Indikators).
    pub fn first_broken_problems(&mut self) -> Option<Vec<String>> {
        self.refresh_problems();
        self.problems
            .iter()
            .find(|b| !b.child)
            .map(|b| b.problems.clone())
    }

    /// Springt zum ersten kaputten Cue (Footer-Indikator: Cart aktivieren,
    /// Cue selektieren + Playhead setzen).
    pub fn jump_to_first_broken(&mut self) {
        self.refresh_problems();
        let Some((cart, index)) = self
            .problems
            .iter()
            .find(|b| !b.child)
            .map(|b| (b.cart, b.index))
        else {
            return;
        };
        if self.carts.active_index() != cart {
            let _ = self.carts.set_active(cart);
        }
        let list = self.carts.active_mut();
        list.select(Some(index));
        list.set_cursor(index);
    }

    /// Probleme eines einzelnen Cues (gecacht; für das ✕ in der Cue-Liste,
    /// Phase 2). Funktioniert auch für Gruppen-Kinder (eigener Eintrag);
    /// die Gruppe rollt Kinder-Probleme zusätzlich hoch.
    pub fn problems_of(&mut self, cue: &Cue) -> Vec<String> {
        self.refresh_problems();
        self.problems
            .iter()
            .find(|b| b.id == cue.id)
            .map(|b| b.problems.clone())
            .unwrap_or_default()
    }
}
