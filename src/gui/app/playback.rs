//! GO, Panic, Reset, Pause/Resume – global und pro Cue.

use super::*;

impl ShowApp {
    /// GO: nächsten armed Cue des aktiven Carts triggern, inkl.
    /// Auto-Continue-Ketten („Cue Sequences").
    pub fn go_now(&mut self) {
        // Während Panic ausblendet, startet nichts Neues – sichtbar melden,
        // sonst wirkt das GO einfach kaputt.
        if self.panic_deadline.is_some() {
            self.last_error = Some("GO ignored: Panic is still fading out".to_string());
            return;
        }
        match self.carts.go_chained() {
            Some(outcome) => {
                let mut commands = outcome.commands;
                let cues = self.carts.active().cues();
                let Some(new_cue) = cues.get(outcome.index) else {
                    return;
                };
                let is_running = |c: &Cue| c.status.is_active() || self.holding.contains(&c.id);
                let is_picture = |c: &Cue| {
                    matches!(
                        c.cue_type,
                        CueType::Video
                            | CueType::SlideShow
                            | CueType::Image
                            | CueType::Html
                            | CueType::Text
                    )
                };
                let mut stops: Vec<Uuid> = Vec::new();
                // Kill-Switch: die anderen laufenden Cues derselben Ausgabe –
                // Bild-Cues auf derselben Stage bzw. die anderen Audio-Cues.
                let same_output = |c: &Cue| {
                    if is_picture(new_cue) {
                        is_picture(c) && c.stage == new_cue.stage
                    } else {
                        new_cue.cue_type == CueType::Audio && c.cue_type == CueType::Audio
                    }
                };
                if new_cue.kill_others {
                    stops.extend(
                        cues.iter()
                            .filter(|c| c.id != new_cue.id && is_running(c) && same_output(c))
                            .map(|c| c.id),
                    );
                }
                // „Vorherige Cues beenden": alle laufenden Cues vor dem neuen.
                if new_cue.stop_previous {
                    for cue in &cues[..outcome.index] {
                        if is_running(cue) && !stops.contains(&cue.id) {
                            stops.push(cue.id);
                        }
                    }
                }
                // Die alten gehen erst, wenn das neue Bild steht, sonst wird es schwarz.
                if !stops.is_empty() {
                    commands.push(EngineCommand::StopWhenVisible {
                        cue_id: new_cue.id,
                        wait_for_picture: matches!(
                            new_cue.cue_type,
                            CueType::Video | CueType::SlideShow | CueType::Image | CueType::Html
                        ) && new_cue.stage.is_some(),
                        stops,
                        fade: if new_cue.kill_others {
                            new_cue.kill_others_fade
                        } else {
                            Duration::ZERO
                        },
                    });
                }
                self.dispatch(commands);
            }
            None => {
                let list = self.carts.active();
                if !list.is_empty() {
                    // Ab dem Playhead ist nichts mehr startbar (Ende der Liste
                    // oder nur noch laufende Cues wie ein stehender Text-Cue):
                    // zurück an den Anfang, das nächste GO spielt den ersten Cue.
                    self.carts.set_cursor(0);
                } else {
                    tracing::warn!("GO: no armed cue in standby");
                    self.last_error =
                        Some("GO: no armed cue in Standby after the playhead".to_string());
                }
            }
        }
        self.remote_dirty = true;
    }

    /// Panic: blendet alles über [`Self::panic_duration`] aus und stoppt dann.
    /// Ein weiteres Panic während des Ausblendens stoppt sofort hart.
    pub fn panic(&mut self) {
        if self.panic_deadline.is_some() || self.panic_duration.is_zero() {
            self.panic_now();
            return;
        }
        let commands = self.panic_fade_commands();
        if commands.is_empty() {
            self.panic_now();
            return;
        }
        self.dispatch(commands);
        self.panic_deadline = Some(std::time::Instant::now() + self.panic_duration);
        self.remote_dirty = true;
    }

    /// Fade-Befehle für alle aktiven Cues aller Carts. Die Fades laufen unter
    /// eigenen IDs, damit ihr Ende keinen Cue-Status ändert.
    pub(super) fn panic_fade_commands(&mut self) -> Vec<EngineCommand> {
        fn collect(cues: &[Cue], out: &mut Vec<(Uuid, CueType, f32)>) {
            for cue in cues {
                if cue.status.is_active() {
                    out.push((cue.id, cue.cue_type, cue.volume));
                }
                collect(&cue.children, out);
            }
        }
        let mut active = Vec::new();
        for index in 0..self.carts.cart_count() {
            collect(self.carts.cart(index).cues(), &mut active);
        }
        let active: Vec<(Uuid, CueType)> = active.into_iter().map(|(id, t, _)| (id, t)).collect();
        self.fade_out_commands(&active, true)
    }

    /// Fade-auf-0-Befehle (Lautstärke/Deckkraft je Typ) über die Panic-Zeit
    /// für `active`. Die Fades laufen unter eigenen IDs (`panic_fade_ids`;
    /// `clear` = vorherige vergessen), damit ihr Ende keinen Status ändert.
    pub(super) fn fade_out_commands(
        &mut self,
        active: &[(Uuid, CueType)],
        clear: bool,
    ) -> Vec<EngineCommand> {
        use crate::core::{FadeCurve, FadeParam};
        if clear {
            self.panic_fade_ids.clear();
        }
        let mut commands = Vec::new();
        for &(id, cue_type) in active {
            let params: &[FadeParam] = match cue_type {
                CueType::Audio => &[FadeParam::Volume],
                CueType::Video => &[FadeParam::Volume, FadeParam::Opacity],
                CueType::SlideShow | CueType::Image | CueType::Html | CueType::Text => {
                    &[FadeParam::Opacity]
                }
                _ => &[],
            };
            // Panic: Fade auf 0 mit from=None (aktueller Wert, kein Sprung) –
            // Volume und Opacity in einem Kommando (AUFTRAG-fade §2.10).
            let fade_id = Uuid::new_v4();
            self.panic_fade_ids.insert(fade_id);
            let mut cmd = EngineCommand::Fade {
                cue_id: fade_id,
                target_cue: Some(id),
                from: None,
                volume: None,
                opacity: None,
                duration: self.panic_duration,
                curve: FadeCurve::Decibel,
                stop_when_done: false,
            };
            for param in params {
                match param {
                    FadeParam::Volume => {
                        if let EngineCommand::Fade {
                            volume: v, curve, ..
                        } = &mut cmd
                        {
                            *v = Some(0.0);
                            *curve = FadeCurve::Decibel;
                        }
                    }
                    FadeParam::Opacity => {
                        if let EngineCommand::Fade { opacity: o, .. } = &mut cmd {
                            *o = Some(0.0);
                        }
                    }
                    FadeParam::Rate => {}
                }
            }
            commands.push(cmd);
        }
        commands
    }

    /// Stoppt sofort hart alle Cues (zweites Panic, Ende des Ausblendens).
    pub fn panic_now(&mut self) {
        self.panic_deadline = None;
        self.dispatch(vec![EngineCommand::StopAll]);
        self.carts.stop_all_running_all();
        self.clear_timing();
        self.remote_dirty = true;
    }

    /// Reset: alle Cues stoppen + Playhead aller Carts an den Anfang
    /// (Sidebar: Reset wirkt workspace-weit).
    pub fn reset_all(&mut self) {
        self.panic_deadline = None;
        self.dispatch(vec![EngineCommand::StopAll]);
        self.carts.reset_all();
        self.clear_timing();
        self.remote_dirty = true;
    }

    /// Pause All: alle laufenden Cues pausieren (Sidebar).
    pub fn pause_all(&mut self) {
        let commands = self.carts.pause_all_running();
        self.dispatch(commands);
        self.remote_dirty = true;
    }

    /// Resume All: alle pausierten Cues fortsetzen (Sidebar).
    pub fn resume_all(&mut self) {
        let commands = self.carts.resume_all_running();
        self.dispatch(commands);
        self.remote_dirty = true;
    }

    // ------------------------------------------------------------------
    // Einzel-Cue-Steuerung (Sidebar „Active Cues")
    // ------------------------------------------------------------------

    /// Stoppt einen einzelnen laufenden Cue → Commands zurückgeben.
    pub fn stop_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        self.carts.stop_running(id)
    }

    /// „Eins weiter" in einer laufenden Gruppe → Commands zurückgeben.
    pub fn skip_in_group(&mut self, group_id: Uuid) -> Vec<EngineCommand> {
        self.carts.skip_in_group(group_id)
    }

    /// Pausiert einen einzelnen laufenden Cue → Commands zurückgeben.
    pub fn pause_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        self.carts.pause_running(id)
    }

    /// Setzt einen einzelnen pausierten Cue fort → Commands zurückgeben.
    pub fn resume_running(&mut self, id: Uuid) -> Vec<EngineCommand> {
        self.carts.resume_running(id)
    }
}
