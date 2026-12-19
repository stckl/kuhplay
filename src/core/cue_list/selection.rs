//! Selektion (UUID-basiert, Mehrfachauswahl), Suche nach ID, Hoch/Runter.

use super::*;

impl CueList {
    /// Setzt die Selektion auf einen einzelnen Top-Level-Cue
    /// (`None` = Selektion löschen).
    pub fn select(&mut self, index: Option<usize>) {
        match index.filter(|i| *i < self.cues.len()) {
            Some(i) => {
                let id = self.cues[i].id;
                self.select_id(Some(id));
            }
            None => self.select_id(None),
        }
    }

    /// Setzt die Selektion auf einen einzelnen Cue per ID (auch Group-Kind;
    /// `None` = Selektion löschen).
    pub fn select_id(&mut self, id: Option<Uuid>) {
        self.selection = match id {
            Some(id) if self.find_cue(id).is_some() => vec![id],
            _ => Vec::new(),
        };
        self.selection_anchor = id.filter(|_| !self.selection.is_empty());
    }

    /// ⌘-Klick: Cue zur Selektion hinzufügen/entfernen.
    pub fn toggle_select_id(&mut self, id: Uuid) {
        if self.find_cue(id).is_none() {
            return;
        }
        if let Some(pos) = self.selection.iter().position(|s| *s == id) {
            self.selection.remove(pos);
        } else {
            self.selection.push(id);
        }
        self.selection_anchor = Some(id);
    }

    /// ⇧-Klick: Bereich von Anker bis `id` selektieren – in der sichtbaren
    /// Reihenfolge der Zeilen (auch Kinder aufgeklappter Gruppen, auch über
    /// Gruppengrenzen). Ohne Anker wie ein einfacher Klick.
    pub fn select_range_to(&mut self, id: Uuid) {
        let mut rows = Vec::new();
        for cue in &self.cues {
            rows.push(cue.id);
            if cue.cue_type == CueType::Group && !cue.collapsed {
                rows.extend(cue.children.iter().map(|c| c.id));
            }
        }
        let anchor = self
            .selection_anchor
            .and_then(|a| rows.iter().position(|r| *r == a));
        let (a, b) = match (anchor, rows.iter().position(|r| *r == id)) {
            (Some(a), Some(b)) => (a, b),
            _ => {
                self.select_id(Some(id));
                return;
            }
        };
        let (lo, hi) = (a.min(b), a.max(b));
        self.selection = rows[lo..=hi].to_vec();
    }

    /// Alle selektierten Cue-IDs (Klick-Reihenfolge, primär zuletzt).
    pub fn selection(&self) -> &[Uuid] {
        &self.selection
    }

    /// Anzahl der selektierten Cues.
    pub fn selection_len(&self) -> usize {
        self.selection.len()
    }

    /// Ist der Cue (Top-Level oder Group-Kind) selektiert?
    pub fn is_selected(&self, id: Uuid) -> bool {
        self.selection.contains(&id)
    }

    /// ID der primären Selektion (zuletzt geklickter Cue; Inspector-Quelle).
    pub fn primary_selection(&self) -> Option<Uuid> {
        self.selection.last().copied()
    }

    /// Index der primären Selektion in der Top-Level-Liste: direkt, wenn
    /// Top-Level-Cue; bei einem Group-Kind der Index der Eltern-Gruppe.
    pub fn selected_index(&self) -> Option<usize> {
        let id = self.primary_selection()?;
        Some(
            self.index_of_id(id)
                .unwrap_or_else(|| self.parent_group_index(id).unwrap_or(0)),
        )
    }

    /// Einfügeposition für „Add Cue" (nach der Selektion; bei einem
    /// selektierten Group-Kind nach der Eltern-Gruppe).
    pub fn selected_insert_index(&self) -> usize {
        self.selected_index()
            .map(|i| (i + 1).min(self.cues.len()))
            .unwrap_or(self.cues.len())
    }

    /// Primär selektierter Cue (nur lesend; auch Group-Kind).
    pub fn selected(&self) -> Option<&Cue> {
        self.primary_selection().and_then(|id| self.find_cue(id))
    }

    /// Primär selektierter Cue (mutabel; auch Group-Kind).
    pub fn selected_mut(&mut self) -> Option<&mut Cue> {
        let id = self.primary_selection()?;
        self.find_cue_mut(id)
    }

    /// Index eines Top-Level-Cues anhand seiner ID.
    pub fn index_of_id(&self, id: Uuid) -> Option<usize> {
        self.cues.iter().position(|c| c.id == id)
    }

    /// Index der Eltern-Gruppe eines Group-Kinds (Top-Level-Index).
    pub(super) fn parent_group_index(&self, child_id: Uuid) -> Option<usize> {
        self.cues
            .iter()
            .position(|c| c.children.iter().any(|ch| ch.id == child_id))
    }

    /// Sucht einen Cue rekursiv (inkl. Group-Kinder und eingespielter Kinder) per ID.
    pub fn find_cue(&self, id: Uuid) -> Option<&Cue> {
        self.cues.iter().find_map(|c| c.find(id))
    }

    /// Mutable Variante von [`CueList::find_cue`].
    pub fn find_cue_mut(&mut self, id: Uuid) -> Option<&mut Cue> {
        self.cues.iter_mut().find_map(|c| c.find_mut(id))
    }

    /// Verschiebt einen Cue um eine Position nach oben.
    /// Der Playhead folgt seinem Cue (die UUID-Selektion braucht keine
    /// Korrektur). Rückgabe: `true` bei Erfolg.
    pub fn move_up(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.cues.len() {
            return false;
        }
        self.cues.swap(index - 1, index);
        if self.cursor == index {
            self.cursor = index - 1;
        } else if self.cursor == index - 1 {
            self.cursor = index;
        }
        true
    }

    /// Verschiebt einen Cue um eine Position nach unten (siehe [`CueList::move_up`]).
    pub fn move_down(&mut self, index: usize) -> bool {
        if index + 1 >= self.cues.len() {
            return false;
        }
        self.cues.swap(index, index + 1);
        if self.cursor == index {
            self.cursor = index + 1;
        } else if self.cursor == index + 1 {
            self.cursor = index;
        }
        true
    }

    // ------------------------------------------------------------------
    // Edit-Operationen (Kontextmenü / Drag & Drop; docs/TODO-offen.md Phase 3)
    // ------------------------------------------------------------------
}
