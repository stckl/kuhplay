//! DeckLink-/SDI-Ausgabe: Start aus der Umgebung, Statistik, Bildtakt.

use super::*;

impl RealMediaEngine {
    /// Startet die Decklink-Ausgabe aus den Umgebungsvariablen
    /// (`KUHPLAY_DECKLINK_*`, siehe [`DecklinkConfig::from_env`]) und hängt
    /// sie an die Engine. Produktiver Einstiegspunkt (aus
    /// [`spawn_real_engine_with_join`]); `new()` lässt Decklink bewusst aus,
    /// damit Tests die Engine ohne Env-Side-Effects bauen können.
    pub fn start_decklink_from_env(&mut self) {
        let Some((config, stage)) = DecklinkConfig::from_env() else {
            return;
        };
        // Key-Ausgang (Key/Fill): eigener Decklink-Port, Alpha → Luma.
        if let Ok(key_device) = std::env::var("KUHPLAY_DECKLINK_KEY_DEVICE") {
            if !key_device.trim().is_empty() {
                let key_config = DecklinkConfig {
                    device: key_device.clone(),
                    ..config.clone()
                };
                match DecklinkSink::start(&key_config) {
                    Ok(mut out) => {
                        info!(device = %key_device, "decklink key output gestartet");
                        if let Err(err) = out.start_scheduled() {
                            warn!(%err, "decklink key: scheduled nicht gestartet – Sync-Modus");
                        }
                        self.decklink_key = Some(out);
                    }
                    Err(err) => warn!(%err, "decklink key output fehlgeschlagen"),
                }
            }
        }
        match DecklinkSink::start(&config) {
            Ok(mut output) => {
                info!(
                    device = %config.device,
                    stage = %stage,
                    "{}x{}@{} → decklink",
                    config.width,
                    config.height,
                    config.fps
                );
                // G4: Scheduled Playback – die Karte gibt den Takt vor.
                if let Err(err) = output.start_scheduled() {
                    warn!(%err, "decklink scheduled playback nicht gestartet – Sync-Modus");
                }
                self.decklink = Some(output);
                self.decklink_stage = stage;
                self.decklink_fps = config.fps.max(1);
            }
            Err(err) => {
                warn!(%err, "decklink output konnte nicht gestartet werden – deaktiviert");
            }
        }
    }

    /// Setzt den gemeinsamen Statistik-Store (G4) – aus spawn_real_engine_with_join.
    pub fn with_decklink_stats(
        mut self,
        stats: std::sync::Arc<std::sync::Mutex<crate::engine::decklink::DecklinkStats>>,
    ) -> Self {
        self.decklink_stats_handle = stats;
        self
    }

    /// Hängt eine Decklink-Senke programmatisch an (für Tests: Capture-Senke).
    pub fn with_decklink(mut self, output: DecklinkSink, stage: String, fps: u32) -> Self {
        self.decklink = Some(output);
        self.decklink_stage = stage;
        self.decklink_fps = fps.max(1);
        self
    }

    /// DeckLink-Statistik (late, dropped, queued) – G4; (0,0,0) ohne native Senke.
    pub fn decklink_stats(&self) -> (u64, u64, u64) {
        self.decklink
            .as_ref()
            .map(|d| d.stats())
            .unwrap_or((0, 0, 0))
    }

    /// Pflegt die geteilte Statistik im EngineHandle (GUI/Remote, G4).
    pub(super) fn publish_decklink_stats(&self) {
        let (late, dropped, queued) = self.decklink_stats();
        let frames = self.decklink_frames_pushed();
        *self.decklink_stats_handle.lock_safe() = crate::engine::decklink::DecklinkStats {
            frames,
            late,
            dropped,
            queued,
        };
    }

    /// Anzahl der auf die Decklink-Ausgabe gepushten Frames (0 ohne Decklink).
    pub fn decklink_frames_pushed(&self) -> u64 {
        self.decklink
            .as_ref()
            .map(|d| d.frames_pushed())
            .unwrap_or(0)
    }

    /// Pusht das aktuelle Compositor-Frame der Decklink-Stage im
    /// konfigurierten Takt auf die Hardware. SDI braucht einen
    /// kontinuierlichen Stream – auch bei statischem Inhalt; bis zum ersten
    /// Composite der Stage wird ein schwarzes Frame geschickt. Ein
    /// fehlgeschlagener Push (z. B. Größen-Mismatch oder ffmpeg gestorben)
    /// deaktiviert die Ausgabe (kein Spam, kein Panic).
    pub(super) fn tick_decklink(&mut self, now: Duration) {
        let Some(sink) = &self.decklink else {
            return;
        };
        // Die Karte ist der Taktgeber: Liefern, sobald ihr Vorlauf sinkt. So kann
        // die Engine-Uhr nicht von der Karte wegdriften.
        match sink.needs_frame() {
            Some(false) => return,
            Some(true) => {}
            None => {
                if now < self.decklink_next_push {
                    return;
                }
                // Review G2: Bruch-Bildraten (29,97/59,94) korrekt takten. Fester
                // Abstand, damit der grobe Engine-Takt die Bildrate nicht senkt.
                let interval = crate::engine::decklink::fps_frame_interval(self.decklink_fps);
                self.decklink_next_push = if now > self.decklink_next_push + interval * 2 {
                    now + interval
                } else {
                    self.decklink_next_push + interval
                };
            }
        }

        let (width, height) = match &self.decklink {
            Some(out) => (out.width(), out.height()),
            None => return,
        };
        // Route-Bild statt Stage-Bild: Die konfigurierte Stage (KUHPLAY_DECKLINK_STAGE)
        // liefert ueber ihre erste Region die Route, deren gerendertes Bild auf
        // die Karte geht. Ohne Route: schwarz (wie vorher ohne Canvas).
        // Key/Fill: Die Bild-Region geht auf den Haupt-Ausgang, die Alpha der
        // Key-Region als Luma auf den Key-Ausgang.
        let (fill_route, key_route) = self
            .stages
            .get(&self.decklink_stage)
            .map(|stage| stage.fill_and_key_routes())
            .unwrap_or((None, None));
        let route_frames = self.route_frames.clone();
        let frame_of = |route_id: Option<uuid::Uuid>| -> Option<Arc<VideoFrame>> {
            route_id.and_then(|id| route_frames.lock_safe().get(&id).cloned())
        };
        let fill_frame = frame_of(fill_route);
        let key_frame = frame_of(key_route);
        let black = Arc::new(VideoFrame::black(width, height));
        let frame = fill_frame.as_ref().unwrap_or(&black);
        // Route-Bild ≠ Karten-Auflösung → Nearest-Neighbor-Scaling.
        let scaled;
        let frame = if frame.width == width && frame.height == height {
            frame
        } else {
            scaled = Arc::new(scale_nearest(frame, width, height));
            &scaled
        };
        self.publish_decklink_stats();
        use crate::engine::output_sink::OutputSink as _;
        // `decklink` ist oben geprüft; `if let` statt `unwrap`, falls sich
        // das je ändert.
        let result = match self.decklink.as_mut() {
            Some(out) => out.push(frame),
            None => return,
        };
        if let Err(err) = result {
            warn!(%err, "decklink push fehlgeschlagen – Ausgabe deaktiviert");
            self.decklink = None;
        }
        // Key-SDI (Key/Fill): Alpha der Key-Route als Luma auf den Key-Port.
        if let Some(key_out) = self.decklink_key.as_mut() {
            if let Some(kf) = key_frame {
                let key_luma = if kf.width == width && kf.height == height {
                    crate::engine::decklink::alpha_to_luma(&kf)
                } else {
                    crate::engine::decklink::alpha_to_luma(&scale_nearest(&kf, width, height))
                };
                if let Err(err) = key_out.push(&Arc::new(key_luma)) {
                    warn!(%err, "decklink key push fehlgeschlagen – Key-Ausgabe deaktiviert");
                    self.decklink_key = None;
                }
            }
        }
    }
}
