//! Edit-Operationen: Verschieben, Drag & Drop, Duplizieren, Gruppieren, Einklappen.

use super::*;

impl CueList {
    /// Verschiebt einen Top-Level-Cue an die Position `to` (Drag & Drop
    /// zum Umsortieren). Der Playhead folgt dem verschobenen Cue.
    pub fn move_to(&mut self, from: usize, to: usize) {
        if from >= self.cues.len() {
            return;
        }
        let cue = self.cues.remove(from);
        let to = to.min(self.cues.len());
        self.cues.insert(to, cue);
        // Playhead-Korrektur: folgt dem Cue, sonst Positionen angleichen.
        if self.cursor == from {
            self.cursor = to;
        } else {
            let mut c = self.cursor;
            if c > from {
                c -= 1;
            }
            if c >= to {
                c += 1;
            }
            self.cursor = c.min(self.cues.len());
        }
    }

    /// Verschiebt einen Top-Level-Cue als letztes Kind in eine Gruppe
    /// (Drag & Drop auf eine Gruppen-Zeile).
    pub fn move_into_group(&mut self, cue_index: usize, group_index: usize) -> bool {
        if cue_index >= self.cues.len() || group_index >= self.cues.len() {
            return false;
        }
        if cue_index == group_index || self.cues[group_index].cue_type != CueType::Group {
            return false;
        }
        let cue = self.cues.remove(cue_index);
        if self.cursor > cue_index {
            self.cursor -= 1;
        }
        // Gruppen-Index nach dem Entfernen korrigieren.
        let group_index = if group_index > cue_index {
            group_index - 1
        } else {
            group_index
        };
        let moved_id = cue.id;
        self.cues[group_index].children.push(cue);
        self.select_id(Some(moved_id));
        true
    }

    /// Drag & Drop per ID – auch für Kinder einer Gruppe: `target` ist die
    /// Zeile, auf die gezogen wurde. Gruppe → als letztes Kind hinein; sonst
    /// an die Stelle der Zielzeile in deren Liste (oberste Ebene oder Gruppe).
    /// In derselben Liste nach unten gezogen landet der Cue hinter dem Ziel,
    /// nach oben davor (wie [`Self::move_to`]). Rückgabe: `true` bei Erfolg.
    pub fn move_by_id(&mut self, dragged: Uuid, target: Uuid, into_group: bool) -> bool {
        self.move_ids_by_id(&[dragged], target, into_group)
    }

    /// Wie [`Self::move_by_id`], aber für mehrere Cues (Drag einer
    /// Mehrfachauswahl). Die Cues landen zusammenhängend in List-Reihenfolge
    /// am Ziel; Kinder einer mitgezogenen Gruppe bleiben in ihrer Gruppe.
    /// Liegen alle Cues in der Liste des Ziels vor ihm, landen sie dahinter,
    /// sonst davor. Die verschobenen Cues bleiben selektiert.
    pub fn move_ids_by_id(&mut self, ids: &[Uuid], target: Uuid, into_group: bool) -> bool {
        let place = if into_group {
            DropPlace::Into
        } else {
            let to = locate(&self.cues, target);
            let down = to.is_some_and(|to| {
                ids.iter().all(|id| {
                    locate(&self.cues, *id).is_some_and(|from| from.0 == to.0 && from.1 < to.1)
                })
            });
            if down {
                DropPlace::After
            } else {
                DropPlace::Before
            }
        };
        self.move_ids_to(ids, target, place)
    }

    /// Verschiebt Cues (auch eine Mehrfachauswahl) an eine genaue Stelle
    /// relativ zur Zielzeile: davor, dahinter (in deren Liste) oder in die
    /// Ziel-Gruppe (als letzte bzw. erste Kinder). Die Cues bleiben in
    /// List-Reihenfolge zusammen; Kinder einer mitgezogenen Gruppe bleiben in
    /// ihrer Gruppe. Die verschobenen Cues bleiben selektiert.
    pub fn move_ids_to(&mut self, ids: &[Uuid], target: Uuid, place: DropPlace) -> bool {
        let into_group = matches!(place, DropPlace::Into | DropPlace::IntoFirst);
        if ids.contains(&target) {
            return false;
        }
        // Eine Gruppe nicht in sich selbst bzw. eines ihrer Kinder schieben.
        if ids.iter().any(|id| {
            self.find_cue(*id)
                .is_some_and(|c| contains_id(&c.children, target))
        }) {
            return false;
        }
        if into_group
            && self
                .find_cue(target)
                .is_none_or(|c| c.cue_type != CueType::Group)
        {
            return false;
        }
        if locate(&self.cues, target).is_none() {
            return false;
        }
        // Nur die äußersten Cues bewegen (Kinder einer mitgezogenen Gruppe
        // wandern mit ihr), in List-Reihenfolge.
        let mut order = Vec::new();
        document_order(&self.cues, &mut order);
        let moved: Vec<Uuid> = order
            .into_iter()
            .filter(|id| ids.contains(id))
            .filter(|id| {
                !ids.iter().any(|other| {
                    other != id
                        && self
                            .find_cue(*other)
                            .is_some_and(|c| contains_id(&c.children, *id))
                })
            })
            .collect();
        if moved.is_empty() {
            return false;
        }
        let cursor_id = self.cues.get(self.cursor).map(|c| c.id);
        let cues: Vec<Cue> = moved
            .iter()
            .filter_map(|id| take(&mut self.cues, *id))
            .collect();
        if into_group {
            let Some(group) = self.find_cue_mut(target) else {
                return false;
            };
            let at = if place == DropPlace::IntoFirst {
                0
            } else {
                group.children.len()
            };
            for (offset, mut cue) in cues.into_iter().enumerate() {
                cue.parent_group = Some(target);
                group.children.insert(at + offset, cue);
            }
        } else {
            // Zielliste + Position (nach dem Entnehmen neu bestimmt).
            let Some(at) = locate(&self.cues, target) else {
                return false;
            };
            let index = at.1 + usize::from(place == DropPlace::After);
            let (list, parent) = match at.0 {
                None => (&mut self.cues, None),
                Some(group_id) => match self.find_cue_mut(group_id) {
                    Some(group) => (&mut group.children, Some(group_id)),
                    None => return false,
                },
            };
            let index = index.min(list.len());
            for (offset, mut cue) in cues.into_iter().enumerate() {
                cue.parent_group = parent;
                list.insert(index + offset, cue);
            }
        }
        // Playhead bleibt beim selben Cue (sonst an seiner Stelle).
        if let Some(id) = cursor_id {
            if let Some(index) = self.cues.iter().position(|c| c.id == id) {
                self.cursor = index;
            }
        }
        self.cursor = self.cursor.min(self.cues.len());
        self.selection_anchor = moved.last().copied();
        self.selection = moved;
        true
    }

    /// Dupliziert einen Top-Level-Cue (tiefe Kopie inkl. Group-Kinder mit
    /// frischen UUIDs, „Duplicate"). Rückgabe: Index der Kopie.
    pub fn duplicate(&mut self, index: usize) -> Option<usize> {
        if index >= self.cues.len() {
            return None;
        }
        let mut copy = self.cues[index].clone();
        reassign_ids(&mut copy);
        copy.number = self.next_free_number().to_string();
        copy.status = CueStatus::Standby;
        copy.parent_group = None;
        copy.group_iterations_done = 0;
        let new_id = copy.id;
        let at = (index + 1).min(self.cues.len());
        self.insert(at, copy);
        self.select_id(Some(new_id));
        Some(at)
    }

    /// Dupliziert mehrere Cues per ID (Kontextmenü „Duplicate" bei
    /// Mehrfachauswahl). Rückgabe: IDs der Kopien (in List-Reihenfolge).
    pub fn duplicate_ids(&mut self, ids: &[Uuid]) -> Vec<Uuid> {
        // Indizes aufsteigend sammeln, dann ABSTEIGEND duplizieren – so
        // bleiben die früheren Indizes bis zur jeweiligen Operation gültig.
        let mut indices: Vec<usize> = ids.iter().filter_map(|id| self.index_of_id(*id)).collect();
        indices.sort_unstable();
        indices.dedup();
        let mut copies = Vec::new();
        for index in indices.into_iter().rev() {
            if let Some(new_index) = self.duplicate(index) {
                copies.push(self.cues[new_index].id);
            }
        }
        copies.reverse(); // wieder List-Reihenfolge
        self.selection = copies.clone();
        self.selection_anchor = copies.last().copied();
        copies
    }

    /// Gruppiert Top-Level-Cues per ID zu einem neuen Group-Cue
    /// („Group Cues"; Kontextmenü). Die Gruppe landet an der Position des
    /// ersten gruppierten Cues und wird selektiert. Kind-Nummern bleiben
    /// erhalten. Rückgabe: ID der neuen Gruppe.
    pub fn group_ids(&mut self, ids: &[Uuid]) -> Option<Uuid> {
        let mut indices: Vec<usize> = ids.iter().filter_map(|id| self.index_of_id(*id)).collect();
        indices.sort_unstable();
        indices.dedup();
        if indices.is_empty() {
            return None;
        }
        // Cues in umgekehrter Reihenfolge entnehmen (Indizes bleiben gültig).
        let mut children = Vec::new();
        for index in indices.iter().rev() {
            children.push(self.cues.remove(*index));
        }
        children.reverse(); // wieder List-Reihenfolge
        let at = indices[0];
        let number = self.next_free_number().to_string();
        let group = Cue::new_group(number, "New Group", GroupMode::Timeline, children);
        let group_id = group.id;
        self.insert(at, group);
        self.select_id(Some(group_id));
        Some(group_id)
    }

    /// Group-Cue ein-/ausklappen (Aufklapp-Dreieck, docs/TODO-offen.md Phase 3).
    pub fn set_collapsed(&mut self, index: usize, collapsed: bool) {
        if let Some(cue) = self.cues.get_mut(index) {
            if cue.cue_type == CueType::Group {
                cue.collapsed = collapsed;
            }
        }
    }

    /// Group-Cue eingeklappt?
    pub fn is_collapsed(&self, index: usize) -> bool {
        self.cues
            .get(index)
            .is_some_and(|c| c.cue_type == CueType::Group && c.collapsed)
    }

    // ------------------------------------------------------------------
    // GO / Trigger (Command-Pattern)
    // ------------------------------------------------------------------
}
