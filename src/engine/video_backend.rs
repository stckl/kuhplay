//! Echtes Video-Backend: Dekodierung über den externen **ffmpeg**-Prozess.
//!
//! ## Architektur
//!
//! * `ffprobe` liefert Metadaten (Auflösung, Framerate, Dauer).
//! * `ffmpeg -f rawvideo -pix_fmt rgba -` dekodiert auf stdout; ein
//!   **Reader-Thread** liest RGBA-Frames (frame-genau: `w*h*4` Bytes) und
//!   pacet sie über eine virtuelle Clock (`started_at + pausiert + n/fps`) –
//!   unabhängig vom Decode-Durchsatz (ffmpeg läuft so schnell wie möglich,
//!   der Reader taktet die Ausgabe).
//! * Jedes angezeigte Frame landet als `Arc<VideoFrame>` im [`FrameStore`]
//!   (GUI/Compositor lesen daraus).
//! * Steuerung (Pause/Resume/Seek/Stop) über ein Control-Channel; Seek =
//!   Kind-Prozess töten und mit `-ss` neu starten.
//!
//! ## Erweiterung
//!
//! * GPU-Dekodierung (`-hwaccel auto`) + Zero-Copy-Upload in eine Textur.
//! * Mehrere parallele Streams pro Cue (Slices/Play-Counts).
//! * NDI-Aufnahme als Quelle (statt Datei).

use crate::sync::LockExt;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::frame::{FrameStore, VideoFrame};

/// Steuerbefehle an einen Video-Player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoControl {
    Pause,
    Resume,
    Stop,
    /// Springt an `position` (Kind-Prozess neu starten mit `-ss`).
    Seek(Duration),
}

/// Gemeinsamer Player-Zustand (Reader-Thread ↔ Engine).
struct PlayerState {
    /// Angezeigte Frames (für Position + EOF-Erkennung).
    frames_shown: u64,
    /// Pausiert?
    paused: bool,
    /// Virtuelle Uhr: Startzeit + akkumulierte Pausenzeit.
    started_at: Instant,
    paused_accum: Duration,
    paused_since: Option<Instant>,
    /// Reader hat EOF (Pipe geschlossen).
    eof: bool,
}

impl PlayerState {
    fn new() -> Self {
        Self {
            frames_shown: 0,
            paused: false,
            started_at: Instant::now(),
            paused_accum: Duration::ZERO,
            paused_since: None,
            eof: false,
        }
    }
}

/// Ein laufender Video-Player.
struct VideoPlayer {
    state: Arc<Mutex<PlayerState>>,
    control: crossbeam_channel::Sender<VideoControl>,
    // Kind-Prozess-Lebenszeit.
    child: Arc<Mutex<Option<Child>>>,
    /// Metadaten der Datei (ein Sprung fragt ffprobe nicht erneut).
    info: VideoInfo,
    /// Start dieses ffmpeg-Prozesses (Wartezeit auf das erste Bild).
    started: Instant,
}

/// So lange wartet ein neuer Sprung höchstens auf das erste Bild des vorigen.
const SEEK_FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(500);

/// Videometadaten (aus ffprobe).
#[derive(Debug, Clone, Copy)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: Option<Duration>,
}

/// Das Video-Backend: ffmpeg-Prozesse + Frame-Store.
pub struct VideoBackend {
    players: HashMap<Uuid, VideoPlayer>,
    frames: FrameStore,
    /// Frames pro Sekunde des letzten Starts (für Position).
    fps: HashMap<Uuid, f64>,
    /// Neuester Sprung, der noch auf das erste Bild des vorigen wartet.
    pending_seeks: HashMap<Uuid, (String, Duration)>,
    /// Vorgeladene Player (Cue im Standby): ffmpeg läuft pausiert, das erste
    /// Bild liegt bereit. `play` mit gleicher Datei + Startposition übernimmt
    /// ihn – das Video ist sofort da statt nach ~150 ms Schwarz.
    preloaded: HashMap<Uuid, (VideoPlayer, String, Duration)>,
    /// Vorgeladene Player, die bleiben, bis sie laufen oder entladen werden
    /// (Load-Cue). Die übrigen sind der automatisch vorgeladene Standby-Cue.
    pinned: HashSet<Uuid>,
    /// Größte Ausgabe-Fläche (größte Stage): größere Videos verkleinert schon
    /// ffmpeg darauf – spart bei 4K auf einer 1080p-Stage drei Viertel des
    /// Rohdatenstroms (Pipe + CPU-Compositing).
    max_frame: (u32, u32),
}

impl VideoBackend {
    pub fn new(frames: FrameStore) -> Self {
        Self {
            players: HashMap::new(),
            frames,
            fps: HashMap::new(),
            pending_seeks: HashMap::new(),
            preloaded: HashMap::new(),
            pinned: HashSet::new(),
            max_frame: (1920, 1080),
        }
    }

    /// Größte Stage-Fläche setzen (Engine, bei jeder Stage-Konfiguration).
    /// Gilt für ab jetzt gestartete Videos.
    pub fn set_max_frame(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.max_frame = (width, height);
        }
    }

    /// Woher kommt das ffmpeg-Binary?
    /// 1. `KUHPLAY_FFMPEG` (voller Pfad),
    /// 2. `ffmpeg`/`ffmpeg.exe` **neben unserer eigenen exe** (gebundelt mit ausliefern),
    /// 3. `ffmpeg` aus dem PATH.
    ///
    /// ffprobe-Binary: env `KUHPLAY_FFPROBE`, sonst neben der App (gebundelt, G7), sonst PATH.
    /// Gleiche Suchreihenfolge wie [`Self::ffmpeg_binary`].
    pub fn ffprobe_binary() -> String {
        if let Ok(path) = std::env::var("KUHPLAY_FFPROBE") {
            if !path.trim().is_empty() {
                return path;
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let name = if cfg!(windows) {
                    "ffprobe.exe"
                } else {
                    "ffprobe"
                };
                let sibling = dir.join(name);
                if sibling.is_file() {
                    return sibling.display().to_string();
                }
            }
        }
        "ffprobe".to_string()
    }

    pub fn ffmpeg_binary() -> String {
        if let Ok(path) = std::env::var("KUHPLAY_FFMPEG") {
            if !path.trim().is_empty() {
                return path;
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let name = if cfg!(windows) {
                    "ffmpeg.exe"
                } else {
                    "ffmpeg"
                };
                let sibling = dir.join(name);
                if sibling.is_file() {
                    return sibling.display().to_string();
                }
            }
        }
        "ffmpeg".to_string()
    }

    /// Startet einen Player für `path` (ffmpeg-Dekodierung).
    /// `seek` = Startposition. Liefert die Metadaten.
    pub fn play(&mut self, cue_id: Uuid, path: &str, seek: Duration) -> Result<VideoInfo, String> {
        // Vorgeladen (gleiche Datei + Startposition): Uhr auf jetzt, weiter –
        // ohne stop(), das würde das bereitliegende erste Bild löschen.
        self.pinned.remove(&cue_id);
        if let Some((player, pre_path, pre_seek)) = self.preloaded.remove(&cue_id) {
            if pre_path == path && pre_seek == seek && !self.players.contains_key(&cue_id) {
                {
                    let mut s = player.state.lock_safe();
                    s.started_at = Instant::now();
                    s.paused_accum = Duration::ZERO;
                    s.paused_since = None;
                    s.paused = false;
                }
                let info = player.info;
                self.fps.insert(cue_id, info.fps.max(1.0));
                self.players.insert(cue_id, player);
                return Ok(info);
            }
            Self::end_player(player);
        }
        self.stop(cue_id);
        let info = probe(path)?;
        let state = Arc::new(Mutex::new(PlayerState::new()));
        let (tx, rx) = crossbeam_channel::unbounded::<VideoControl>();
        let child = Arc::new(Mutex::new(None::<Child>));
        self.spawn_ffmpeg(cue_id, path, seek, &info, state.clone(), rx, child.clone());
        self.fps.insert(cue_id, info.fps.max(1.0));
        self.players.insert(
            cue_id,
            VideoPlayer {
                state,
                control: tx,
                child,
                info,
                started: Instant::now(),
            },
        );
        Ok(info)
    }

    /// Lädt einen Player vor: ffmpeg startet pausiert bei `seek`, das erste
    /// Bild liegt danach im Frame-Store (sichtbar erst, wenn der Cue läuft).
    ///
    /// `pin = false` (automatisches Vorladen): räumt
    /// [`Self::retain_transient`] wieder ab, sobald der Cue nicht mehr ansteht.
    /// `pin = true` (Load-Cue): bleibt, bis er läuft oder entladen wird.
    pub fn preload(
        &mut self,
        cue_id: Uuid,
        path: &str,
        seek: Duration,
        pin: bool,
    ) -> Result<(), String> {
        if self.players.contains_key(&cue_id) {
            return Ok(()); // läuft schon
        }
        if pin {
            self.pinned.insert(cue_id);
        }
        if let Some((_, pre_path, pre_seek)) = self.preloaded.get(&cue_id) {
            if pre_path == path && *pre_seek == seek {
                return Ok(());
            }
        }
        if let Some((player, _, _)) = self.preloaded.remove(&cue_id) {
            Self::end_player(player);
        }
        let info = probe(path)?;
        let mut state = PlayerState::new();
        state.paused = true;
        state.paused_since = Some(Instant::now());
        let state = Arc::new(Mutex::new(state));
        let (tx, rx) = crossbeam_channel::unbounded::<VideoControl>();
        let child = Arc::new(Mutex::new(None::<Child>));
        self.spawn_ffmpeg(cue_id, path, seek, &info, state.clone(), rx, child.clone());
        let player = VideoPlayer {
            state,
            control: tx,
            child,
            info,
            started: Instant::now(),
        };
        self.preloaded
            .insert(cue_id, (player, path.to_string(), seek));
        Ok(())
    }

    /// Beendet automatisch vorgeladene (nicht festgehaltene) Player, die
    /// nicht in `keep` stehen; liefert ihre Cue-IDs.
    pub fn retain_transient(&mut self, keep: &std::collections::HashSet<Uuid>) -> Vec<Uuid> {
        let drop_ids: Vec<Uuid> = self
            .preloaded
            .keys()
            .filter(|id| !keep.contains(id) && !self.pinned.contains(id))
            .copied()
            .collect();
        for id in &drop_ids {
            self.unload(*id);
        }
        drop_ids
    }

    /// Holt `delta` auf, ohne ffmpeg neu zu starten: die Wiedergabe-Uhr
    /// rückt vor, die nächsten Bilder kommen ohne Pause, bis die Position
    /// stimmt (für kleine Verspätungen, z. B. Timecode-Trigger ein paar
    /// Frames zu spät). `false`, wenn kein laufender Player da ist.
    pub fn nudge(&mut self, cue_id: Uuid, delta: Duration) -> bool {
        let Some(player) = self.players.get(&cue_id) else {
            return false;
        };
        let mut state = player.state.lock_safe();
        if state.paused || state.eof {
            return false;
        }
        match state.started_at.checked_sub(delta) {
            Some(at) => {
                state.started_at = at;
                true
            }
            None => false,
        }
    }

    /// Liegt das erste Bild des vorgeladenen Players bereit? `None` = nichts
    /// vorgeladen.
    pub fn preload_ready(&self, cue_id: Uuid) -> Option<bool> {
        let (player, _, _) = self.preloaded.get(&cue_id)?;
        let state = player.state.lock_safe();
        Some(state.frames_shown > 0 || state.eof || self.frames.lock_safe().contains_key(&cue_id))
    }

    /// Gibt einen vorgeladenen Player frei (ffmpeg beendet, Bild weg).
    /// Laufende Player bleiben unberührt. `true`, wenn etwas entladen wurde.
    pub fn unload(&mut self, cue_id: Uuid) -> bool {
        self.pinned.remove(&cue_id);
        let Some((player, _, _)) = self.preloaded.remove(&cue_id) else {
            return false;
        };
        Self::end_player(player);
        self.frames.lock_safe().remove(&cue_id);
        true
    }

    /// Gibt alle vorgeladenen Player frei; liefert ihre Cue-IDs.
    pub fn unload_all(&mut self) -> Vec<Uuid> {
        let ids: Vec<Uuid> = self.preloaded.keys().copied().collect();
        for id in &ids {
            self.unload(*id);
        }
        ids
    }

    /// Cue-IDs aller vorgeladenen Player.
    pub fn preloaded_ids(&self) -> Vec<Uuid> {
        self.preloaded.keys().copied().collect()
    }

    /// Ist für `cue_id` ein Player vorgeladen?
    pub fn is_preloaded(&self, cue_id: Uuid) -> bool {
        self.preloaded.contains_key(&cue_id)
    }

    /// Springt an `position`. Das letzte Bild bleibt stehen, bis das neue da ist.
    /// Beim Ziehen kommen Sprünge schneller, als ffmpeg ein erstes Bild liefert:
    /// Dann zählt nur der neueste, sonst käme nie ein Bild an.
    pub fn seek(&mut self, cue_id: Uuid, path: &str, position: Duration) -> Result<(), String> {
        let Some(player) = self.players.get(&cue_id) else {
            return self.play(cue_id, path, position).map(|_| ());
        };
        if Self::first_frame_pending(player) {
            self.pending_seeks
                .insert(cue_id, (path.to_string(), position));
        } else {
            self.restart_at(cue_id, path, position);
        }
        Ok(())
    }

    /// Führt wartende Sprünge aus, sobald ihr Vorgänger ein Bild geliefert hat.
    pub fn tick_seeks(&mut self) {
        let ready: Vec<Uuid> = self
            .pending_seeks
            .keys()
            .filter(|id| {
                self.players
                    .get(id)
                    .is_none_or(|player| !Self::first_frame_pending(player))
            })
            .copied()
            .collect();
        for cue_id in ready {
            if let Some((path, position)) = self.pending_seeks.remove(&cue_id) {
                self.restart_at(cue_id, &path, position);
            }
        }
    }

    fn first_frame_pending(player: &VideoPlayer) -> bool {
        let state = player.state.lock_safe();
        state.frames_shown == 0 && !state.eof && player.started.elapsed() < SEEK_FIRST_FRAME_TIMEOUT
    }

    /// Neuer ffmpeg-Prozess an `position`; Pause und letztes Bild bleiben.
    fn restart_at(&mut self, cue_id: Uuid, path: &str, position: Duration) {
        let Some(old) = self.players.remove(&cue_id) else {
            return;
        };
        let info = old.info;
        let mut new_state = PlayerState::new();
        if old.state.lock_safe().paused {
            new_state.paused = true;
            new_state.paused_since = Some(Instant::now());
        }
        Self::end_player(old);
        let state = Arc::new(Mutex::new(new_state));
        let (tx, rx) = crossbeam_channel::unbounded::<VideoControl>();
        let child = Arc::new(Mutex::new(None::<Child>));
        self.spawn_ffmpeg(
            cue_id,
            path,
            position,
            &info,
            state.clone(),
            rx,
            child.clone(),
        );
        self.players.insert(
            cue_id,
            VideoPlayer {
                state,
                control: tx,
                child,
                info,
                started: Instant::now(),
            },
        );
    }

    fn end_player(player: VideoPlayer) {
        let _ = player.control.send(VideoControl::Stop);
        if let Some(mut child) = player.child.lock_safe().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Startet (bzw. restartet) den ffmpeg-Prozess + Reader-Thread.
    // Viele Argumente: alles Pipe-/Thread-Plumbing, eine Params-Struct lohnt
    // für diese interne Hilfsfunktion nicht.
    #[allow(clippy::too_many_arguments)] // ffmpeg-Aufruf: Pfad, Seek, Größe, Rate, Loop – fachlich nötig
    fn spawn_ffmpeg(
        &self,
        cue_id: Uuid,
        path: &str,
        seek: Duration,
        info: &VideoInfo,
        state: Arc<Mutex<PlayerState>>,
        control: crossbeam_channel::Receiver<VideoControl>,
        child_slot: Arc<Mutex<Option<Child>>>,
    ) {
        let mut cmd = Command::new(Self::ffmpeg_binary());
        let target = decode_size(info.width, info.height, self.max_frame);
        let scale = (target != (info.width, info.height)).then_some(target);
        for arg in ffmpeg_decode_args(seek, path, hwaccel_enabled(), scale) {
            cmd.arg(arg);
        }
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::null());
        let stdout = match cmd.spawn() {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                *child_slot.lock_safe() = Some(child);
                stdout
            }
            Err(err) => {
                tracing::warn!(path, %err, "ffmpeg spawn failed");
                state.lock_safe().eof = true;
                return;
            }
        };
        let frames = self.frames.clone();
        let (w, h) = target;
        let fps = info.fps.max(1.0);
        std::thread::Builder::new()
            .name(format!("video-reader-{cue_id}"))
            .spawn(move || {
                reader_loop(
                    cue_id, stdout, w, h, fps, frames, state, control, child_slot,
                );
            })
            .expect("spawn video reader thread");
    }

    pub fn pause(&mut self, cue_id: Uuid) {
        if let Some(p) = self.players.get(&cue_id) {
            let mut s = p.state.lock_safe();
            if !s.paused {
                s.paused = true;
                s.paused_since = Some(Instant::now());
            }
        }
    }

    pub fn resume(&mut self, cue_id: Uuid) {
        if let Some(p) = self.players.get(&cue_id) {
            let mut s = p.state.lock_safe();
            if s.paused {
                if let Some(since) = s.paused_since.take() {
                    s.paused_accum += since.elapsed();
                }
                s.paused = false;
            }
        }
    }

    /// Stoppt einen Player (Kind-Prozess + Reader-Thread beenden).
    pub fn stop(&mut self, cue_id: Uuid) {
        if let Some(p) = self.players.remove(&cue_id) {
            Self::end_player(p);
        }
        self.pending_seeks.remove(&cue_id);
        self.fps.remove(&cue_id);
        self.frames.lock_safe().remove(&cue_id);
    }

    /// Springt an `position`: umgesetzt als `stop()` + `play()` (ffmpeg-Neustart
    /// mit `-ss`) – auf Engine-Ebene, damit der neue Reader-Thread sauber läuft.
    /// Medien-Position (aus den angezeigten Frames).
    pub fn position(&self, cue_id: Uuid) -> Option<Duration> {
        let fps = *self.fps.get(&cue_id)?;
        let frames = self.players.get(&cue_id)?.state.lock_safe().frames_shown;
        Some(Duration::from_secs_f64(frames as f64 / fps))
    }

    /// `true`, wenn der Reader EOF erreicht hat (Dateiende).
    pub fn is_eof(&self, cue_id: Uuid) -> bool {
        self.players
            .get(&cue_id)
            .map(|p| p.state.lock_safe().eof)
            .unwrap_or(false)
    }

    /// Pausiert?
    pub fn is_paused(&self, cue_id: Uuid) -> bool {
        self.players
            .get(&cue_id)
            .map(|p| p.state.lock_safe().paused)
            .unwrap_or(false)
    }

    /// Anzahl laufender Player.
    pub fn player_count(&self) -> usize {
        self.players.len()
    }
}

/// Liest RGBA-Frames aus der ffmpeg-Pipe und pacet sie frame-genau.
// Viele Argumente: alles Thread-/Pipe-Plumbing (siehe `spawn_ffmpeg`).
#[allow(clippy::too_many_arguments)] // Thread-Einstieg: alle geteilten Zustände fachlich nötig
fn reader_loop(
    cue_id: Uuid,
    stdout: Option<std::process::ChildStdout>,
    w: u32,
    h: u32,
    fps: f64,
    frames: FrameStore,
    state: Arc<Mutex<PlayerState>>,
    control: crossbeam_channel::Receiver<VideoControl>,
    child_slot: Arc<Mutex<Option<Child>>>,
) {
    let mut stdout = match stdout {
        Some(stdout) => stdout,
        None => {
            state.lock_safe().eof = true;
            return;
        }
    };
    let frame_bytes = (w as usize) * (h as usize) * 4;
    let mut buf = vec![0u8; frame_bytes];
    let frame_dur = Duration::from_secs_f64(1.0 / fps);

    'session: loop {
        // Control bedienen (Seek → Session neu starten, Stop → raus).
        while let Ok(cmd) = control.try_recv() {
            match cmd {
                VideoControl::Stop => {
                    kill_child(&child_slot);
                    state.lock_safe().eof = true;
                    return;
                }
                // Seek wird von der Engine als stop()+play() umgesetzt
                // (ffmpeg-Neustart mit -ss); der Reader räumt hier nur auf.
                VideoControl::Seek(_) => {
                    kill_child(&child_slot);
                    state.lock_safe().eof = true;
                    return;
                }
                VideoControl::Pause => {
                    let mut s = state.lock_safe();
                    if !s.paused {
                        s.paused = true;
                        s.paused_since = Some(Instant::now());
                    }
                }
                VideoControl::Resume => {
                    let mut s = state.lock_safe();
                    if s.paused {
                        if let Some(since) = s.paused_since.take() {
                            s.paused_accum += since.elapsed();
                        }
                        s.paused = false;
                    }
                }
            }
        }

        // Nächstes Frame lesen (blockierend).
        match stdout.read_exact(&mut buf) {
            Ok(()) => {}
            Err(_) => break, // EOF oder Prozess beendet
        }

        // Frame-genaues Pacing: virtuelle Uhr.
        {
            let s = state.lock_safe();
            if s.paused {
                let first = s.frames_shown == 0;
                drop(s);
                // Sprung im Pausenzustand: Das erste Bild zeigt die neue Stelle.
                if first {
                    let frame = VideoFrame::new(w, h, buf.clone());
                    frames.lock_safe().insert(cue_id, Arc::new(frame));
                    state.lock_safe().frames_shown = 1;
                }
                // Pausiert: Frame verwerfen? Nein – wir halten das Frame und
                // warten, bis die Pause endet (Frame bleibt stehen).
                loop {
                    while let Ok(cmd) = control.try_recv() {
                        match cmd {
                            VideoControl::Stop => {
                                kill_child(&child_slot);
                                state.lock_safe().eof = true;
                                return;
                            }
                            VideoControl::Seek(_) => {
                                kill_child(&child_slot);
                                state.lock_safe().eof = true;
                                return;
                            }
                            // (Seek → Engine: stop()+play())
                            VideoControl::Pause => {}
                            VideoControl::Resume => {
                                let mut s = state.lock_safe();
                                if s.paused {
                                    if let Some(since) = s.paused_since.take() {
                                        s.paused_accum += since.elapsed();
                                    }
                                    s.paused = false;
                                }
                                break;
                            }
                        }
                    }
                    if !state.lock_safe().paused {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                continue 'session; // Frame neu lesen (nächstes)
            }
            let target = s.started_at + s.paused_accum + frame_dur.mul_f64(s.frames_shown as f64);
            drop(s);
            let now = Instant::now();
            if target > now {
                std::thread::sleep(target - now);
            }
        }

        // Frame in den Store (einzige Allocation: RGBA→Vec).
        let frame = VideoFrame::new(w, h, buf.clone());
        frames.lock_safe().insert(cue_id, Arc::new(frame));
        let mut s = state.lock_safe();
        s.frames_shown += 1;
    }

    // EOF erreicht.
    kill_child(&child_slot);
    state.lock_safe().eof = true;
}

/// Argumente für den ffmpeg-Dekodierprozess (rawvideo/rgba auf stdout).
///
/// `hwaccel`: Hardware-Dekodierung versuchen (`-hwaccel auto` — je nach
/// Plattform VideoToolBox/NVDEC/VAAPI/DXVA, automatischer Fallback auf
/// Software). Die Frames werden für die rgba-Ausgabe automatisch vom GPU
/// heruntergeholt; das CPU-Compositing bleibt davon unberührt.
/// Dekodier-Größe: passt `(w, h)` seitenverhältnistreu in `max` – nur
/// verkleinern, nie vergrößern; gerade Maße (für Pixelformate mit Chroma-
/// Subsampling unterwegs).
pub fn decode_size(w: u32, h: u32, max: (u32, u32)) -> (u32, u32) {
    if w == 0 || h == 0 || (w <= max.0 && h <= max.1) {
        return (w, h);
    }
    let scale = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64);
    let even = |v: f64| ((v.round() as u32) / 2 * 2).max(2);
    (even(w as f64 * scale), even(h as f64 * scale))
}

/// `scale`: Ausgabe auf diese Größe verkleinern (siehe [`decode_size`]).
pub fn ffmpeg_decode_args(
    seek: Duration,
    path: &str,
    hwaccel: bool,
    scale: Option<(u32, u32)>,
) -> Vec<String> {
    let mut args = vec![
        "-nostdin".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];
    if hwaccel {
        // hwaccel als Input-Option, damit auch der Seek hw-beschleunigt ist.
        args.push("-hwaccel".to_string());
        args.push("auto".to_string());
    }
    args.extend([
        "-ss".to_string(),
        format!("{:.6}", seek.as_secs_f64()),
        "-i".to_string(),
        path.to_string(),
        "-an".to_string(),
    ]);
    if let Some((w, h)) = scale {
        args.push("-vf".to_string());
        args.push(format!("scale={w}:{h}:flags=bilinear"));
    }
    args.extend([
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        // Frames mit Original-Timing durchreichen.
        "-fps_mode".to_string(),
        "passthrough".to_string(),
        "-".to_string(),
    ]);
    args
}

/// `KUHPLAY_HWACCEL=off` schaltet die Hardware-Dekodierung ab (Default: an,
/// ffmpeg fällt bei fehlender Hardware automatisch auf Software zurück).
pub fn hwaccel_enabled() -> bool {
    std::env::var("KUHPLAY_HWACCEL")
        .map(|v| !matches!(v.as_str(), "0" | "off" | "false"))
        .unwrap_or(true)
}

/// Tötet den Kind-Prozess (falls noch laufend).
fn kill_child(child_slot: &Arc<Mutex<Option<Child>>>) {
    if let Some(mut child) = child_slot.lock_safe().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// ffprobe-Ergebnis pro Datei (Schlüssel: Pfad, gültig solange Zeitstempel
/// und Größe gleich bleiben) – beim GO fragt die Engine sonst bis zu dreimal
/// ffprobe für dieselbe Datei, das verzögert den Start spürbar.
type ProbeCache = HashMap<
    String,
    (
        (Option<std::time::SystemTime>, u64),
        Result<VideoInfo, String>,
    ),
>;

fn probe_cache() -> &'static Mutex<ProbeCache> {
    static CACHE: std::sync::OnceLock<Mutex<ProbeCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// ffprobe: Auflösung, Framerate, Dauer des ersten Video-Streams
/// (zwischengespeichert, siehe [`probe_cache`]).
pub fn probe(path: &str) -> Result<VideoInfo, String> {
    let stamp = std::fs::metadata(path)
        .map(|m| (m.modified().ok(), m.len()))
        .unwrap_or((None, 0));
    if let Some((at, result)) = probe_cache().lock_safe().get(path) {
        if *at == stamp {
            return result.clone();
        }
    }
    let result = probe_uncached(path);
    // Fehlender ffprobe ist kein Dateizustand – nicht merken.
    if !matches!(&result, Err(e) if e.starts_with("ffprobe nicht gefunden")) {
        probe_cache()
            .lock_safe()
            .insert(path.to_string(), (stamp, result.clone()));
    }
    result
}

fn probe_uncached(path: &str) -> Result<VideoInfo, String> {
    let out = Command::new(VideoBackend::ffprobe_binary())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate,duration:format=duration",
            "-of",
            "json",
            path,
        ])
        .output()
        .map_err(|e| {
            format!(
                "ffprobe nicht gefunden/ ausführbar ({}): {e} – erwartet neben der App oder im PATH (G7)",
                VideoBackend::ffprobe_binary()
            )
        })?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed for {path}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe json: {e}"))?;
    let stream = &json["streams"][0];
    let width = stream["width"].as_u64().ok_or("ffprobe: no width")? as u32;
    let height = stream["height"].as_u64().ok_or("ffprobe: no height")? as u32;
    let fps = parse_fps(
        stream["r_frame_rate"]
            .as_str()
            .ok_or("ffprobe: no r_frame_rate")?,
    );
    let duration = probed_duration(&json);
    Ok(VideoInfo {
        width,
        height,
        fps,
        duration,
    })
}

/// Dauer aus der ffprobe-Antwort: MKV führt sie nur im Container, nicht im Stream.
fn probed_duration(json: &serde_json::Value) -> Option<Duration> {
    let seconds = |value: &serde_json::Value| {
        value
            .as_str()
            .and_then(|d| d.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0)
    };
    seconds(&json["streams"][0]["duration"])
        .or_else(|| seconds(&json["format"]["duration"]))
        .map(Duration::from_secs_f64)
}

/// Parst ffprobe-FPS-Formate: `"30/1"`, `"30000/1001"`, `"25"`.
fn parse_fps(s: &str) -> f64 {
    if let Some((num, den)) = s.split_once('/') {
        let num: f64 = num.parse().unwrap_or(0.0);
        let den: f64 = den.parse().unwrap_or(1.0);
        if den > 0.0 {
            return num / den;
        }
        0.0
    } else {
        s.parse().unwrap_or(0.0)
    }
}

#[cfg(test)]
mod seek_tests {
    use super::super::frame::new_frame_store;
    use super::*;

    /// Testvideo mit laufendem Bild; `None`, wenn ffmpeg fehlt.
    fn clip(dir: &std::path::Path) -> Option<String> {
        let path = dir.join("clip.mp4");
        let status = Command::new(VideoBackend::ffmpeg_binary())
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=s=64x64:r=25:d=20")
            .args(["-c:v", "mpeg4", "-g", "5"])
            .arg(&path)
            .status()
            .ok()?;
        status
            .success()
            .then(|| path.to_string_lossy().into_owned())
    }

    fn wait_until(mut done: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn dragging_keeps_a_picture_and_ends_on_the_last_position() {
        let dir = tempfile::tempdir().unwrap();
        let Some(path) = clip(dir.path()) else {
            return;
        };
        let frames = new_frame_store();
        let mut video = VideoBackend::new(frames.clone());
        let id = Uuid::new_v4();
        video.play(id, &path, Duration::ZERO).unwrap();
        assert!(wait_until(|| frames.lock_safe().contains_key(&id)));

        // Ziehen: alle 20 ms ein Sprung. Das Bild darf nie verschwinden.
        let mut pictures = std::collections::HashSet::new();
        for i in 0..50u64 {
            video
                .seek(id, &path, Duration::from_millis(1000 + i * 300))
                .unwrap();
            video.tick_seeks();
            let frame = frames.lock_safe().get(&id).cloned();
            let frame = frame.expect("beim Spulen muss ein Bild bleiben");
            pictures.insert(frame.rgba.clone());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            pictures.len() >= 3,
            "nur {} Bilder beim Ziehen",
            pictures.len()
        );

        // Nach dem Loslassen wird auch der letzte Sprung noch ausgeführt.
        assert!(wait_until(|| {
            video.tick_seeks();
            video.pending_seeks.is_empty()
        }));
        video.stop(id);
        assert!(!frames.lock_safe().contains_key(&id));
    }

    #[test]
    fn seeking_while_paused_shows_the_new_position_and_stays_paused() {
        let dir = tempfile::tempdir().unwrap();
        let Some(path) = clip(dir.path()) else {
            return;
        };
        let frames = new_frame_store();
        let mut video = VideoBackend::new(frames.clone());
        let id = Uuid::new_v4();
        video.play(id, &path, Duration::ZERO).unwrap();
        assert!(wait_until(|| frames.lock_safe().contains_key(&id)));
        video.pause(id);
        std::thread::sleep(Duration::from_millis(100));
        let before = frames.lock_safe().get(&id).cloned().unwrap();

        video.seek(id, &path, Duration::from_secs(10)).unwrap();
        assert!(video.is_paused(id));
        assert!(wait_until(|| {
            video.tick_seeks();
            let now = frames.lock_safe().get(&id).cloned().unwrap();
            now.rgba != before.rgba
        }));
        // Nach dem Sprung darf noch ein Zwischenbild kommen (Keyframe vor
        // dem Ziel; auf langsamen CI-Runnern sichtbar). Danach muss das Bild
        // stehen: liefe das Video weiter, würde es nie ruhig.
        let current = || frames.lock_safe().get(&id).unwrap().rgba.clone();
        let mut last = current();
        assert!(
            wait_until(|| {
                video.tick_seeks();
                std::thread::sleep(Duration::from_millis(150));
                let now = current();
                let still = now == last;
                last = now;
                still
            }),
            "Bild kommt nach dem Sprung nicht zur Ruhe"
        );
        let shown = current();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(shown, current(), "Pause muss stehen bleiben");
        video.stop(id);
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    #[test]
    fn duration_falls_back_to_the_container() {
        let mkv = serde_json::json!({
            "streams": [{ "width": 1920 }],
            "format": { "duration": "116.448000" }
        });
        assert_eq!(
            probed_duration(&mkv),
            Some(Duration::from_secs_f64(116.448))
        );

        let mp4 = serde_json::json!({
            "streams": [{ "duration": "135.6" }],
            "format": { "duration": "135.65" }
        });
        assert_eq!(probed_duration(&mp4), Some(Duration::from_secs_f64(135.6)));

        let unknown = serde_json::json!({ "streams": [{}], "format": { "duration": "N/A" } });
        assert_eq!(probed_duration(&unknown), None);
    }
}

#[cfg(test)]
mod hwaccel_tests {
    use super::*;

    #[test]
    fn decode_args_contain_hwaccel_when_enabled() {
        let args = ffmpeg_decode_args(Duration::from_secs(2), "/tmp/x.mp4", true, None);
        let pos = args.iter().position(|a| a == "-hwaccel").unwrap();
        assert_eq!(args[pos + 1], "auto");
        // hwaccel ist Input-Option: vor -i stehen.
        let i_pos = args.iter().position(|a| a == "-i").unwrap();
        assert!(pos < i_pos);
        // Ausgabe bleibt rawvideo/rgba auf stdout.
        assert!(args.contains(&"rawvideo".to_string()));
        assert!(args.contains(&"rgba".to_string()));
        assert_eq!(args.last().unwrap(), "-");
    }

    #[test]
    fn decode_size_shrinks_only_and_keeps_aspect() {
        // 4K auf 1080p-Stage → 1920×1080.
        assert_eq!(decode_size(3840, 2160, (1920, 1080)), (1920, 1080));
        // Hochkant 1080×1920 passt in 1920×1080 nur verkleinert.
        assert_eq!(decode_size(1080, 1920, (1920, 1080)), (608, 1080));
        // Kleiner als die Stage: unverändert (nie vergrößern).
        assert_eq!(decode_size(1280, 720, (1920, 1080)), (1280, 720));
        // 4K-Stage: 4K bleibt 4K.
        assert_eq!(decode_size(3840, 2160, (3840, 2160)), (3840, 2160));
    }

    #[test]
    fn decode_args_scale_before_rawvideo_output() {
        let args = ffmpeg_decode_args(Duration::ZERO, "/tmp/x.mp4", true, Some((1920, 1080)));
        let vf = args.iter().position(|a| a == "-vf").unwrap();
        assert_eq!(args[vf + 1], "scale=1920:1080:flags=bilinear");
        let out = args.iter().position(|a| a == "rawvideo").unwrap();
        assert!(vf < out);
    }

    #[test]
    fn decode_args_without_hwaccel() {
        let args = ffmpeg_decode_args(Duration::ZERO, "/tmp/x.mp4", false, None);
        assert!(!args.contains(&"-hwaccel".to_string()));
        assert!(args.contains(&"-ss".to_string()));
    }
}

#[cfg(test)]
mod ffmpeg_binary_tests {
    use super::VideoBackend;

    #[test]
    fn ffprobe_binary_env_override() {
        std::env::set_var("KUHPLAY_FFPROBE", "/opt/custom/ffprobe");
        assert_eq!(VideoBackend::ffprobe_binary(), "/opt/custom/ffprobe");
        std::env::remove_var("KUHPLAY_FFPROBE");
    }

    #[test]
    fn ffmpeg_binary_env_override() {
        // Wenn KUHPLAY_FFMPEG gesetzt ist, gewinnt das.
        std::env::set_var("KUHPLAY_FFMPEG", "/opt/custom/ffmpeg");
        assert_eq!(VideoBackend::ffmpeg_binary(), "/opt/custom/ffmpeg");
        std::env::remove_var("KUHPLAY_FFMPEG");
        // Ohne env: sibling neben der exe ODER PATH-Fallback "ffmpeg".
        let b = VideoBackend::ffmpeg_binary();
        assert!(b == "ffmpeg" || b.ends_with("ffmpeg") || b.ends_with("ffmpeg.exe"));
    }
}
