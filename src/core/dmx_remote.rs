//! DMX-Fernsteuerung (Art-Net / sACN-Eingang): ein Lichtpult steuert den
//! Ablauf – GO, Panic, Pause, Reset, Playhead, Sprung-Zähler und ein GO je
//! Zeile der Cue-Liste.
//!
//! KuhPlay belegt ab der Startadresse einen festen Kanalblock („Fixture"):
//!
//! | Offset | Funktion |
//! |---|---|
//! | 1 | GO |
//! | 2 | Panic (2× = harter Stopp, wie Esc) |
//! | 3 | Hard Stop (sofort) |
//! | 4 | Pause All |
//! | 5 | Resume All |
//! | 6 | Reset All |
//! | 7 | Playhead zurück (vorherige Zeile) |
//! | 8 | Playhead vor (nächste Zeile) |
//! | 9 | Sprung-Zähler zurücksetzen (alle) |
//! | 10–11 | Playhead auf Zeile N (16 Bit, 0 = nichts) |
//! | 12–16 | reserviert |
//! | 17… | GO Zeile 1, 2, 3 … (eine Taste je Zeile) |
//!
//! Tasten lösen beim Überschreiten von 50 % aus (Flash-Taste am Pult) und
//! brauchen danach einen Wert unter 25 %, bevor sie wieder auslösen. Das erste
//! empfangene Paket löst nichts aus – ein Pult, das mit hochgezogenen Fadern
//! ins Netz kommt, startet so nicht die halbe Show.

use serde::{Deserialize, Serialize};

use crate::core::light::{ARTNET_PORT, DMX_CHANNELS, SACN_PORT};

/// Kanäle vor den Zeilen-Tasten.
pub const DMX_CONTROL_CHANNELS: u16 = 16;
/// Ab diesem Wert gilt eine Taste als gedrückt.
const PRESS: u8 = 128;
/// Unter diesem Wert ist eine Taste wieder losgelassen (Hysterese).
const RELEASE: u8 = 64;

/// Eingangs-Protokoll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DmxProtocol {
    /// sACN (E1.31), UDP 5568, Multicast je Universe.
    #[default]
    Sacn,
    /// Art-Net, UDP 6454 (Broadcast/Unicast).
    ArtNet,
}

impl DmxProtocol {
    /// Alle Protokolle (für die UI).
    pub const ALL: [DmxProtocol; 2] = [DmxProtocol::Sacn, DmxProtocol::ArtNet];

    /// Anzeige-Label.
    pub fn label(self) -> &'static str {
        match self {
            DmxProtocol::Sacn => "sACN",
            DmxProtocol::ArtNet => "Art-Net",
        }
    }

    /// UDP-Port des Protokolls.
    pub fn port(self) -> u16 {
        match self {
            DmxProtocol::Sacn => SACN_PORT,
            DmxProtocol::ArtNet => ARTNET_PORT,
        }
    }

    /// Gültiger Universe-Bereich (Art-Net Port-Address 0–32767, sACN 1–63999).
    pub fn universe_range(self) -> std::ops::RangeInclusive<u16> {
        match self {
            DmxProtocol::Sacn => 1..=63999,
            DmxProtocol::ArtNet => 0..=0x7FFF,
        }
    }
}

/// Einstellungen der DMX-Fernsteuerung (mit der Show gespeichert).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmxRemoteConfig {
    /// Eingang aktiv.
    #[serde(default)]
    pub enabled: bool,
    /// Protokoll.
    #[serde(default)]
    pub protocol: DmxProtocol,
    /// Universe (Art-Net Port-Address bzw. sACN-Universe, wie bei Light-Cues).
    #[serde(default = "default_universe")]
    pub universe: u16,
    /// Startadresse (1–512).
    #[serde(default = "default_address")]
    pub address: u16,
    /// Anzahl der Zeilen-Tasten (GO Zeile 1…N).
    #[serde(default = "default_rows")]
    pub rows: u16,
}

fn default_universe() -> u16 {
    1
}
fn default_address() -> u16 {
    1
}
fn default_rows() -> u16 {
    64
}

impl Default for DmxRemoteConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: DmxProtocol::default(),
            universe: default_universe(),
            address: default_address(),
            rows: default_rows(),
        }
    }
}

impl DmxRemoteConfig {
    /// Belegte Kanäle (Steuerblock + Zeilen), höchstens bis zum Ende des Universe.
    pub fn footprint(&self) -> u16 {
        let wanted = DMX_CONTROL_CHANNELS + self.rows;
        let room = (DMX_CHANNELS as u16 + 1).saturating_sub(self.address.max(1));
        wanted.min(room)
    }

    /// Zeilen-Tasten, die tatsächlich ins Universe passen.
    pub fn usable_rows(&self) -> u16 {
        self.footprint().saturating_sub(DMX_CONTROL_CHANNELS)
    }

    /// Werte auf gültige Bereiche bringen.
    pub fn sanitize(&mut self) {
        let range = self.protocol.universe_range();
        self.universe = self.universe.clamp(*range.start(), *range.end());
        self.address = self.address.clamp(1, DMX_CHANNELS as u16);
        self.rows = self.rows.min(DMX_CHANNELS as u16);
    }
}

/// Was ein DMX-Paket auslöst.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmxAction {
    /// GO.
    Go,
    /// Panic (zweites Panic während des Ausblendens = harter Stopp).
    Panic,
    /// Sofort hart stoppen.
    HardStop,
    /// Pause All.
    PauseAll,
    /// Resume All.
    ResumeAll,
    /// Reset All.
    ResetAll,
    /// Playhead eine Zeile zurück.
    PlayheadPrev,
    /// Playhead eine Zeile vor.
    PlayheadNext,
    /// Alle Sprung-Zähler auf 0.
    ResetCounters,
    /// Playhead auf Zeile (0-basiert).
    SetPlayheadRow(usize),
    /// Zeile (0-basiert) spielen, die Liste läuft ab dort weiter.
    GoRow(usize),
}

/// Kanal-Offset → Tasten-Aktion des Steuerblocks.
const BUTTONS: [(usize, DmxAction); 9] = [
    (0, DmxAction::Go),
    (1, DmxAction::Panic),
    (2, DmxAction::HardStop),
    (3, DmxAction::PauseAll),
    (4, DmxAction::ResumeAll),
    (5, DmxAction::ResetAll),
    (6, DmxAction::PlayheadPrev),
    (7, DmxAction::PlayheadNext),
    (8, DmxAction::ResetCounters),
];

/// Wandelt DMX-Werte in Aktionen (Flanken-Erkennung mit Hysterese).
#[derive(Debug, Default)]
pub struct DmxMapper {
    /// Zuletzt verarbeitete Konfiguration (Änderung → neu einlernen).
    config: Option<DmxRemoteConfig>,
    /// Tastenzustand je Kanal des Footprints.
    pressed: Vec<bool>,
    /// Letzter Wert des 16-Bit-Playhead-Kanals.
    playhead_row: u16,
    /// Letzte Werte des Footprints (für den Monitor).
    values: Vec<u8>,
}

impl DmxMapper {
    /// Werte des Footprints aus dem letzten Paket (Monitor in den Settings).
    pub fn values(&self) -> &[u8] {
        &self.values
    }

    /// Ein Universe-Paket verarbeiten. `dmx` = Kanäle ab Kanal 1.
    pub fn feed(&mut self, config: &DmxRemoteConfig, dmx: &[u8]) -> Vec<DmxAction> {
        let start = usize::from(config.address.max(1)) - 1;
        let len = usize::from(config.footprint());
        let values: Vec<u8> = (start..start + len)
            .map(|i| dmx.get(i).copied().unwrap_or(0))
            .collect();
        let row16 = |v: &[u8]| -> u16 {
            u16::from_be_bytes([
                v.get(9).copied().unwrap_or(0),
                v.get(10).copied().unwrap_or(0),
            ])
        };
        // Erstes Paket bzw. neue Konfiguration: Zustand übernehmen, nichts auslösen.
        if self.config.as_ref() != Some(config) {
            self.config = Some(config.clone());
            self.pressed = values.iter().map(|&v| v >= PRESS).collect();
            self.playhead_row = row16(&values);
            self.values = values;
            return Vec::new();
        }
        let mut actions = Vec::new();
        for (offset, action) in BUTTONS {
            if let Some(&value) = values.get(offset) {
                if edge(offset, value, &mut self.pressed) {
                    actions.push(action);
                }
            }
        }
        let row = row16(&values);
        if row != self.playhead_row {
            self.playhead_row = row;
            if row > 0 {
                actions.push(DmxAction::SetPlayheadRow(usize::from(row) - 1));
            }
        }
        let first_row = usize::from(DMX_CONTROL_CHANNELS);
        for (index, &value) in values.iter().enumerate().skip(first_row) {
            if edge(index, value, &mut self.pressed) {
                actions.push(DmxAction::GoRow(index - first_row));
            }
        }
        self.values = values;
        actions
    }
}

/// Flanke einer Taste: `true` beim Drücken (über 50 %), losgelassen erst
/// unter 25 % (Hysterese gegen Flattern).
fn edge(index: usize, value: u8, pressed: &mut [bool]) -> bool {
    let was = pressed[index];
    if !was && value >= PRESS {
        pressed[index] = true;
        return true;
    }
    if was && value < RELEASE {
        pressed[index] = false;
    }
    false
}

/// Liest ein Art-Net-ArtDmx-Paket: (Port-Address, DMX-Daten).
pub fn parse_artnet(packet: &[u8]) -> Option<(u16, &[u8])> {
    if packet.len() < 18 || &packet[..8] != b"Art-Net\0" {
        return None;
    }
    // OpCode little endian: 0x5000 = ArtDmx.
    if u16::from_le_bytes([packet[8], packet[9]]) != 0x5000 {
        return None;
    }
    let universe = u16::from_le_bytes([packet[14], packet[15]]) & 0x7FFF;
    let len = usize::from(u16::from_be_bytes([packet[16], packet[17]]));
    let data = packet.get(18..18 + len.min(DMX_CHANNELS))?;
    Some((universe, data))
}

/// Liest ein sACN-(E1.31-)Datenpaket: (Universe, Priorität, DMX-Daten).
/// Preview-Daten, Stream-Ende und andere Startcodes als 0 werden verworfen.
pub fn parse_sacn(packet: &[u8]) -> Option<(u16, u8, &[u8])> {
    const ACN_ID: &[u8; 12] = b"ASC-E1.17\0\0\0";
    if packet.len() < 126 || &packet[4..16] != ACN_ID {
        return None;
    }
    // Root-Vector 4 = E1.31-Daten, Framing-Vector 2 = DMP.
    if u32::from_be_bytes([packet[18], packet[19], packet[20], packet[21]]) != 4
        || u32::from_be_bytes([packet[40], packet[41], packet[42], packet[43]]) != 2
        || packet[117] != 0x02
    {
        return None;
    }
    let options = packet[112];
    // 0x80 = Preview-Daten (nur Visualizer), 0x40 = Stream beendet.
    if options & 0xC0 != 0 {
        return None;
    }
    let priority = packet[108];
    let universe = u16::from_be_bytes([packet[113], packet[114]]);
    let count = usize::from(u16::from_be_bytes([packet[123], packet[124]]));
    if count == 0 || packet[125] != 0 {
        return None; // kein DMX-Startcode
    }
    let data = packet.get(126..126 + (count - 1).min(DMX_CHANNELS))?;
    Some((universe, priority, data))
}

/// Multicast-Gruppe eines sACN-Universe (239.255.hi.lo).
pub fn sacn_multicast(universe: u16) -> std::net::Ipv4Addr {
    let [hi, lo] = universe.to_be_bytes();
    std::net::Ipv4Addr::new(239, 255, hi, lo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::light::{artnet_packet, sacn_packet};

    fn config() -> DmxRemoteConfig {
        DmxRemoteConfig {
            enabled: true,
            address: 101,
            rows: 8,
            ..Default::default()
        }
    }

    /// Universe mit Werten `(Kanal 1-basiert, Wert)`.
    fn universe(values: &[(usize, u8)]) -> [u8; DMX_CHANNELS] {
        let mut dmx = [0u8; DMX_CHANNELS];
        for &(ch, v) in values {
            dmx[ch - 1] = v;
        }
        dmx
    }

    #[test]
    fn first_packet_triggers_nothing() {
        let mut mapper = DmxMapper::default();
        let cfg = config();
        assert!(mapper.feed(&cfg, &universe(&[(101, 255)])).is_empty());
        // Taste bleibt oben: auch danach kein GO.
        assert!(mapper.feed(&cfg, &universe(&[(101, 255)])).is_empty());
    }

    #[test]
    fn buttons_fire_once_per_press_with_hysteresis() {
        let mut mapper = DmxMapper::default();
        let cfg = config();
        mapper.feed(&cfg, &universe(&[]));
        assert_eq!(
            mapper.feed(&cfg, &universe(&[(101, 200)])),
            vec![DmxAction::Go]
        );
        assert!(mapper.feed(&cfg, &universe(&[(101, 255)])).is_empty());
        // 100 liegt zwischen den Schwellen: noch nicht losgelassen.
        assert!(mapper.feed(&cfg, &universe(&[(101, 100)])).is_empty());
        assert!(mapper.feed(&cfg, &universe(&[(101, 200)])).is_empty());
        mapper.feed(&cfg, &universe(&[(101, 0)]));
        assert_eq!(
            mapper.feed(&cfg, &universe(&[(101, 255)])),
            vec![DmxAction::Go]
        );
    }

    #[test]
    fn control_block_and_row_buttons_map_to_actions() {
        let mut mapper = DmxMapper::default();
        let cfg = config();
        mapper.feed(&cfg, &universe(&[]));
        let all = universe(&[
            (102, 255), // Panic
            (109, 255), // Reset Counters
            (117, 255), // Zeile 1
            (120, 255), // Zeile 4
        ]);
        assert_eq!(
            mapper.feed(&cfg, &all),
            vec![
                DmxAction::Panic,
                DmxAction::ResetCounters,
                DmxAction::GoRow(0),
                DmxAction::GoRow(3)
            ]
        );
    }

    #[test]
    fn playhead_row_channel_is_16_bit_and_fires_on_change() {
        let mut mapper = DmxMapper::default();
        let cfg = config();
        mapper.feed(&cfg, &universe(&[]));
        assert_eq!(
            mapper.feed(&cfg, &universe(&[(110, 1), (111, 2)])),
            vec![DmxAction::SetPlayheadRow(257)]
        );
        assert!(mapper
            .feed(&cfg, &universe(&[(110, 1), (111, 2)]))
            .is_empty());
        assert!(mapper.feed(&cfg, &universe(&[])).is_empty(), "0 = nichts");
    }

    #[test]
    fn footprint_is_cut_at_universe_end() {
        let cfg = DmxRemoteConfig {
            address: 500,
            rows: 64,
            ..Default::default()
        };
        assert_eq!(cfg.footprint(), 13);
        assert_eq!(cfg.usable_rows(), 0);
    }

    #[test]
    fn parses_own_artnet_and_sacn_packets() {
        let mut state = [0u8; DMX_CHANNELS];
        state[0] = 7;
        state[511] = 9;
        let art = artnet_packet(0x0102, &state, 0);
        let (u, data) = parse_artnet(&art).unwrap();
        assert_eq!(u, 0x0102);
        assert_eq!((data[0], data[511]), (7, 9));
        let sacn = sacn_packet(5, &state, 0, &[0u8; 16], "test");
        let (u, prio, data) = parse_sacn(&sacn).unwrap();
        assert_eq!(u, 5);
        assert_eq!(prio, 100);
        assert_eq!((data[0], data[511]), (7, 9));
        assert!(parse_artnet(&sacn).is_none());
        assert!(parse_sacn(&art).is_none());
        assert_eq!(sacn_multicast(0x0102).octets(), [239, 255, 1, 2]);
    }
}
