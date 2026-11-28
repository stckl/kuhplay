//! Typ-spezifische Tabs für Medien-/Daten-Cues (docs/TODO-offen.md Phase 4):
//! „Source" (HTML5), „Slides" (Diashow), „Data" (HTML-Data).

use std::path::PathBuf;

use egui::RichText;

use crate::core::{CueType, HtmlSource, HtmlSourceKind, Slide, SlideShow};
use crate::engine::EngineCommand;

use super::{pick_html_file, pick_image_files, theme};
use crate::gui::app::ShowApp;

/// Tab „Source" (HTML5-Cue): Quellen-Editor (Datei/URL/Inline) mit
/// Live-Validierung und Test-Button für die JS-Bridge (`EvalJs` an die
/// laufende WebView).
pub fn draw_source(ui: &mut egui::Ui, app: &mut ShowApp) {
    let schema = app
        .carts
        .selected()
        .filter(|c| c.cue_type == CueType::Html)
        .and_then(|c| app.template_schema_of(c.id));
    let engine = &app.engine;
    let Some(cue) = app.carts.selected_mut() else {
        ui.label(RichText::new("No cue selected").weak());
        return;
    };
    if cue.cue_type != CueType::Html {
        ui.label(RichText::new("Source only for HTML5 cues").weak());
        return;
    }
    theme::form_grid("inspector_source_grid").show(ui, |ui| {
        theme::field_label(ui, "HTML Source");
        let mut kind = cue
            .html_source
            .as_ref()
            .map(|s| s.kind())
            .unwrap_or(HtmlSourceKind::Url);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("html_source_kind_combo")
                .selected_text(kind.label())
                .show_ui(ui, |ui| {
                    for k in HtmlSource::ALL_KINDS {
                        ui.selectable_value(&mut kind, k, k.label());
                    }
                });
            // Quellen-Art wechseln (Inhalt bleibt erhalten).
            match &mut cue.html_source {
                Some(source) if source.kind() == kind => {}
                Some(source) => {
                    let text = source.edit_text();
                    *source = match kind {
                        HtmlSourceKind::File => HtmlSource::file(text),
                        HtmlSourceKind::Url => HtmlSource::url(text),
                        HtmlSourceKind::Inline => HtmlSource::inline(text),
                    };
                }
                None => {
                    cue.html_source = Some(match kind {
                        HtmlSourceKind::File => HtmlSource::file(""),
                        HtmlSourceKind::Url => HtmlSource::url("https://"),
                        HtmlSourceKind::Inline => HtmlSource::inline("<html><body></body></html>"),
                    });
                }
            }
            if let Some(source) = &mut cue.html_source {
                ui.horizontal(|ui| {
                    let mut text = source.edit_text();
                    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(360.0));
                    app.text_field_ids.insert(r.id);
                    if r.changed() {
                        source.set_edit_text(text);
                    }
                    if matches!(kind, HtmlSourceKind::File)
                        && ui
                            .small_button("…")
                            .on_hover_text("Choose HTML file (native dialog)")
                            .clicked()
                    {
                        if let Some(path) = pick_html_file() {
                            *source = HtmlSource::file(path);
                        }
                    }
                });
            }
        });
        ui.end_row();

        theme::field_label(ui, "Source valid");
        match &cue.html_source {
            Some(source) => match source.validate() {
                Ok(()) => {
                    ui.colored_label(theme::palette::PLAYING, "ok");
                }
                Err(err) => {
                    ui.colored_label(theme::palette::ERROR, err.to_string());
                }
            },
            None => {
                ui.colored_label(theme::palette::ERROR, "no source");
            }
        }
        ui.end_row();

        theme::field_label(ui, "JS Test");
        ui.horizontal(|ui| {
            let r = ui.text_edit_singleline(&mut cue.js_test_script);
            app.text_field_ids.insert(r.id);
            if ui
                .button("Send JS")
                .on_hover_text("Send JS to the running WebView (EvalJs)")
                .clicked()
            {
                let script = cue.js_test_script.clone();
                if let Err(err) = engine.send(EngineCommand::EvalJs {
                    cue_id: cue.id,
                    script,
                }) {
                    tracing::warn!(%err, "inspector: eval_js send failed");
                }
            }
        });
        ui.end_row();

        // Startdaten: gehen beim GO direkt mit (vor „in"), ohne Data-Cue.
        // Geändert, während der Cue läuft → nach kurzer Pause live senden.
        if template_data_rows(
            ui,
            &schema,
            &mut cue.data_json_text,
            &mut app.text_field_ids,
            "Initial data",
        ) {
            app.data_edits.insert(cue.id, std::time::Instant::now());
        }
        theme::field_label(ui, "Live");
        ui.label(
            RichText::new(
                "Änderungen gehen ~1 s nach dem Tippen an den laufenden Cue \
                 (ergänzt die Daten seiner Gruppe).",
            )
            .small()
            .color(theme::palette::TEXT_DIM),
        );
        ui.end_row();
    });
}

/// Tab „Slides" (Diashow-Cue): Slide-Liste (Pfad + Hold-Zeit) mit
/// Add/Remove, Crossfade, Auto-Advance/Loop und Live-Validierung.
pub fn draw_slides(ui: &mut egui::Ui, app: &mut ShowApp) {
    let Some(cue) = app.carts.selected_mut() else {
        ui.label(RichText::new("No cue selected").weak());
        return;
    };
    if cue.cue_type != CueType::SlideShow {
        ui.label(RichText::new("Slides only for slideshow cues").weak());
        return;
    }
    if cue.slideshow.is_none() {
        cue.slideshow = Some(SlideShow::default());
    }
    let Some(show) = &mut cue.slideshow else {
        return;
    };
    ui.columns(2, |uis| {
        let [left, right] = uis else {
            return;
        };
        left.vertical(|ui| {
            let mut remove: Option<usize> = None;
            for (i, slide) in show.slides.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("#{}", i + 1));
                    let mut path = slide.path.display().to_string();
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut path)
                            .desired_width(ui.available_width() - 150.0),
                    );
                    app.text_field_ids.insert(r.id);
                    if r.changed() {
                        slide.path = PathBuf::from(path);
                    }
                    let mut secs = slide.hold.as_secs_f64();
                    if ui
                        .add(
                            egui::DragValue::new(&mut secs)
                                .speed(0.1)
                                .range(0.1..=3600.0),
                        )
                        .changed()
                    {
                        slide.hold = std::time::Duration::from_secs_f64(secs.max(0.1));
                    }
                    ui.label("s");
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                show.slides.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("+ Add Slide").clicked() {
                    show.slides.push(Slide {
                        path: PathBuf::new(),
                        hold: show.default_hold,
                    });
                }
                if ui
                    .button("+ Add Images…")
                    .on_hover_text("Choose image files (native dialog)")
                    .clicked()
                {
                    for path in pick_image_files() {
                        show.slides.push(Slide {
                            path,
                            hold: show.default_hold,
                        });
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui
                    .button("Shuffle")
                    .on_hover_text("Zufällige Reihenfolge der Dias")
                    .clicked()
                {
                    shuffle(&mut show.slides);
                }
                if ui
                    .button("Sort A–Z")
                    .on_hover_text("Dias nach Dateiname sortieren")
                    .clicked()
                {
                    show.slides.sort_by_key(|s| s.path.display().to_string());
                }
            });
        });

        theme::form_grid("inspector_slides_grid").show(right, |ui| {
            theme::field_label(ui, "Transition");
            egui::ComboBox::from_id_salt("slideshow_transition")
                .selected_text(show.transition.label())
                .show_ui(ui, |ui| {
                    for t in crate::core::SlideTransition::ALL {
                        ui.selectable_value(&mut show.transition, t, t.label());
                    }
                });
            ui.end_row();

            theme::field_label(ui, "Hold default (s)");
            let mut secs = show.default_hold.as_secs_f64();
            if ui
                .add(
                    egui::DragValue::new(&mut secs)
                        .speed(0.1)
                        .range(0.1..=3600.0),
                )
                .changed()
            {
                show.default_hold = std::time::Duration::from_secs_f64(secs.max(0.1));
            }
            if ui
                .small_button("Apply to all")
                .on_hover_text("Diese Hold-Zeit auf alle Dias übernehmen")
                .clicked()
            {
                for slide in &mut show.slides {
                    slide.hold = show.default_hold;
                }
            }
            ui.end_row();

            theme::field_label(ui, "Crossfade (s)");
            let mut secs = show.crossfade.as_secs_f64();
            if ui
                .add(egui::DragValue::new(&mut secs).speed(0.1).range(0.0..=60.0))
                .changed()
            {
                show.crossfade = std::time::Duration::from_secs_f64(secs.max(0.0));
            }
            ui.end_row();

            theme::field_label(ui, "Ken Burns");
            ui.checkbox(&mut show.ken_burns, "slow zoom & pan on every slide")
                .on_hover_text("Langsamer Zoom/Schwenk, die Richtung wechselt von Dia zu Dia");
            ui.end_row();

            theme::field_label(ui, "Auto-Advance");
            ui.checkbox(&mut show.auto_advance, "advance automatically");
            ui.end_row();

            theme::field_label(ui, "Loop Slides");
            ui.checkbox(&mut show.loop_slides, "restart after the last slide");
            ui.end_row();

            theme::field_label(ui, "Slides valid");
            match show.validate() {
                Ok(()) => {
                    ui.colored_label(theme::palette::PLAYING, "ok");
                }
                Err(err) => {
                    ui.colored_label(theme::palette::ERROR, err.to_string());
                }
            }
            ui.end_row();
        });
    });
}

/// Grid-Zeilen für Template-Daten (Data-Cue und Startdaten des HTML-Cues):
/// JSON-Editor mit Highlighting, Prüfung gegen die Felder, darunter die
/// Felder des Templates mit „Insert example JSON".
fn template_data_rows(
    ui: &mut egui::Ui,
    schema: &Option<Result<crate::core::html_template::TemplateSchema, String>>,
    text: &mut String,
    text_field_ids: &mut std::collections::HashSet<egui::Id>,
    editor_label: &str,
) -> bool {
    theme::field_label(ui, editor_label);
    let changed = super::json_editor(ui, text, text_field_ids).changed();
    ui.end_row();

    theme::field_label(ui, "JSON valid");
    if text.trim().is_empty() {
        ui.label(RichText::new("empty").color(theme::palette::TEXT_DIM));
    } else {
        match serde_json::from_str::<serde_json::Value>(text) {
            Ok(payload) => {
                let problems = match schema {
                    Some(Ok(schema)) => schema.validate(&payload),
                    _ => Vec::new(),
                };
                if problems.is_empty() {
                    ui.colored_label(theme::palette::PLAYING, "ok");
                } else {
                    ui.vertical(|ui| {
                        for problem in problems {
                            ui.colored_label(theme::palette::ERROR, problem);
                        }
                    });
                }
            }
            Err(err) => {
                ui.colored_label(theme::palette::ERROR, err.to_string());
            }
        }
    }
    ui.end_row();

    // Felder des Templates unter dem Editor: Übersicht + Beispiel.
    match schema {
        Some(Ok(schema)) => {
            theme::field_label(ui, "Template fields");
            ui.vertical(|ui| {
                if let Some(name) = &schema.name {
                    ui.label(RichText::new(name).strong());
                }
                for field in schema.describe() {
                    let depth = field.path.matches('.').count();
                    let mut line = format!(
                        "{}{}{}  ({}{})",
                        "   ".repeat(depth),
                        field.path.rsplit('.').next().unwrap_or(&field.path),
                        if field.required { " *" } else { "" },
                        field.kind,
                        if field.localized {
                            format!(", {}", schema.languages.join("/"))
                        } else {
                            String::new()
                        },
                    );
                    if let Some(label) = &field.label {
                        line.push_str(&format!(" – {label}"));
                    }
                    let response = ui.label(RichText::new(line).monospace().size(11.0));
                    if let Some(description) = &field.description {
                        response.on_hover_text(description);
                    }
                }
                ui.label(
                    RichText::new("* Pflichtfeld")
                        .small()
                        .color(theme::palette::TEXT_DIM),
                );
                let label = if text.trim().is_empty() {
                    "Insert example JSON"
                } else {
                    "Replace with example JSON"
                };
                let button = ui.button(label).on_hover_text(
                    "JSON mit allen Feldern des Templates zum Ausfüllen \
                     (überschreibt den aktuellen Inhalt)",
                );
                if button.clicked() {
                    if let Ok(example) = serde_json::to_string_pretty(&schema.example()) {
                        *text = example;
                    }
                }
            });
            ui.end_row();
        }
        Some(Err(err)) => {
            theme::field_label(ui, "Template fields");
            ui.colored_label(theme::palette::ERROR, err);
            ui.end_row();
        }
        None => {}
    }
    changed
}

/// Tab „Data" (HTML-Data-Cue): Ziel-HTML (HTML5-Cues des Carts), JSON-Editor
/// mit Live-Validierung und Test-Push (`PushJson`).
pub fn draw_data(ui: &mut egui::Ui, app: &mut ShowApp) {
    if app
        .carts
        .selected()
        .is_some_and(|c| c.cue_type == CueType::Group)
    {
        draw_group_data(ui, app);
        return;
    }
    let targets = app.html_targets();
    // Felddefinition des Ziel-Templates (welche Daten es erwartet).
    let schema = app
        .carts
        .selected()
        .and_then(|c| c.data_target)
        .and_then(|id| app.template_schema_of(id));
    let engine = &app.engine;
    let text_field_ids = &mut app.text_field_ids;
    let Some(cue) = app.carts.selected_mut() else {
        ui.label(RichText::new("No cue selected").weak());
        return;
    };
    if cue.cue_type != CueType::HtmlData {
        ui.label(RichText::new("Data only for HTML data cues").weak());
        return;
    }
    theme::form_grid("inspector_data_grid").show(ui, |ui| {
        theme::field_label(ui, "Target HTML");
        let mut target = cue.data_target;
        let selected_label = target
            .and_then(|id| {
                targets
                    .iter()
                    .find(|(tid, _)| *tid == id)
                    .map(|(_, label)| label.clone())
            })
            .unwrap_or_else(|| "select target…".to_string());
        let response = egui::ComboBox::from_id_salt("html_data_target_combo")
            .selected_text(selected_label)
            .show_ui(ui, |ui| {
                for (id, label) in &targets {
                    ui.selectable_value(&mut target, Some(*id), label.as_str());
                }
            })
            .response
            .on_hover_text("Pick an HTML cue or drag one here from the cue list");
        if let Some(id) = super::dropped_cue(ui, &response) {
            if targets.iter().any(|(tid, _)| *tid == id) {
                target = Some(id);
            }
        }
        if target != cue.data_target {
            cue.data_target = target;
        }
        ui.end_row();

        let _ = template_data_rows(
            ui,
            &schema,
            &mut cue.data_json_text,
            text_field_ids,
            "JSON Payload",
        );

        theme::field_label(ui, "Send Test");
        let command = cue.data_target.and_then(|target| {
            let payload = cue.data_payload().ok()?;
            Some(EngineCommand::PushJson { target, payload })
        });
        let button = ui
            .add_enabled(command.is_some(), egui::Button::new("Push JSON to Target"))
            .on_hover_text("Send JSON payload to the target WebView (PushJson)")
            .on_disabled_hover_text("Needs a target and valid JSON");
        if button.clicked() {
            if let Some(command) = command {
                if let Err(err) = engine.send(command) {
                    tracing::warn!(%err, "inspector: push_json send failed");
                }
            }
        }
        ui.end_row();
    });
}

/// Fisher-Yates-Shuffle mit Time-Seed (kein externes rand nötig).
fn shuffle<T>(items: &mut [T]) {
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E3779B97F4A7C15);
    let mut rand = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for i in (1..items.len()).rev() {
        let j = (rand() % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// Tab „Data" einer Gruppe: Startdaten, die alle HTML-Cues darin erben
/// (eigene Startdaten der Cues ergänzen sie). Änderungen gehen nach kurzer
/// Tipp-Pause live an die laufenden HTML-Cues der Gruppe.
fn draw_group_data(ui: &mut egui::Ui, app: &mut ShowApp) {
    // Template-Felder des ersten HTML-Kinds (zur Prüfung des JSON).
    let schema = app
        .carts
        .selected()
        .and_then(|g| first_html(g).and_then(|id| app.template_schema_of(id)));
    let running = app
        .carts
        .selected()
        .map(|g| app.carts.active().live_data_pushes(g.id).len())
        .unwrap_or(0);
    let mut send_now = None;
    {
        let Some(cue) = app.carts.selected_mut() else {
            return;
        };
        let id = cue.id;
        theme::form_grid("inspector_group_data_grid").show(ui, |ui| {
            if template_data_rows(
                ui,
                &schema,
                &mut cue.data_json_text,
                &mut app.text_field_ids,
                "Group data",
            ) {
                app.data_edits.insert(id, std::time::Instant::now());
            }
            theme::field_label(ui, "Live");
            ui.horizontal(|ui| {
                let text = if running == 0 {
                    "kein HTML-Cue der Gruppe läuft".to_string()
                } else {
                    format!("{running} laufende(r) HTML-Cue(s) – Änderungen gehen ~1 s nach dem Tippen raus")
                };
                ui.label(RichText::new(text).small().color(theme::palette::TEXT_DIM));
                if ui
                    .add_enabled(running > 0, egui::Button::new("Jetzt live senden"))
                    .on_hover_text("Daten sofort an alle laufenden HTML-Cues der Gruppe schicken")
                    .clicked()
                {
                    send_now = Some(id);
                }
            });
            ui.end_row();
            theme::field_label(ui, "Hinweis");
            ui.label(
                RichText::new(
                    "Alle HTML-Cues dieser Gruppe (auch in verschachtelten Gruppen) bekommen \
                     diese Daten; ihre eigenen Startdaten ergänzen bzw. überschreiben einzelne Felder.",
                )
                .small()
                .color(theme::palette::TEXT_DIM),
            );
            ui.end_row();
        });
    }
    if let Some(id) = send_now {
        app.data_edits.remove(&id);
        app.send_live_data(id);
    }
}

/// Erster HTML-Cue in einer Gruppe (auch verschachtelt).
fn first_html(cue: &crate::core::Cue) -> Option<uuid::Uuid> {
    if cue.cue_type == CueType::Html {
        return Some(cue.id);
    }
    cue.children.iter().find_map(first_html)
}
