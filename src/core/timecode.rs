//! SMPTE-Timecode (`HH:MM:SS:FF`) als reiner Werttyp.
//!
//! Grundlage für **Timecode-Chasing** (LTC/MTC): Cues koppeln sich an eine
//! externe Clock; bei Timecode-Sprüngen (vor-/rückwärts) springt das Medium
//! exakt auf die対応ende Millisekunde. Reine Mathematik, keine I/O –
//! daher vollständig unit-testbar.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Bildrate des Timecodes – alle Raten, die LTC und MTC transportieren.
///
/// „Nominal" ist die Zählbasis der Anzeige (Frames pro Timecode-Sekunde),
/// „Rate" die echte Bildrate: 29,97 zählt bis 29 wie 30 fps, läuft aber
/// 0,1 % langsamer. Drop-Frame (DF) überspringt zu Beginn jeder Minute die
/// Frame-Nummern 00 und 01 (außer jede zehnte Minute), damit die Anzeige mit
/// der Uhr Schritt hält.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Fps {
    /// 23,976 fps (24000/1001, Film auf NTSC-Video).
    Fps23_976,
    /// 24 fps (Film).
    Fps24,
    /// 25 fps (PAL) – Standard.
    #[default]
    Fps25,
    /// 29,97 fps Non-Drop (30000/1001).
    Fps29_97,
    /// 29,97 fps Drop-Frame (NTSC-Broadcast).
    Fps29_97Df,
    /// 30 fps (Non-Drop).
    Fps30,
    /// 30 fps Drop-Frame (selten, der Vollständigkeit halber).
    Fps30Df,
}

impl Fps {
    /// Alle unterstützten Bildraten (UI-Auswahl).
    pub const ALL: [Fps; 7] = [
        Fps::Fps23_976,
        Fps::Fps24,
        Fps::Fps25,
        Fps::Fps29_97,
        Fps::Fps29_97Df,
        Fps::Fps30,
        Fps::Fps30Df,
    ];

    /// Aus einer ganzen fps-Zahl (24/25/30, sonst Default 25).
    pub fn from_fps(fps: u64) -> Self {
        match fps {
            24 => Fps::Fps24,
            30 => Fps::Fps30,
            _ => Fps::Fps25,
        }
    }

    /// Aus einem Text wie „25", „23.976", „29,97", „29.97df", „30 DF".
    pub fn parse(text: &str) -> Option<Self> {
        let t = text
            .trim()
            .to_lowercase()
            .replace(',', ".")
            .replace(' ', "");
        let (num, drop) = match t.strip_suffix("df").or_else(|| t.strip_suffix("drop")) {
            Some(n) => (n.trim_end_matches("fps"), true),
            None => (t.trim_end_matches("fps").trim_end_matches("ndf"), false),
        };
        let rate: f64 = num.parse().ok()?;
        Some(Self::from_rate(rate, drop))
    }

    /// Nächstliegende Bildrate zu `rate` (echte fps) mit/ohne Drop-Frame.
    pub fn from_rate(rate: f64, drop: bool) -> Self {
        let candidates: &[Fps] = if drop {
            &[Fps::Fps29_97Df, Fps::Fps30Df]
        } else {
            &[
                Fps::Fps23_976,
                Fps::Fps24,
                Fps::Fps25,
                Fps::Fps29_97,
                Fps::Fps30,
            ]
        };
        candidates
            .iter()
            .copied()
            .min_by(|a, b| (a.rate() - rate).abs().total_cmp(&(b.rate() - rate).abs()))
            .unwrap_or_default()
    }

    /// Zählbasis der Anzeige (Frames pro Timecode-Sekunde: 24, 25 oder 30).
    pub fn frames_per_second(self) -> u64 {
        match self {
            Fps::Fps23_976 | Fps::Fps24 => 24,
            Fps::Fps25 => 25,
            Fps::Fps29_97 | Fps::Fps29_97Df | Fps::Fps30 | Fps::Fps30Df => 30,
        }
    }

    /// Echte Bildrate als Bruch (Zähler, Nenner).
    pub fn ratio(self) -> (u64, u64) {
        match self {
            Fps::Fps23_976 => (24_000, 1001),
            Fps::Fps24 => (24, 1),
            Fps::Fps25 => (25, 1),
            Fps::Fps29_97 | Fps::Fps29_97Df => (30_000, 1001),
            Fps::Fps30 | Fps::Fps30Df => (30, 1),
        }
    }

    /// Echte Bildrate (Frames pro Sekunde).
    pub fn rate(self) -> f64 {
        let (num, den) = self.ratio();
        num as f64 / den as f64
    }

    /// Drop-Frame-Zählung?
    pub fn is_drop(self) -> bool {
        matches!(self, Fps::Fps29_97Df | Fps::Fps30Df)
    }

    /// Dauer eines Frames (echte Zeit).
    pub fn frame_duration(self) -> Duration {
        let (num, den) = self.ratio();
        Duration::from_nanos((den * 1_000_000_000 + num / 2) / num)
    }

    /// Label für die Auswahl.
    pub fn label(self) -> &'static str {
        match self {
            Fps::Fps23_976 => "23.976 fps",
            Fps::Fps24 => "24 fps",
            Fps::Fps25 => "25 fps",
            Fps::Fps29_97 => "29.97 fps",
            Fps::Fps29_97Df => "29.97 DF",
            Fps::Fps30 => "30 fps",
            Fps::Fps30Df => "30 DF",
        }
    }

    /// Übersprungene Frame-Nummern je Minute (Drop-Frame), sonst 0.
    fn dropped(self) -> u64 {
        if self.is_drop() {
            2
        } else {
            0
        }
    }
}

/// Ein Timecode-Zeitpunkt: fortlaufende Frames seit 00:00:00:00 bei der
/// gegebenen [`Fps`] (bei Drop-Frame die echte Frame-Anzahl, nicht die Anzeige).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Timecode {
    /// Gesamtzahl der Frames.
    pub frames: u64,
    /// Bildrate.
    pub fps: Fps,
}

impl Timecode {
    /// Aus der Anzeige Stunden/Minuten/Sekunden/Frames. Bei Drop-Frame
    /// werden übersprungene Nummern (Minute ohne Zehner, Frame 00/01) auf die
    /// nächste gültige gesetzt.
    pub fn from_hmsf(hours: u64, minutes: u64, seconds: u64, frames: u64, fps: Fps) -> Self {
        let nominal = fps.frames_per_second();
        let drop = fps.dropped();
        let mut f = frames;
        if drop > 0 && seconds == 0 && !minutes.is_multiple_of(10) && f < drop {
            f = drop;
        }
        let total_minutes = hours * 60 + minutes;
        let skipped = drop * (total_minutes - total_minutes / 10);
        Self {
            frames: ((hours * 3600 + minutes * 60 + seconds) * nominal + f).saturating_sub(skipped),
            fps,
        }
    }

    /// Anzeige als (Stunden, Minuten, Sekunden, Frames). Stunden laufen über 24
    /// hinaus weiter (LTC/MTC rechnen selbst modulo 24).
    pub fn to_hmsf(self) -> (u64, u64, u64, u64) {
        let nominal = self.fps.frames_per_second();
        let drop = self.fps.dropped();
        let mut n = self.frames;
        if drop > 0 {
            let per_minute = 60 * nominal - drop;
            let per_ten = 10 * per_minute + drop;
            let tens = n / per_ten;
            let rest = n % per_ten;
            n += 9 * drop * tens;
            if rest > drop {
                n += drop * ((rest - drop) / per_minute);
            }
        }
        let f = n % nominal;
        let total_s = n / nominal;
        (total_s / 3600, total_s / 60 % 60, total_s % 60, f)
    }

    /// Parst `HH:MM:SS:FF` (auch `MM:SS:FF`; Trenner vor den Frames auch `;`
    /// oder `.`). Bei Drop-Frame sind übersprungene Nummern ungültig.
    pub fn parse_hmsf(text: &str, fps: Fps) -> Option<Self> {
        let parts: Vec<&str> = text.trim().split([':', ';', '.']).collect();
        let nums: Option<Vec<u64>> = parts.iter().map(|p| p.trim().parse::<u64>().ok()).collect();
        let nums = nums?;
        let (h, m, s, f) = match nums.as_slice() {
            [h, m, s, f] => (*h, *m, *s, *f),
            [m, s, f] => (0, *m, *s, *f),
            _ => return None,
        };
        if m > 59 || s > 59 || f >= fps.frames_per_second() {
            return None;
        }
        if fps.is_drop() && s == 0 && !m.is_multiple_of(10) && f < fps.dropped() {
            return None;
        }
        Some(Self::from_hmsf(h, m, s, f, fps))
    }

    /// Aus einer echten Zeit (rundet auf den nächsten Frame).
    pub fn from_duration(d: Duration, fps: Fps) -> Self {
        let (num, den) = fps.ratio();
        let frames = (d.as_nanos() * u128::from(num) + u128::from(den) * 500_000_000)
            / (u128::from(den) * 1_000_000_000);
        Self {
            frames: frames as u64,
            fps,
        }
    }

    /// Echte Zeit seit 00:00:00:00 (exakt: Frames × Nenner / Zähler).
    pub fn to_duration(self) -> Duration {
        let (num, den) = self.fps.ratio();
        Duration::from_nanos(
            (u128::from(self.frames) * u128::from(den) * 1_000_000_000 / u128::from(num)) as u64,
        )
    }

    /// Gleiche Anzeige in einer anderen Bildrate (Frames werden auf die neue
    /// Zählbasis begrenzt).
    pub fn with_fps(self, fps: Fps) -> Self {
        if self.fps == fps {
            return self;
        }
        let (h, m, s, f) = self.to_hmsf();
        Self::from_hmsf(h, m, s, f.min(fps.frames_per_second() - 1), fps)
    }

    /// Anzeige als Sekunden (HH:MM:SS + FF/Zählbasis) – für Vergleiche über
    /// Bildraten hinweg („Trigger erreicht"), nicht für echte Zeit.
    pub fn label_seconds(self) -> f64 {
        let (h, m, s, f) = self.to_hmsf();
        (h * 3600 + m * 60 + s) as f64 + f as f64 / self.fps.frames_per_second() as f64
    }

    /// Hat dieser Timecode die Anzeige `trigger` erreicht (auch bei
    /// unterschiedlichen Bildraten, exakt über die Anzeige verglichen)?
    pub fn reached(self, trigger: Timecode) -> bool {
        let (h, m, s, f) = self.to_hmsf();
        let (th, tm, ts, tf) = trigger.to_hmsf();
        let (n, tn) = (
            self.fps.frames_per_second(),
            trigger.fps.frames_per_second(),
        );
        ((h * 3600 + m * 60 + s) * n + f) * tn >= ((th * 3600 + tm * 60 + ts) * tn + tf) * n
    }

    /// Addiert Frames.
    pub fn add_frames(self, n: u64) -> Self {
        Self {
            frames: self.frames + n,
            ..self
        }
    }

    /// Subtrahiert Frames (saturierend).
    pub fn sub_frames(self, n: u64) -> Self {
        Self {
            frames: self.frames.saturating_sub(n),
            ..self
        }
    }

    /// Differenz `self - other` (nur bei gleicher Bildrate und positivem Ergebnis).
    pub fn checked_sub(self, other: Timecode) -> Option<Timecode> {
        if self.fps == other.fps && self.frames >= other.frames {
            Some(Timecode {
                frames: self.frames - other.frames,
                fps: self.fps,
            })
        } else {
            None
        }
    }
}

impl fmt::Display for Timecode {
    /// Format: `HH:MM:SS:FF`, bei Drop-Frame `HH:MM:SS;FF`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (h, m, s, fr) = self.to_hmsf();
        let sep = if self.fps.is_drop() { ';' } else { ':' };
        write!(f, "{h:02}:{m:02}:{s:02}{sep}{fr:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmsf_and_display() {
        let tc = Timecode::from_hmsf(1, 2, 3, 12, Fps::Fps25);
        assert_eq!(tc.to_string(), "01:02:03:12");
        assert_eq!(tc.frames, ((3600 + 2 * 60 + 3) * 25) + 12);
    }

    #[test]
    fn duration_roundtrip_is_frame_exact() {
        let tc = Timecode::from_hmsf(0, 0, 10, 0, Fps::Fps25);
        assert_eq!(tc.to_duration(), Duration::from_secs(10));
        assert_eq!(
            Timecode::from_duration(Duration::from_secs(10), Fps::Fps25),
            tc
        );
    }

    #[test]
    fn frame_duration_matches_fps() {
        assert_eq!(Fps::Fps25.frame_duration(), Duration::from_millis(40));
        assert_eq!(
            Fps::Fps24.frame_duration(),
            Duration::from_secs_f64(1.0 / 24.0)
        );
    }

    #[test]
    fn frame_arithmetic() {
        let tc = Timecode::from_hmsf(0, 0, 0, 10, Fps::Fps25);
        assert_eq!(tc.add_frames(15).to_string(), "00:00:01:00");
        assert_eq!(tc.add_frames(15).sub_frames(25).frames, 0);
        assert_eq!(tc.sub_frames(100).frames, 0, "saturating");
    }

    #[test]
    fn drop_frame_skips_00_and_01_except_every_tenth_minute() {
        let fps = Fps::Fps29_97Df;
        let before = Timecode::from_hmsf(0, 0, 59, 29, fps);
        assert_eq!(before.add_frames(1).to_string(), "00:01:00;02");
        let ten = Timecode::from_hmsf(0, 9, 59, 29, fps);
        assert_eq!(ten.add_frames(1).to_string(), "00:10:00;00");
        // Eine Stunde DF = 107892 Frames = 3599,9964 s echte Zeit.
        let hour = Timecode::from_hmsf(1, 0, 0, 0, fps);
        assert_eq!(hour.frames, 107_892);
        assert_eq!(hour.to_string(), "01:00:00;00");
        assert!((hour.to_duration().as_secs_f64() - 3599.9964).abs() < 0.001);
        assert!(
            Timecode::parse_hmsf("00:01:00;00", fps).is_none(),
            "gibt es nicht"
        );
        assert_eq!(
            Timecode::parse_hmsf("00:01:00;02", fps),
            Some(before.add_frames(1))
        );
    }

    #[test]
    fn every_frame_roundtrips_through_its_label() {
        for fps in Fps::ALL {
            for frames in (0..200_000).step_by(7) {
                let tc = Timecode { frames, fps };
                let (h, m, s, f) = tc.to_hmsf();
                assert_eq!(Timecode::from_hmsf(h, m, s, f, fps), tc, "{fps:?} {tc}");
                assert_eq!(
                    Timecode::parse_hmsf(&tc.to_string(), fps),
                    Some(tc),
                    "{fps:?}"
                );
            }
        }
    }

    #[test]
    fn real_time_of_fractional_rates() {
        // 29,97 Non-Drop: Anzeige 01:00:00:00 = 108000 Frames = 3603,6 s.
        let ndf = Timecode::from_hmsf(1, 0, 0, 0, Fps::Fps29_97);
        assert!((ndf.to_duration().as_secs_f64() - 3603.6).abs() < 1e-6);
        let film = Timecode::from_hmsf(0, 0, 10, 0, Fps::Fps23_976);
        assert!((film.to_duration().as_secs_f64() - 10.01).abs() < 1e-6);
        assert_eq!(
            Timecode::from_duration(film.to_duration(), Fps::Fps23_976),
            film
        );
        assert_eq!(
            Fps::Fps29_97.frame_duration(),
            Duration::from_nanos(33_366_667)
        );
    }

    #[test]
    fn reached_compares_labels_across_rates() {
        let trigger = Timecode::from_hmsf(1, 0, 0, 0, Fps::Fps25);
        let ndf = Timecode::from_hmsf(0, 59, 59, 29, Fps::Fps29_97);
        assert!(!ndf.reached(trigger));
        assert!(ndf.add_frames(1).reached(trigger));
        let df = Timecode::from_hmsf(1, 0, 0, 0, Fps::Fps29_97Df);
        assert!(df.reached(trigger));
        assert!(!df.sub_frames(1).reached(trigger));
    }

    #[test]
    fn with_fps_keeps_the_label() {
        let tc = Timecode::from_hmsf(1, 2, 3, 24, Fps::Fps25);
        assert_eq!(tc.with_fps(Fps::Fps29_97Df).to_hmsf(), (1, 2, 3, 24));
        assert_eq!(tc.with_fps(Fps::Fps23_976).to_hmsf(), (1, 2, 3, 23));
    }

    #[test]
    fn fps_parse_and_rate() {
        assert_eq!(Fps::parse("29.97df"), Some(Fps::Fps29_97Df));
        assert_eq!(Fps::parse("29,97"), Some(Fps::Fps29_97));
        assert_eq!(Fps::parse("23.976"), Some(Fps::Fps23_976));
        assert_eq!(Fps::parse("30 DF"), Some(Fps::Fps30Df));
        assert_eq!(Fps::parse("25"), Some(Fps::Fps25));
        assert_eq!(Fps::from_rate(23.98, false), Fps::Fps23_976);
        assert_eq!(Fps::from_rate(24.0, false), Fps::Fps24);
    }

    #[test]
    fn checked_sub_respects_fps() {
        let a = Timecode::from_hmsf(0, 0, 2, 0, Fps::Fps25);
        let b = Timecode::from_hmsf(0, 0, 1, 0, Fps::Fps25);
        assert_eq!(
            a.checked_sub(b).unwrap().to_duration(),
            Duration::from_secs(1)
        );
        assert!(a.checked_sub(a.add_frames(1)).is_none());
        let c = Timecode::from_hmsf(0, 0, 1, 0, Fps::Fps24);
        assert!(a.checked_sub(c).is_none(), "mixed fps not allowed");
    }
}
