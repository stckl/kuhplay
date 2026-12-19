//! Audio-/Video-Backends starten, stoppen, neu starten; Audio-Patch; Vorladen.

use super::*;

impl RealMediaEngine {
    /// Medien-Position eines Playbacks (Backend für Media, Wanduhr sonst).
    ///
    /// Assoziierte Funktion mit Feld-Referenzen, damit sie innerhalb des
    /// Tick-Loops aufgerufen werden kann, während `active` mutably geborgt ist
    /// (disjunkte Felder → keine Borrow-Konflikte).
    pub(super) fn position_of(
        audio: &Option<AudioBackend>,
        video: &VideoBackend,
        playback: &ActivePlayback,
        cue_id: Uuid,
        now: Duration,
    ) -> Duration {
        match &playback.kind {
            PlaybackKind::Audio => {
                playback.seek_base
                    + audio
                        .as_ref()
                        .and_then(|a| a.position(cue_id))
                        .unwrap_or_default()
            }
            PlaybackKind::Video => playback.seek_base + video.position(cue_id).unwrap_or_default(),
            _ => playback.wall_elapsed(now),
        }
    }

    /// Backend-EOF erreicht? (Einheiten-Ende ohne Cue-Duration).
    pub(super) fn backend_eof(
        audio: &Option<AudioBackend>,
        video: &VideoBackend,
        playback: &ActivePlayback,
        cue_id: Uuid,
    ) -> bool {
        match &playback.kind {
            PlaybackKind::Audio => audio
                .as_ref()
                .map(|a| a.is_finished(cue_id))
                .unwrap_or(false),
            PlaybackKind::Video => video.is_eof(cue_id),
            _ => false,
        }
    }

    /// Startet die Backend-Wiedergabe eines Media-Cues (Audio/Video).
    #[allow(clippy::too_many_arguments)] // Backend-Setup: alle Parameter fachlich nötig
    pub(super) fn start_media_backend(
        audio: &mut Option<AudioBackend>,
        video: &mut VideoBackend,
        audio_broken_reported: &mut bool,
        cue_id: Uuid,
        kind: &PlaybackKind,
        path: &Option<String>,
        seek: Duration,
        route: Option<crate::core::AudioRoute>,
    ) -> Result<Option<Duration>, String> {
        let path = match path {
            Some(path) if !path.trim().is_empty() => path,
            _ => return Err("no media path".to_string()),
        };
        if !Path::new(path).exists() {
            return Err(format!("media file not found: {path}"));
        }
        match kind {
            PlaybackKind::Audio => {
                let audio = audio.as_mut().ok_or_else(|| {
                    if !*audio_broken_reported {
                        *audio_broken_reported = true;
                        warn!("audio device unavailable");
                    }
                    "no audio output device available".to_string()
                })?;
                audio
                    .add_voice(cue_id, path, seek, route)
                    .map_err(|e| format!("audio: {e}"))?;
                Ok(None)
            }
            PlaybackKind::Video => {
                let info = video
                    .play(cue_id, path, seek)
                    .map_err(|e| format!("video: {e}"))?;
                // Tonspur des Videos mitlaufen lassen: symphonia dekodiert den
                // Audio-Track aus demselben Container, gepaces gegen den cpal-
                // Callback (Echtzeit) — Start im selben Tick wie das Video, also
                // synchron. Videos ohne Tonspur: Fehler wird ignoriert (nur Log).
                if let Some(audio) = audio.as_mut() {
                    if let Err(err) = audio.add_voice(cue_id, path, seek, route) {
                        debug!(%err, "video cue has no decodable audio track");
                    }
                }
                Ok(info.duration)
            }
            _ => Ok(None),
        }
    }

    /// Startet eine Einheit neu (Loop/Slice) im Backend.
    pub(super) fn restart_backend(
        audio: &mut Option<AudioBackend>,
        video: &mut VideoBackend,
        cue_id: Uuid,
        playback: &ActivePlayback,
    ) {
        let offset = playback
            .plan_offset
            .get(playback.plan_index)
            .copied()
            .unwrap_or_default();
        match &playback.kind {
            PlaybackKind::Audio => {
                if let Some(audio) = audio.as_mut() {
                    audio.seek(cue_id, offset);
                }
            }
            PlaybackKind::Video => {
                if let Some(path) = &playback.path {
                    let _ = video.play(cue_id, path, offset);
                }
                if let Some(audio) = audio.as_mut() {
                    audio.seek(cue_id, offset);
                }
            }
            _ => {}
        }
    }

    /// Wendet den Audio-Patch an: primäres Gerät (System-Standard bzw. vom
    /// Nutzer gewählt) plus alle weiteren im Patch referenzierten Geräte
    /// parallel – jeder Stream mit dem gemeinsamen Mixer, damit dieselben
    /// Voices überall laufen. Nicht mehr referenzierte Extra-Streams werden
    /// geschlossen, fehlende Geräte melden `Error` (ohne die Show zu stoppen).
    pub(super) fn apply_audio_patch(&mut self) {
        let patch = self.audio_patch.clone();
        // Primäres Backend sicherstellen.
        if self.audio.is_none() {
            match AudioBackend::new() {
                Ok(backend) => self.audio = Some(backend),
                Err(err) => {
                    if !self.audio_broken_reported {
                        self.audio_broken_reported = true;
                        warn!(%err, "audio device unavailable");
                    }
                    self.emit(EngineEvent::Error {
                        cue_id: None,
                        message: format!("no audio output device available: {err}"),
                    });
                    return;
                }
            }
        }
        if let Some(primary) = &self.audio {
            primary.set_channel_outputs(patch.device_output_mask(None));
        }
        // Weitere Geräte parallel verwalten.
        let wanted: Vec<String> = patch.devices().into_iter().flatten().collect();
        self.extra_audio
            .retain(|b| b.device_name().is_some_and(|n| wanted.contains(&n)));
        let Some(primary) = &self.audio else {
            return;
        };
        let mixer = primary.mixer();
        for name in &wanted {
            let existing = self
                .extra_audio
                .iter()
                .find(|b| b.device_name().as_deref() == Some(name.as_str()));
            if let Some(backend) = existing {
                backend.set_channel_outputs(patch.device_output_mask(Some(name)));
                continue;
            }
            match AudioBackend::with_shared_mixer(Some(name), mixer.clone()) {
                Ok(backend) => {
                    backend.set_channel_outputs(patch.device_output_mask(Some(name)));
                    info!(device = %name, "zusätzliches Audio-Gerät parallel gestartet");
                    self.extra_audio.push(backend);
                }
                Err(err) => {
                    warn!(device = %name, %err, "zusätzliches Audio-Gerät nicht verfügbar");
                    self.emit(EngineEvent::Error {
                        cue_id: None,
                        message: format!("audio output \"{name}\" not available: {err}"),
                    });
                }
            }
        }
    }

    /// Einen Cue startbereit machen: Video → ffmpeg pausiert auf dem ersten
    /// Bild (kein Schwarz beim GO), Ton (Audio-Datei oder Tonspur des Videos)
    /// → Datei offen und Anfang dekodiert. `Loaded` meldet der Tick, sobald
    /// alles bereitliegt. `pin` = Load-Cue (bleibt bis Start/Unload).
    pub(super) fn preload_media(
        &mut self,
        cue_id: Uuid,
        path: &str,
        seek: Duration,
        route: Option<crate::core::AudioRoute>,
        pin: bool,
    ) {
        if self.active.contains_key(&cue_id) || !Path::new(path).exists() {
            return;
        }
        let is_video = crate::engine::video_backend::probe(path).is_ok();
        if is_video {
            if let Err(err) = self.video.preload(cue_id, path, seek, pin) {
                debug!(%cue_id, %err, "video preload fehlgeschlagen");
                return;
            }
        }
        if let Some(audio) = self.audio.as_mut() {
            // Videos ohne Tonspur: Decoder meldet EOF, gilt als bereit.
            if let Err(err) = audio.preload_voice(cue_id, path, seek, route, pin) {
                debug!(%cue_id, %err, "audio preload fehlgeschlagen");
            }
        }
        self.preload_pending
            .entry(cue_id)
            .or_insert_with(Instant::now);
    }

    /// Vorladung eines Cues freigeben (Video und Ton). `true`, wenn etwas da war.
    pub(super) fn unload_media(&mut self, cue_id: Uuid) -> bool {
        self.preload_pending.remove(&cue_id);
        let video = self.video.unload(cue_id);
        let audio = self.audio.as_mut().is_some_and(|a| a.unload_voice(cue_id));
        video || audio
    }

    /// Automatische Vorladungen auf `items` setzen (siehe
    /// [`EngineCommand::Preload`]).
    pub(super) fn set_preloads(&mut self, items: Vec<crate::engine::PreloadItem>) {
        let keep: HashSet<Uuid> = items.iter().map(|i| i.cue_id).collect();
        let mut unloaded: Vec<Uuid> = self.video.retain_transient(&keep);
        if let Some(audio) = self.audio.as_mut() {
            unloaded.extend(audio.retain_preloads(&keep));
        }
        unloaded.sort();
        unloaded.dedup();
        for cue_id in unloaded {
            self.preload_pending.remove(&cue_id);
            self.emit(EngineEvent::Unloaded { cue_id });
        }
        for item in items {
            self.preload_media(item.cue_id, &item.path, item.seek, item.route, false);
        }
    }

    /// Meldet Vorladungen, die inzwischen startbereit sind (`Loaded`).
    pub(super) fn poll_preloads(&mut self) {
        if self.preload_pending.is_empty() {
            return;
        }
        let mut ready = Vec::new();
        self.preload_pending.retain(|cue_id, since| {
            let video = self.video.preload_ready(*cue_id);
            let audio = self.audio.as_ref().and_then(|a| a.preload_ready(*cue_id));
            if video.is_none() && audio.is_none() {
                return false; // gestartet oder freigegeben
            }
            // Video braucht sein erstes Bild, der Ton seinen Puffer. Hängt
            // etwas (kaputte Datei), nach 10 s aufgeben – der Cue lädt dann
            // beim GO wie bisher.
            if video.unwrap_or(true) && audio.unwrap_or(true) {
                ready.push(*cue_id);
                return false;
            }
            since.elapsed() < Duration::from_secs(10)
        });
        for cue_id in ready {
            self.emit(EngineEvent::Loaded { cue_id });
        }
    }

    /// Stoppt das Backend eines Cues (Stop/Devamp/Ende).
    pub(super) fn stop_backend(
        audio: &mut Option<AudioBackend>,
        video: &mut VideoBackend,
        cue_id: Uuid,
        playback: &ActivePlayback,
    ) {
        match &playback.kind {
            PlaybackKind::Audio => {
                if let Some(audio) = audio.as_mut() {
                    audio.stop_voice(cue_id);
                }
            }
            PlaybackKind::Video => {
                video.stop(cue_id);
                if let Some(audio) = audio.as_mut() {
                    audio.stop_voice(cue_id);
                }
            }
            _ => {}
        }
    }
}
