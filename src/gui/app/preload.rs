//! Vorladen: welche Medien gerade startbereit gehalten werden.

use super::*;

impl ShowApp {
    /// Hält die Medien der nächsten Cues startbereit, damit sie beim GO ohne
    /// Ladeverzögerung loslaufen (Video: ffmpeg pausiert auf dem ersten
    /// Bild; Audio/Tonspur: Datei offen, Anfang dekodiert). Vorgeladen wird:
    ///
    /// 1. Load-Cues und Cues mit „Keep Preloaded" (immer, ohne Obergrenze),
    /// 2. Cues, deren Timecode- oder Uhrzeit-Trigger in den nächsten
    ///    [`PRELOAD_TRIGGER_AHEAD`] fällig wird,
    /// 3. die nächsten [`PRELOAD_GOS`] GOs ab dem Playhead – mit allen
    ///    Medien darin (Gruppen-Kinder, Auto-Continue-/Follow-Ketten).
    ///
    /// Punkt 2 und 3 sind begrenzt ([`PRELOAD_MAX_VIDEO`] /
    /// [`PRELOAD_MAX_AUDIO`]); alles andere wird freigegeben, lange
    /// Cuelists belegen also keinen Speicher.
    pub fn update_preloads(&mut self) {
        let items = self.wanted_preloads();
        if items == self.preload_sent {
            return;
        }
        self.preload_wanted = items.iter().map(|i| i.cue_id).collect();
        self.preload_sent = items.clone();
        self.dispatch(vec![EngineCommand::Preload { items }]);
    }

    /// Die Menge der Cues, die gerade vorgeladen sein sollen (siehe
    /// [`Self::update_preloads`]).
    pub fn wanted_preloads(&self) -> Vec<crate::engine::PreloadItem> {
        use crate::core::CueTrigger;
        let mut items: Vec<crate::engine::PreloadItem> = Vec::new();
        let mut seen: HashSet<Uuid> = HashSet::new();
        let (mut videos, mut audios) = (0usize, 0usize);
        // `limited`: zählt gegen die Obergrenze; Rückgabe false = voll.
        // `limited`: zählt gegen die Obergrenze (automatisch). Automatisch
        // überspringt Cues mit Vorladen „Off"; Load-Cues laden sie trotzdem.
        let mut add = |cue: &Cue, limited: bool| -> bool {
            let found = if limited {
                preload_items_of(cue)
            } else {
                media_items_of(cue, false)
            };
            for (item, video) in found {
                if seen.contains(&item.cue_id) {
                    continue;
                }
                if limited {
                    let (count, max) = if video {
                        (&mut videos, PRELOAD_MAX_VIDEO)
                    } else {
                        (&mut audios, PRELOAD_MAX_AUDIO)
                    };
                    if *count >= max {
                        continue;
                    }
                    *count += 1;
                }
                seen.insert(item.cue_id);
                items.push(item);
            }
            videos < PRELOAD_MAX_VIDEO || audios < PRELOAD_MAX_AUDIO
        };
        let idle = |c: &Cue| c.is_armed && !c.status.is_active();

        // 1. Ausdrücklich festgehalten: Vorladen „Always" und Load-Cues.
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                let mut stack = vec![cue];
                while let Some(c) = stack.pop() {
                    stack.extend(c.children.iter());
                    if c.status.is_active() {
                        continue;
                    }
                    if self.pinned_loads.contains(&c.id) {
                        add(c, false);
                    } else if c.preload == crate::core::PreloadMode::Always {
                        for (item, _) in preload_items_of(c) {
                            if let Some(media) = self.carts.find_cue_any(item.cue_id) {
                                add(media, false);
                            }
                        }
                    }
                }
            }
        }

        // 2. Trigger, die als Nächstes fällig werden. Timecode: steht er,
        //    ist der nächste Trigger-Zeitpunkt (alle Cues darauf) bereit,
        //    sobald er losläuft; läuft er, zusätzlich alles in den nächsten
        //    PRELOAD_TRIGGER_AHEAD. Uhrzeit-Trigger: im selben Vorlauf.
        let timecode = self.timecode_reference();
        let wall_now = std::time::SystemTime::now();
        let mut tc_cues: Vec<(f64, &Cue)> = Vec::new();
        for ci in 0..self.carts.cart_count() {
            for cue in self.carts.cart(ci).cues() {
                if !idle(cue) {
                    continue;
                }
                for trigger in &cue.triggers {
                    match trigger {
                        CueTrigger::Timecode(at) => {
                            if let Some((now, _)) = timecode.filter(|(now, _)| !now.reached(*at)) {
                                tc_cues.push((at.label_seconds() - now.label_seconds(), cue));
                            }
                        }
                        CueTrigger::Clock(ct) => {
                            if ct
                                .next_after(wall_now)
                                .is_some_and(|at| at <= wall_now + PRELOAD_TRIGGER_AHEAD)
                            {
                                add(cue, true);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        tc_cues.sort_by(|a, b| a.0.total_cmp(&b.0));
        let next_at = tc_cues.first().map(|(ahead, _)| *ahead);
        let running = timecode.is_some_and(|(_, running)| running);
        let window = PRELOAD_TRIGGER_AHEAD.as_secs_f64();
        for (ahead, cue) in tc_cues {
            // Gleicher Zeitpunkt wie der nächste (auf ~1 Frame genau) oder,
            // bei laufendem Timecode, im Vorlauf.
            let is_next = next_at.is_some_and(|n| ahead - n < 0.02);
            if is_next || (running && ahead <= window) {
                add(cue, true);
            } else {
                break;
            }
        }

        // 3. Die nächsten GOs ab dem Playhead.
        let list = self.carts.active();
        let mut gos = 0;
        let mut chained = false;
        for cue in list.cues().iter().skip(list.cursor()) {
            if !idle(cue) {
                chained = false;
                continue;
            }
            if !chained {
                if gos == PRELOAD_GOS {
                    break;
                }
                gos += 1;
            }
            if !add(cue, true) {
                break;
            }
            // Auto-Continue/-Follow: der nächste Cue gehört zum selben GO.
            chained = cue.continue_mode != crate::core::ContinueMode::Off;
        }
        // Load to Time: ab der geladenen Stelle vorladen (wie der Start).
        for item in &mut items {
            if let Some(at) = self.load_to.get(&item.cue_id) {
                item.seek += *at;
            }
        }
        items
    }

    /// Wo der Timecode für die Trigger gerade steht und ob er läuft:
    /// eingehender Timecode (läuft, wenn in der letzten Sekunde empfangen;
    /// hochgerechnet auf jetzt), sonst der Generator, wenn die Cues ihm
    /// folgen, sonst der zuletzt empfangene Wert (steht).
    pub fn timecode_reference(&self) -> Option<(crate::core::Timecode, bool)> {
        if let Some((tc, at)) = self.last_timecode {
            let age = at.elapsed();
            if age < Duration::from_secs(1) {
                let ahead = crate::core::Timecode::from_duration(age, tc.fps);
                return Some((tc.add_frames(ahead.frames), true));
            }
        }
        if self.timecode.follow_generator {
            return Some(self.generator_timecode());
        }
        self.last_timecode.map(|(tc, _)| (tc, false))
    }

    /// Lädt der Cue gerade vor (angefordert, noch nicht bereit)?
    pub fn is_preloading(&self, cue_id: Uuid) -> bool {
        self.preload_wanted.contains(&cue_id) && !self.loaded_cues.contains(&cue_id)
    }
}

/// Wie viele GOs ab dem Playhead vorgeladen werden.
pub const PRELOAD_GOS: usize = 3;

/// Höchstens so viele Videos automatisch vorladen (je ein ffmpeg-Prozess).
pub const PRELOAD_MAX_VIDEO: usize = 4;

/// Höchstens so viele Audio-Cues automatisch vorladen (je ~2 s Puffer).
pub const PRELOAD_MAX_AUDIO: usize = 16;

/// Timecode- und Uhrzeit-Trigger so lange vorher vorladen.
pub const PRELOAD_TRIGGER_AHEAD: Duration = Duration::from_secs(10);

/// Automatisch vorladbare Medien eines Cues (er selbst oder die scharfen
/// Kinder einer Gruppe, rekursiv) mit Startposition und Routing; `true` =
/// Video. Cues (und Gruppen samt Inhalt) mit Vorladen „Off" fehlen, ebenso
/// chasende Cues (Timecode-In), die an wechselnder Stelle starten.
pub fn preload_items_of(cue: &Cue) -> Vec<(crate::engine::PreloadItem, bool)> {
    media_items_of(cue, true)
}

/// Wie [`preload_items_of`]; `respect_off = false` nimmt auch Cues mit
/// Vorladen „Off" (Load-Cue = ausdrücklicher Wunsch).
pub fn media_items_of(cue: &Cue, respect_off: bool) -> Vec<(crate::engine::PreloadItem, bool)> {
    let mut out = Vec::new();
    let mut stack = vec![cue];
    while let Some(c) = stack.pop() {
        if respect_off && c.preload == crate::core::PreloadMode::Off {
            continue;
        }
        match c.cue_type {
            CueType::Audio | CueType::Video if c.timecode_in.is_none() => {
                if let Some(path) = c.target_path.as_ref().filter(|p| !p.trim().is_empty()) {
                    out.push((
                        crate::engine::PreloadItem {
                            cue_id: c.id,
                            path: path.clone(),
                            seek: c.slices.first().map(|s| s.start).unwrap_or_default(),
                            route: c.route,
                        },
                        c.cue_type == CueType::Video,
                    ));
                }
            }
            CueType::Group => stack.extend(c.children.iter().rev().filter(|k| k.is_armed)),
            _ => {}
        }
    }
    out
}
