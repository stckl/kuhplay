//! Engine-Kommunikation: Commands senden, Audition, HTML-Ziele.

use super::*;

impl ShowApp {
    /// Sendet Commands an die Engine (non-blocking; Fehler werden geloggt,
    /// nie gepanict – Live-Betrieb). Im Audition-Mode werden Stage-Ziele
    /// aus Video-Commands entfernt (siehe [`Self::apply_audition`]).
    pub fn dispatch(&mut self, commands: Vec<EngineCommand>) {
        for command in commands {
            // Timecode-Generator gehört der App, nicht der Engine.
            if let EngineCommand::TimecodeGenerator { action } = command {
                self.timecode_action(action);
                continue;
            }
            // Load/Unload: die App führt die Vorlade-Menge (Load-Cues halten
            // ihre Ziele samt Gruppen-Kindern mit Startposition und Routing
            // fest, siehe `update_preloads`).
            match &command {
                EngineCommand::Load { cue_id, .. } => {
                    let targets: Vec<Uuid> = self
                        .carts
                        .find_cue_any(*cue_id)
                        .map(|c| {
                            media_items_of(c, false)
                                .into_iter()
                                .map(|(i, _)| i.cue_id)
                                .collect()
                        })
                        .unwrap_or_default();
                    if !targets.is_empty() {
                        self.pinned_loads.extend(targets);
                        continue;
                    }
                }
                EngineCommand::Unload { cue_id } => {
                    match cue_id {
                        Some(id) => {
                            let ids: Vec<Uuid> = self
                                .carts
                                .find_cue_any(*id)
                                .map(|c| {
                                    media_items_of(c, false)
                                        .into_iter()
                                        .map(|(i, _)| i.cue_id)
                                        .collect()
                                })
                                .unwrap_or_else(|| vec![*id]);
                            for id in ids {
                                self.pinned_loads.remove(&id);
                            }
                        }
                        None => self.pinned_loads.clear(),
                    }
                    // Danach neu abgleichen (der Playhead-Bereich lädt wieder).
                    self.preload_sent.clear();
                }
                _ => {}
            }
            let command = self.apply_audition(command);
            // Fades melden kein `Started` (keine Pre-Wait-Phase in der
            // Engine) – Startzeit hier setzen, sonst fehlt die Restzeit.
            if let EngineCommand::Fade { cue_id, .. } = &command {
                self.note_started(*cue_id);
            }
            // Das Standbild am Ende ist eine Eigenschaft des Cues, nicht des Starts.
            let hold = match &command {
                EngineCommand::Play { cue_id, .. }
                | EngineCommand::PlaySlideShow { cue_id, .. } => self
                    .carts
                    .find_cue_any(*cue_id)
                    .is_some_and(|c| c.hold_last_frame)
                    .then_some(*cue_id),
                _ => None,
            };
            // Load to Time (⌘T): Start an der geladenen Stelle.
            let load_to = match &command {
                EngineCommand::Play { cue_id, .. } => {
                    self.load_to
                        .remove(cue_id)
                        .map(|position| EngineCommand::Seek {
                            cue_id: *cue_id,
                            position,
                        })
                }
                _ => None,
            };
            let mut outgoing = vec![command];
            outgoing.extend(load_to);
            outgoing.extend(hold.map(|cue_id| EngineCommand::HoldLastFrame { cue_id }));
            for command in outgoing {
                if let Err(err) = self.engine.send(command) {
                    self.last_error = Some(err.to_string());
                    tracing::error!("failed to dispatch engine command: {err}");
                }
            }
        }
    }

    /// Steht noch das letzte Bild dieses Cues?
    pub fn is_holding(&self, id: Uuid) -> bool {
        self.holding.contains(&id)
    }

    /// Audition-Mode („Workspace → Audition Mode"): Video-Cues spielen
    /// ohne Stage-Ziel – das Bild landet nicht auf einer Stage, Audio bleibt
    /// unverändert (Audio-Play ignoriert `stage` in der Engine ohnehin).
    pub fn set_audition_mode(&mut self, enabled: bool) {
        self.audition_mode = enabled;
        self.remote_dirty = true;
    }

    /// Entfernt im Audition-Mode das Stage-Ziel aus Video-Commands
    /// (`Play`, `PlayHtml`, `PlaySlideShow`); alle anderen Commands bleiben.
    pub fn apply_audition(&self, command: EngineCommand) -> EngineCommand {
        if !self.audition_mode {
            return command;
        }
        match command {
            EngineCommand::Play {
                cue_id,
                path,
                duration,
                pre_wait,
                post_wait,
                loop_mode,
                slices,
                route,
                timecode_in,
                stage: _,
                layer,
                surface,
                in_point,
                out_point,
            } => EngineCommand::Play {
                cue_id,
                path,
                duration,
                pre_wait,
                post_wait,
                loop_mode,
                slices,
                route,
                timecode_in,
                stage: None,
                layer,
                surface,
                in_point,
                out_point,
            },
            EngineCommand::PlayHtml {
                cue_id,
                source,
                stage: _,
                layer,
                duration,
                pre_wait,
                post_wait,
            } => EngineCommand::PlayHtml {
                cue_id,
                source,
                stage: None,
                layer,
                duration,
                pre_wait,
                post_wait,
            },
            EngineCommand::PlaySlideShow {
                cue_id,
                show,
                stage: _,
                layer,
                duration,
                pre_wait,
                post_wait,
                surface,
            } => EngineCommand::PlaySlideShow {
                cue_id,
                show,
                stage: None,
                layer,
                duration,
                pre_wait,
                post_wait,
                surface,
            },
            other => other,
        }
    }

    /// HTML5-Cue-Ziele des aktiven Carts (für HTML-Data-Cues im Inspector).
    /// Felddefinition des Templates eines HTML-Cues (`None` = Template
    /// beschreibt keine Daten; `Some(Err)` = Definition kaputt).
    pub fn template_schema_of(
        &self,
        html_cue: Uuid,
    ) -> Option<Result<crate::core::html_template::TemplateSchema, String>> {
        use crate::core::html_template::TemplateSchema;
        use crate::core::HtmlSource;
        let cue = self.carts.find_cue_any(html_cue)?;
        match cue.html_source.as_ref()? {
            HtmlSource::File(path) => self.template_schemas.for_file(path),
            HtmlSource::Url(url) => {
                // file://…/seite.html?view=x → Datei ohne Query/Fragment.
                let path = url.strip_prefix("file://")?;
                let path = path.split(['?', '#']).next().unwrap_or(path);
                self.template_schemas
                    .for_file(Path::new(&path.replace("%20", " ")))
            }
            HtmlSource::Inline(html) => TemplateSchema::from_html(html),
        }
    }

    pub fn html_targets(&self) -> Vec<(Uuid, String)> {
        self.carts
            .active()
            .cues()
            .iter()
            .filter(|c| c.cue_type == CueType::Html)
            .map(|c| (c.id, format!("{}  {}", c.number, c.name)))
            .collect()
    }
}
