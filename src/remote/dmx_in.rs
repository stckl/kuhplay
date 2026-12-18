//! DMX-Eingang: empfängt Art-Net- bzw. sACN-Pakete eines Universe auf einem
//! eigenen Thread und reicht die Kanalwerte an die App weiter (Auswertung in
//! [`crate::core::dmx_remote::DmxMapper`]).
//!
//! Der Socket wird mit SO_REUSEADDR/SO_REUSEPORT gebunden: Läuft auf demselben
//! Rechner noch andere Licht-Software (z. B. grandMA3 onPC), bekommen beide
//! die Pakete. Bei sACN tritt der Thread der Multicast-Gruppe des Universe
//! bei (Unicast an den Rechner kommt ebenfalls an).

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

use crate::core::dmx_remote::{parse_artnet, parse_sacn, sacn_multicast, DmxProtocol};

/// Kanalwerte eines Universe (Kanal 1 = Index 0).
#[derive(Debug, Clone)]
pub struct DmxFrame {
    /// Absender (Anzeige im Monitor).
    pub source: SocketAddr,
    /// DMX-Werte (bis zu 512).
    pub data: Vec<u8>,
}

/// Laufender Empfänger. Drop beendet den Thread.
pub struct DmxInput {
    /// Protokoll, auf das gehört wird.
    pub protocol: DmxProtocol,
    /// Universe, auf das gehört wird.
    pub universe: u16,
    frames: mpsc::Receiver<DmxFrame>,
    stop: Arc<AtomicBool>,
}

impl DmxInput {
    /// Startet den Empfang. `on_frame` läuft auf dem Empfangs-Thread, wenn
    /// sich Werte geändert haben (z. B. ein Repaint der App anfordern).
    pub fn start(
        protocol: DmxProtocol,
        universe: u16,
        on_frame: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let socket = bind(protocol, universe)
            .map_err(|e| format!("{} port {}: {e}", protocol.label(), protocol.port()))?;
        let (tx, frames) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        std::thread::Builder::new()
            .name("kuhplay-dmx-in".to_string())
            .spawn(move || receive_loop(socket, protocol, universe, tx, stop_thread, on_frame))
            .map_err(|e| e.to_string())?;
        tracing::info!(
            protocol = protocol.label(),
            universe,
            "dmx-eingang gestartet"
        );
        Ok(Self {
            protocol,
            universe,
            frames,
            stop,
        })
    }

    /// Alle geänderten Universe-Stände seit dem letzten Aufruf – der Reihe
    /// nach, damit kurze Tastendrücke zwischen zwei Frames nicht verloren gehen.
    pub fn drain(&self) -> Vec<DmxFrame> {
        self.frames.try_iter().collect()
    }
}

impl Drop for DmxInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn bind(protocol: DmxProtocol, universe: u16) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    let addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, protocol.port());
    socket.bind(&addr.into())?;
    let socket: UdpSocket = socket.into();
    if protocol == DmxProtocol::Sacn {
        // Auf allen Schnittstellen beitreten geht mit std nur über die
        // Standard-Route; das reicht für ein dediziertes Licht-Netz.
        if let Err(e) = socket.join_multicast_v4(&sacn_multicast(universe), &Ipv4Addr::UNSPECIFIED)
        {
            tracing::warn!(%e, universe, "sACN-Multicast-Beitritt fehlgeschlagen (Unicast geht weiter)");
        }
    }
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    Ok(socket)
}

fn receive_loop(
    socket: UdpSocket,
    protocol: DmxProtocol,
    universe: u16,
    tx: mpsc::Sender<DmxFrame>,
    stop: Arc<AtomicBool>,
    on_frame: impl Fn(),
) {
    let mut buf = [0u8; 1500];
    let mut last: Vec<u8> = Vec::new();
    // sACN: höchste Priorität gewinnt (Backup-Pult mit niedrigerer Priorität).
    let mut best_priority: Option<(u8, Instant)> = None;
    while !stop.load(Ordering::Relaxed) {
        let (len, source) = match socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => {
                tracing::warn!(%e, "dmx recv fehlgeschlagen");
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        let packet = &buf[..len];
        let data = match protocol {
            DmxProtocol::ArtNet => parse_artnet(packet)
                .filter(|(u, _)| *u == universe)
                .map(|(_, d)| d),
            DmxProtocol::Sacn => match parse_sacn(packet) {
                Some((u, priority, d)) if u == universe => {
                    let now = Instant::now();
                    // Eine Quelle mit höherer Priorität gilt 2,5 s (E1.31-Timeout).
                    let current = best_priority.filter(|(_, seen)| {
                        now.duration_since(*seen) < Duration::from_millis(2500)
                    });
                    match current {
                        Some((best, _)) if priority < best => None,
                        _ => {
                            best_priority = Some((priority, now));
                            Some(d)
                        }
                    }
                }
                _ => None,
            },
        };
        let Some(data) = data else { continue };
        // Nur Änderungen weiterreichen: Ein Pult sendet ~44 Pakete/s, auch
        // wenn sich nichts tut – die stauten sich sonst, solange die App
        // nicht zeichnet (minimiert).
        if data == last.as_slice() {
            continue;
        }
        last = data.to_vec();
        if tx
            .send(DmxFrame {
                source,
                data: last.clone(),
            })
            .is_err()
        {
            return; // App hat den Empfänger verworfen
        }
        on_frame();
    }
}
