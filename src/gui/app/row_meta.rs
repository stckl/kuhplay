//! Anzeige-Metadaten für die Cue-Tabelle (Pre-Wait-Rest, Phasen-Zeiten).

use super::*;

impl ShowApp {
    /// Vergangene Zeit seit Phasenbeginn (Playing/Paused/Post-Wait) – für
    /// die Fortschrittsbalken in der Cue-Liste (Phase 2). Während Post-Wait
    /// läuft `started_at` bis `Completed` weiter → Gesamtzeit seit Start.
    pub fn phase_elapsed_of(&self, cue: &Cue) -> Option<Duration> {
        match cue.status {
            CueStatus::Playing | CueStatus::PostWait => {
                let banked = self.banked.get(&cue.id).copied().unwrap_or_default();
                self.started_at
                    .get(&cue.id)
                    .map(|start| banked + start.elapsed())
            }
            CueStatus::Paused => self.banked.get(&cue.id).copied(),
            _ => None,
        }
    }

    /// Verbleibende Pre-Wait-Zeit (Countdown in der Pre-Wait-Spalte,
    /// docs/TODO-offen.md Phase 2). `None`, wenn der Cue nicht in Pre-Wait ist.
    pub fn pre_wait_remaining(&self, cue: &Cue) -> Option<Duration> {
        if cue.status != CueStatus::PreWait {
            return None;
        }
        let start = self.prewait_started.get(&cue.id)?;
        Some(cue.pre_wait.saturating_sub(start.elapsed()))
    }

    /// Pflegt die Pre-Wait-Startzeitpunkte: Cues, die neu in Pre-Wait sind,
    /// bekommen `Instant::now()`, Einträge nicht mehr laufender Cues
    /// werden entfernt.
    pub(super) fn reconcile_prewait_timings(&mut self) {
        let now = Instant::now();
        let mut seen = HashSet::new();
        for cue in self.carts.active().cues() {
            if cue.status == CueStatus::PreWait {
                seen.insert(cue.id);
                self.prewait_started.entry(cue.id).or_insert(now);
            }
            for child in &cue.children {
                if child.status == CueStatus::PreWait {
                    seen.insert(child.id);
                    self.prewait_started.entry(child.id).or_insert(now);
                }
            }
        }
        self.prewait_started.retain(|id, _| seen.contains(id));
    }

    /// Baut die Anzeige-Metadaten für die Cue-Tabelle (Broken-Cache,
    /// Phasen-Zeiten, Pre-Wait-Countdown; docs/TODO-offen.md Phase 2). Einmalig pro
    /// Frame aufrufen (verwaltet dabei auch die Pre-Wait-Zeitpunkte).
    pub fn cue_row_meta(&mut self) -> HashMap<Uuid, cue_table::CueRowMeta> {
        self.reconcile_prewait_timings();
        // Cues klonen: problems_of braucht &mut self (Cache), die Liste wird
        // danach für die Tabelle mutable geborgt.
        let snapshot: Vec<Cue> = self.carts.active().cues().to_vec();
        let mut map = HashMap::new();
        for cue in &snapshot {
            map.insert(
                cue.id,
                cue_table::CueRowMeta {
                    problems: self.problems_of(cue),
                    warnings: crate::gui::problems::cue_warnings(cue, self),
                    loaded: self.loaded_cues.contains(&cue.id),
                    preloading: self.is_preloading(cue.id),
                    elapsed: self
                        .group_elapsed(cue)
                        .or_else(|| self.phase_elapsed_of(cue)),
                    pre_wait_remaining: self.pre_wait_remaining(cue),
                    media_duration: self.listed_duration_of(cue),
                },
            );
            // Alle Nachfahren (auch verschachtelte Gruppen).
            let mut stack: Vec<&Cue> = cue.children.iter().collect();
            while let Some(child) = stack.pop() {
                stack.extend(child.children.iter());
                map.insert(
                    child.id,
                    cue_table::CueRowMeta {
                        problems: self.problems_of(child),
                        warnings: crate::gui::problems::cue_warnings(child, self),
                        loaded: self.loaded_cues.contains(&child.id),
                        preloading: self.is_preloading(child.id),
                        elapsed: self
                            .group_elapsed(child)
                            .or_else(|| self.phase_elapsed_of(child)),
                        pre_wait_remaining: self.pre_wait_remaining(child),
                        media_duration: self.listed_duration_of(child),
                    },
                );
            }
        }
        map
    }
}
