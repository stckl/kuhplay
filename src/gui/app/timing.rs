//! Laufzeiten, Restzeiten, Gruppen-Uhren und Scrubbing.

use super::*;

impl ShowApp {
    /// Spult einen laufenden Cue an `position` (Active-Cues-Scrubber).
    ///
    /// **Timecode-Gruppe:** Hat der Cue ein `timecode_in`
    /// (Chasing), wird zusätzlich der externe Timecode `timecode_in + position`
    /// in die Engine injiziert – alle chasing Cues springen damit auf ihre
    /// neue Zeit mit (`EngineCommand::InjectTimecode`).
    pub fn seek_running(&mut self, id: Uuid, position: Duration) {
        let mut commands = vec![EngineCommand::Seek {
            cue_id: id,
            position,
        }];
        if let Some(cue) = self.carts.find_cue_any(id) {
            if let Some(t0) = cue.timecode_in {
                let frames = crate::core::Timecode::from_duration(position, t0.fps).frames;
                commands.push(EngineCommand::InjectTimecode {
                    tc: crate::core::Timecode {
                        frames: t0.frames + frames,
                        fps: t0.fps,
                    },
                });
            }
        }
        self.dispatch(commands);
    }

    /// Darf für diesen Cue gerade ein Scrub-Seek dispatched werden?
    /// Throttled während des Ziehens (sonst ffmpeg-Neustart pro Frame → Ruckeln):
    /// mind. 150 ms Abstand oder > 2 % Positionssprung; `force` (Klick/Loslassen)
    /// geht immer durch. Rückgabe: true = senden.
    pub fn scrub_throttle(&mut self, id: Uuid, frac: f32, force: bool) -> bool {
        const MIN_INTERVAL: Duration = Duration::from_millis(150);
        const MIN_DELTA: f32 = 0.02;
        let now = Instant::now();
        let allow = match self.scrub_last.get(&id) {
            Some((at, last_frac)) => {
                force
                    || now.duration_since(*at) >= MIN_INTERVAL
                    || (frac - last_frac).abs() >= MIN_DELTA
            }
            None => true,
        };
        if allow {
            self.scrub_last.insert(id, (now, frac));
        }
        allow
    }

    /// Medien-Dauer eines Cues (aus dem Started-Event), falls bekannt.
    pub fn media_duration_of(&self, cue: &Cue) -> Option<Duration> {
        self.media_durations.get(&cue.id).copied().or_else(|| {
            let path = cue.target_path.as_deref()?;
            let is_media = matches!(cue.cue_type, CueType::Audio | CueType::Video);
            let is_local = !path.starts_with("http://") && !path.starts_with("https://");
            (is_media && is_local)
                .then(|| self.probed_durations.request(path))
                .flatten()
        })
    }

    /// Dauer für die Cue-Liste: Bei In/Out oder Slices zählt, was wirklich läuft.
    pub(super) fn listed_duration_of(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type == CueType::Group {
            return self.group_runtime(cue);
        }
        if cue.slices.is_empty() {
            return self.media_duration_of(cue);
        }
        Some(
            cue.slices
                .iter()
                .map(|slice| slice.duration().saturating_mul(slice.play_count.max(1)))
                .sum(),
        )
    }

    /// Laufzeit eines Cues (ohne eigenes Pre-/Post-Wait), Gruppen als
    /// Gesamtlaufzeit. `None`: unbekannt (Medium noch nicht geprüft, HTML/Text
    /// ohne Dauer) oder endlos.
    pub fn runtime_of(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type == CueType::Group {
            return self.group_runtime(cue);
        }
        if !cue.slices.is_empty() {
            return Some(
                cue.slices
                    .iter()
                    .map(|slice| slice.duration().saturating_mul(slice.play_count.max(1)))
                    .sum(),
            );
        }
        let base = if !cue.duration.is_zero() {
            cue.duration
        } else {
            match cue.cue_type {
                CueType::Audio | CueType::Video => self.media_duration_of(cue)?,
                CueType::Html
                | CueType::SlideShow
                | CueType::Image
                | CueType::Text
                | CueType::Fade
                | CueType::Wait => return None,
                // Sofort-Cues (Control, Netzwerk, MIDI, …).
                _ => return Some(Duration::ZERO),
            }
        };
        match cue.loop_mode {
            LoopMode::Once => Some(base),
            LoopMode::Count(n) => Some(base.saturating_mul(n.max(1))),
            LoopMode::Infinite => None,
        }
    }

    /// Gesamtlaufzeit einer Gruppe: Timeline = spätestes Ende eines Kindes,
    /// Sequential/Shuffle = Summe der Kinder (inkl. Pre-/Post-Wait) mal
    /// Durchgänge. `None`, wenn eine Länge unbekannt ist oder endlos.
    pub fn group_runtime(&self, group: &Cue) -> Option<Duration> {
        let armed = group.children.iter().filter(|c| c.is_armed);
        match group.group_mode {
            GroupMode::Timeline => armed
                .map(|c| Some(c.pre_wait + self.runtime_of(c)?))
                .try_fold(Duration::ZERO, |max, end| end.map(|e| max.max(e))),
            GroupMode::Sequential | GroupMode::Shuffle => {
                let pass = armed
                    .map(|c| Some(c.pre_wait + self.runtime_of(c)? + c.post_wait))
                    .try_fold(Duration::ZERO, |sum, d| d.map(|d| sum + d))?;
                match group.loop_mode {
                    LoopMode::Once => Some(pass),
                    LoopMode::Count(n) => Some(pass.saturating_mul(n.max(1))),
                    LoopMode::Infinite => None,
                }
            }
        }
    }

    /// Restzeit eines laufenden Cues (Gruppen: bis zum Ende der Gruppe).
    pub fn remaining_of(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type == CueType::Group {
            return self.group_remaining(cue);
        }
        match cue.status {
            CueStatus::Completed | CueStatus::Stopped | CueStatus::Error => Some(Duration::ZERO),
            CueStatus::Standby => Some(cue.pre_wait + self.runtime_of(cue)? + cue.post_wait),
            CueStatus::PreWait => Some(
                self.pre_wait_remaining(cue).unwrap_or(cue.pre_wait)
                    + self.runtime_of(cue)?
                    + cue.post_wait,
            ),
            CueStatus::PostWait => Some(cue.post_wait),
            _ => {
                let elapsed = self.elapsed_of(cue).unwrap_or_default();
                Some(self.runtime_of(cue)?.saturating_sub(elapsed) + cue.post_wait)
            }
        }
    }

    /// Gelaufene Zeit einer laufenden Gruppe (Gesamtlaufzeit − Restzeit).
    /// Ist die Laufzeit unbekannt (Endlos-Loop, Kind ohne Dauer), zählt die
    /// Wanduhr seit Start des aktuellen Durchgangs. `None` für andere Cues.
    pub fn group_elapsed(&self, cue: &Cue) -> Option<Duration> {
        if cue.cue_type != CueType::Group || !cue.status.is_active() {
            return None;
        }
        let positional = match cue.group_mode {
            GroupMode::Sequential | GroupMode::Shuffle => self.sequence_position(cue),
            GroupMode::Timeline => self
                .group_runtime(cue)
                .zip(self.group_remaining(cue))
                .map(|(total, left)| total.saturating_sub(left)),
        };
        positional.or_else(|| self.group_clocks.get(&cue.id).map(GroupClock::elapsed))
    }

    /// Gearmte Kinder einer Gruppe in Spielreihenfolge (Shuffle: aktuelle Runde).
    pub(super) fn armed_in_order(group: &Cue) -> Vec<&Cue> {
        if group.group_play_order.is_empty() || group.group_mode == GroupMode::Timeline {
            return group.children.iter().filter(|c| c.is_armed).collect();
        }
        group
            .group_play_order
            .iter()
            .filter_map(|id| group.children.iter().find(|c| c.id == *id))
            .filter(|c| c.is_armed)
            .collect()
    }

    /// Länge eines Durchgangs einer Gruppe für Anzeige und Scrubber:
    /// Sequential/Shuffle = Summe der Kinder (Pre-Wait + Laufzeit + Post-Wait;
    /// Kinder ohne Dauer zählen 0 und machen das Ende „offen"), Timeline =
    /// Gesamtlaufzeit. Rückgabe: (Länge, offen).
    pub fn group_pass_runtime(&self, group: &Cue) -> Option<(Duration, bool)> {
        match group.group_mode {
            GroupMode::Timeline => self.group_runtime(group).map(|d| (d, false)),
            GroupMode::Sequential | GroupMode::Shuffle => {
                let mut open = false;
                let total = Self::armed_in_order(group)
                    .into_iter()
                    .map(|c| {
                        let run = self.runtime_of(c);
                        open |= run.is_none();
                        c.pre_wait + run.unwrap_or_default() + c.post_wait
                    })
                    .sum();
                Some((total, open))
            }
        }
    }

    /// Position im aktuellen Durchgang einer Sequential/Shuffle-Gruppe:
    /// Fenster der Kinder davor + Fortschritt im laufenden Kind. `None`,
    /// wenn gerade kein Kind läuft.
    pub(super) fn sequence_position(&self, group: &Cue) -> Option<Duration> {
        let mut start = Duration::ZERO;
        for child in Self::armed_in_order(group) {
            let run = self.runtime_of(child);
            if child.status.is_active() {
                let within = match child.status {
                    CueStatus::PreWait => child
                        .pre_wait
                        .saturating_sub(self.pre_wait_remaining(child).unwrap_or(child.pre_wait)),
                    CueStatus::PostWait => child.pre_wait + run.unwrap_or_default(),
                    _ if child.cue_type == CueType::Group => {
                        child.pre_wait + self.group_elapsed(child).unwrap_or_default()
                    }
                    _ => child.pre_wait + self.elapsed_of(child).unwrap_or_default(),
                };
                return Some(start + within);
            }
            start += child.pre_wait + run.unwrap_or_default() + child.post_wait;
        }
        None
    }

    /// Spult eine laufende Gruppe an `position` (im aktuellen Durchgang):
    /// das passende Kind startet bzw. springt mit (siehe `CueList::seek_group`).
    pub fn seek_group(&mut self, id: Uuid, position: Duration) {
        let mut runtimes = HashMap::new();
        if let Some(group) = self.carts.find_cue_any(id) {
            let mut stack: Vec<&Cue> = group.children.iter().collect();
            while let Some(cue) = stack.pop() {
                stack.extend(cue.children.iter());
                if let Some(run) = self.runtime_of(cue) {
                    runtimes.insert(cue.id, run);
                }
            }
        }
        let commands = self.carts.seek_group(id, position, &runtimes);
        self.dispatch(commands);
    }

    /// Hält die Wanduhren laufender Gruppen aktuell (jeden Frame): Start beim
    /// Aktivwerden, Einfrieren bei Pause, Neustart je Loop-Durchgang.
    pub(super) fn sync_group_clocks(&mut self) {
        fn walk(cues: &[Cue], seen: &mut Vec<(Uuid, bool, u32)>) {
            for cue in cues {
                if cue.cue_type == CueType::Group {
                    if cue.status.is_active() {
                        let paused = cue.status == CueStatus::Paused;
                        seen.push((cue.id, paused, cue.group_iterations_done));
                    }
                    walk(&cue.children, seen);
                }
            }
        }
        let mut seen = Vec::new();
        for index in 0..self.carts.cart_count() {
            walk(self.carts.cart(index).cues(), &mut seen);
        }
        self.group_clocks
            .retain(|id, _| seen.iter().any(|(s, _, _)| s == id));
        for (id, paused, iteration) in seen {
            let clock = self
                .group_clocks
                .entry(id)
                .or_insert_with(|| GroupClock::start(iteration));
            if clock.iteration != iteration {
                *clock = GroupClock::start(iteration);
            }
            clock.set_paused(paused);
        }
    }

    /// Restzeit einer Gruppe: Timeline = das am längsten laufende Kind,
    /// Sequential/Shuffle = laufendes + wartende Kinder + übrige Durchgänge.
    pub(super) fn group_remaining(&self, group: &Cue) -> Option<Duration> {
        if !group.status.is_active() {
            return match group.status {
                CueStatus::Standby => self.group_runtime(group),
                _ => Some(Duration::ZERO),
            };
        }
        let armed = group.children.iter().filter(|c| c.is_armed);
        match group.group_mode {
            GroupMode::Timeline => armed
                .map(|c| self.remaining_of(c))
                .try_fold(Duration::ZERO, |max, r| r.map(|r| max.max(r))),
            GroupMode::Sequential | GroupMode::Shuffle => {
                let pass = armed
                    .map(|c| self.remaining_of(c))
                    .try_fold(Duration::ZERO, |sum, r| r.map(|r| sum + r))?;
                let passes = match group.loop_mode {
                    LoopMode::Infinite => return None,
                    other => other.total_iterations(),
                };
                let left = passes.saturating_sub(group.group_iterations_done + 1);
                if left == 0 {
                    return Some(pass);
                }
                let full = armed_pass(self, group)?;
                Some(pass + full.saturating_mul(left))
            }
        }
    }

    /// Fade-Out am Ende: blendet laufende Gruppen mit Fade-Out die letzten
    /// Sekunden vor ihrem Ende aus (einmal je Lauf).
    pub(super) fn fade_out_ending_groups(&mut self) {
        fn walk(app: &ShowApp, cues: &[Cue], out: &mut Vec<(Uuid, Vec<Uuid>, Duration)>) {
            for cue in cues {
                if cue.cue_type != CueType::Group {
                    continue;
                }
                if cue.status == CueStatus::Playing
                    && !cue.group_fade_out.is_zero()
                    && !app.groups_fading_out.contains(&cue.id)
                {
                    if let Some(left) = app
                        .group_remaining(cue)
                        .filter(|left| *left <= cue.group_fade_out)
                    {
                        let children = cue
                            .children
                            .iter()
                            .filter(|c| c.status.is_active())
                            .map(|c| c.id)
                            .collect();
                        out.push((cue.id, children, left));
                    }
                }
                walk(app, &cue.children, out);
            }
        }
        let mut ending = Vec::new();
        walk(self, self.carts.active().cues(), &mut ending);
        // Nicht mehr laufende Gruppen dürfen beim nächsten Lauf wieder faden.
        let carts = &self.carts;
        self.groups_fading_out.retain(|id| {
            carts
                .find_cue_any(*id)
                .is_some_and(|g| g.status == CueStatus::Playing)
        });
        let mut commands = Vec::new();
        for (group, children, left) in ending {
            self.groups_fading_out.insert(group);
            for child in children {
                commands.push(EngineCommand::Fade {
                    cue_id: Uuid::new_v4(),
                    target_cue: Some(child),
                    from: None,
                    volume: Some(0.0),
                    opacity: Some(0.0),
                    duration: left,
                    curve: crate::core::FadeCurve::Decibel,
                    stop_when_done: false,
                });
            }
        }
        self.dispatch(commands);
    }

    /// Elapsed-Zeit eines aktiven Cues (Playing: laufend akkumuliert,
    /// Paused: akkumulierter Wert bis zur Pause).
    pub fn elapsed_of(&self, cue: &Cue) -> Option<Duration> {
        match cue.status {
            CueStatus::Playing => {
                let banked = self.banked.get(&cue.id).copied().unwrap_or_default();
                self.started_at
                    .get(&cue.id)
                    .map(|start| banked + start.elapsed())
            }
            CueStatus::Paused => self.banked.get(&cue.id).copied(),
            _ => None,
        }
    }

    pub(super) fn note_started(&mut self, id: Uuid) {
        self.started_at.insert(id, Instant::now());
    }

    pub(super) fn note_paused(&mut self, id: Uuid) {
        if let Some(start) = self.started_at.remove(&id) {
            *self.banked.entry(id).or_default() += start.elapsed();
        }
    }

    pub(super) fn note_resumed(&mut self, id: Uuid) {
        self.started_at.insert(id, Instant::now());
    }

    pub(super) fn note_finished(&mut self, id: Uuid) {
        self.note_paused(id);
        self.banked.remove(&id);
    }

    pub(super) fn clear_timing(&mut self) {
        self.started_at.clear();
        self.banked.clear();
        self.prewait_started.clear();
    }
}

/// Länge eines vollen Durchgangs einer Sequential/Shuffle-Gruppe.
pub(super) fn armed_pass(app: &ShowApp, group: &Cue) -> Option<Duration> {
    group
        .children
        .iter()
        .filter(|c| c.is_armed)
        .map(|c| Some(c.pre_wait + app.runtime_of(c)? + c.post_wait))
        .try_fold(Duration::ZERO, |sum, d| d.map(|d| sum + d))
}

/// Wanduhr einer laufenden Gruppe (aktueller Durchgang, Pausen eingefroren).
#[derive(Debug, Clone, Copy)]
pub(super) struct GroupClock {
    since: Option<Instant>,
    banked: Duration,
    iteration: u32,
}

impl GroupClock {
    fn start(iteration: u32) -> Self {
        Self {
            since: Some(Instant::now()),
            banked: Duration::ZERO,
            iteration,
        }
    }

    fn elapsed(&self) -> Duration {
        self.banked + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }

    fn set_paused(&mut self, paused: bool) {
        match (paused, self.since) {
            (true, Some(start)) => {
                self.banked += start.elapsed();
                self.since = None;
            }
            (false, None) => self.since = Some(Instant::now()),
            _ => {}
        }
    }
}
