//! Diashow-Effekte: Ken Burns (langsamer Zoom/Schwenk pro Dia) und
//! dynamische Übergänge (Push, Zoom, Wipe, Blur, Mix).
//!
//! Jedes Bild wird pro Tick aus den vorab dekodierten Dias gerendert:
//! [`render`] legt eine oder zwei [`Layer`] (Kamera = Zoom + Bildmitte,
//! Versatz, Deckkraft, optional Wisch-Maske) mit bilinearer Abtastung auf
//! eine feste Ausgabefläche. Die Zeilen werden auf mehrere Threads verteilt.
//! Blur rechnet auf einer verkleinerten Fassung (Box-Blur) und wird wieder
//! hochskaliert – so bleibt es auch in 1080p flüssig.

use crate::core::SlideTransition;

use super::frame::VideoFrame;

/// Größte Ausgabefläche der Effekt-Pipeline (größere Dias werden kleiner
/// gerechnet – der Compositor skaliert ohnehin auf die Surface).
const MAX_W: u32 = 1920;
const MAX_H: u32 = 1080;

/// Verkleinerung für den Blur-Übergang (Breite/Höhe ÷ 4).
const BLUR_DOWNSCALE: u32 = 4;
/// Stärkster Blur-Radius (in Pixeln der verkleinerten Fläche).
const BLUR_MAX_RADIUS: f32 = 10.0;

/// Eine Bildebene: Quelle + „Kamera" + Versatz + Deckkraft.
#[derive(Clone, Copy)]
pub struct Layer<'a> {
    pub src: &'a VideoFrame,
    /// 1.0 = Dia passt seitentreu in die Fläche (Fit), > 1 = hineingezoomt.
    pub zoom: f32,
    /// Bildmitte im Dia (0..1); wird so begrenzt, dass kein Rand sichtbar wird.
    pub cx: f32,
    pub cy: f32,
    /// Versatz in Ausgabebreiten/-höhen (Push: −1..1).
    pub dx: f32,
    pub dy: f32,
    pub alpha: f32,
    /// Wisch-Maske: sichtbar links von `edge` (Anteil der Breite), weich über `feather`.
    pub wipe: Option<(f32, f32)>,
}

impl<'a> Layer<'a> {
    pub fn new(src: &'a VideoFrame, camera: Camera) -> Self {
        Self {
            src,
            zoom: camera.zoom,
            cx: camera.cx,
            cy: camera.cy,
            dx: 0.0,
            dy: 0.0,
            alpha: 1.0,
            wipe: None,
        }
    }
}

/// Kamera eines Dias: Zoom und Bildmitte.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub zoom: f32,
    pub cx: f32,
    pub cy: f32,
}

impl Camera {
    pub const STILL: Camera = Camera {
        zoom: 1.0,
        cx: 0.5,
        cy: 0.5,
    };
}

/// Ken-Burns-Kamera für Dia `index` bei Fortschritt `p` (0..1 über die
/// sichtbare Zeit des Dias). Vier Bewegungen im Wechsel, damit aufeinander-
/// folgende Dias nicht gleich wirken.
pub fn ken_burns(index: usize, p: f32) -> Camera {
    let p = p.clamp(0.0, 1.0);
    let lerp = |a: f32, b: f32| a + (b - a) * p;
    match index % 4 {
        // Langsam hinein, leicht nach rechts oben.
        0 => Camera {
            zoom: lerp(1.0, 1.15),
            cx: lerp(0.5, 0.56),
            cy: lerp(0.5, 0.44),
        },
        // Langsam heraus, von links unten zur Mitte.
        1 => Camera {
            zoom: lerp(1.16, 1.02),
            cx: lerp(0.44, 0.5),
            cy: lerp(0.56, 0.5),
        },
        // Schwenk von links nach rechts.
        2 => Camera {
            zoom: 1.12,
            cx: lerp(0.38, 0.62),
            cy: 0.5,
        },
        // Hinein mit Schwenk von oben nach unten.
        _ => Camera {
            zoom: lerp(1.06, 1.14),
            cx: 0.5,
            cy: lerp(0.4, 0.6),
        },
    }
}

/// Weiches Ein-/Ausschwingen (smoothstep).
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Ausgabefläche: die größten Dias, seitentreu auf höchstens 1920×1080.
pub fn canvas_size(frames: &[std::sync::Arc<VideoFrame>]) -> (u32, u32) {
    let w = frames.iter().map(|f| f.width).max().unwrap_or(MAX_W).max(1);
    let h = frames
        .iter()
        .map(|f| f.height)
        .max()
        .unwrap_or(MAX_H)
        .max(1);
    let scale = (MAX_W as f32 / w as f32)
        .min(MAX_H as f32 / h as f32)
        .min(1.0);
    (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    )
}

/// Übergang, der für den Wechsel auf Dia `index` gilt (Mix: im Wechsel).
pub fn resolve(transition: SlideTransition, index: usize) -> SlideTransition {
    if transition != SlideTransition::Mix {
        return transition;
    }
    const MIX: [SlideTransition; 5] = [
        SlideTransition::Push,
        SlideTransition::Zoom,
        SlideTransition::Blur,
        SlideTransition::Wipe,
        SlideTransition::Crossfade,
    ];
    MIX[index % MIX.len()]
}

/// Rendert einen Übergang von `prev` nach `cur` bei Fortschritt `t` (0..1).
pub fn transition_frame(
    (w, h): (u32, u32),
    transition: SlideTransition,
    prev: Layer<'_>,
    cur: Layer<'_>,
    t: f32,
) -> VideoFrame {
    let e = ease(t);
    let (mut a, mut b) = (prev, cur);
    match transition {
        SlideTransition::Push => {
            a.dx = -e;
            b.dx = 1.0 - e;
        }
        SlideTransition::Zoom => {
            a.zoom *= 1.0 + 0.12 * e;
            b.zoom *= 1.22 - 0.22 * e;
            b.alpha = e;
        }
        SlideTransition::Wipe => {
            const FEATHER: f32 = 0.06;
            b.wipe = Some((e * (1.0 + 2.0 * FEATHER) - FEATHER, FEATHER));
        }
        SlideTransition::DipToBlack => {
            if t < 0.5 {
                a.alpha = 1.0 - ease(t * 2.0);
                return render(w, h, &[a]);
            }
            b.alpha = ease((t - 0.5) * 2.0);
            return render(w, h, &[b]);
        }
        SlideTransition::Blur => {
            b.alpha = e;
            // Unschärfe steigt bis zur Mitte an und fällt dann wieder ab.
            let amount = (std::f32::consts::PI * t).sin();
            return blurred(w, h, &[a, b], amount);
        }
        // Crossfade (und Mix ist schon aufgelöst).
        _ => b.alpha = e,
    }
    render(w, h, &[a, b])
}

/// Rendert Ebenen und zeichnet sie unscharf (`amount` 0..1). Bei wenig
/// Unschärfe wird das scharfe Bild beigemischt, damit kein Sprung entsteht.
fn blurred(w: u32, h: u32, layers: &[Layer<'_>], amount: f32) -> VideoFrame {
    let amount = amount.clamp(0.0, 1.0);
    let sharp = || render(w, h, layers);
    if amount < 0.02 {
        return sharp();
    }
    let (sw, sh) = ((w / BLUR_DOWNSCALE).max(1), (h / BLUR_DOWNSCALE).max(1));
    let mut small = render(sw, sh, layers);
    let radius = (BLUR_MAX_RADIUS * amount).round() as usize;
    // Zwei Box-Durchgänge ≈ Gauß.
    for _ in 0..2 {
        box_blur(&mut small, radius);
    }
    let up = render(w, h, &[Layer::new(&small, Camera::STILL)]);
    let mix = (amount * 4.0).min(1.0);
    if mix >= 1.0 {
        return up;
    }
    VideoFrame::blend(&sharp(), &up, mix)
}

/// Separierbarer Box-Blur (horizontal, dann vertikal) mit laufender Summe.
fn box_blur(frame: &mut VideoFrame, radius: usize) {
    if radius == 0 {
        return;
    }
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut tmp = vec![0u8; frame.rgba.len()];
    pass(&frame.rgba, &mut tmp, w, h, radius, 4, w * 4);
    pass(&tmp, &mut frame.rgba, h, w, radius, w * 4, 4);

    /// Ein Durchgang über `lines` Linien mit je `len` Pixeln; `step` = Abstand
    /// zweier Pixel einer Linie, `line_step` = Abstand zweier Linien (Bytes).
    fn pass(
        src: &[u8],
        dst: &mut [u8],
        len: usize,
        lines: usize,
        r: usize,
        step: usize,
        line_step: usize,
    ) {
        let window = (2 * r + 1) as u32;
        for line in 0..lines {
            let base = line * line_step;
            for c in 0..4 {
                let at = |i: usize| src[base + i.min(len - 1) * step + c] as u32;
                let mut sum: u32 = (0..=r).map(at).sum::<u32>() + at(0) * r as u32;
                for i in 0..len {
                    dst[base + i * step + c] = (sum / window) as u8;
                    let add = at(i + r + 1);
                    let sub = at(i.saturating_sub(r));
                    sum = sum + add - sub;
                }
            }
        }
    }
}

/// Legt `layers` (unten → oben) auf eine transparente `w`×`h`-Fläche.
pub fn render(w: u32, h: u32, layers: &[Layer<'_>]) -> VideoFrame {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    let row_bytes = w as usize * 4;
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 8);
    let rows_per = (h as usize).div_ceil(threads).max(1);
    let prepared: Vec<Prepared> = layers.iter().map(|l| Prepared::new(l, w, h)).collect();
    std::thread::scope(|scope| {
        for (chunk_index, chunk) in out.chunks_mut(rows_per * row_bytes).enumerate() {
            let prepared = &prepared;
            scope.spawn(move || {
                let y0 = chunk_index * rows_per;
                for (dy, row) in chunk.chunks_mut(row_bytes).enumerate() {
                    let y = (y0 + dy) as f32 + 0.5;
                    for (x, px) in row.chunks_mut(4).enumerate() {
                        let x = x as f32 + 0.5;
                        for layer in prepared {
                            layer.draw(px, x, y);
                        }
                    }
                }
            });
        }
    });
    VideoFrame::new(w, h, out)
}

/// Vorberechnete Abbildung Ausgabe → Dia für eine Ebene.
struct Prepared<'a> {
    src: &'a VideoFrame,
    /// Dia-Pixel pro Ausgabe-Pixel.
    inv: f32,
    /// Ausgabemitte inkl. Versatz.
    ox: f32,
    oy: f32,
    /// Bildmitte im Dia (Pixel).
    sx: f32,
    sy: f32,
    alpha: f32,
    w: f32,
    wipe: Option<(f32, f32)>,
}

impl<'a> Prepared<'a> {
    fn new(layer: &Layer<'a>, w: u32, h: u32) -> Self {
        let (sw, sh) = (
            layer.src.width.max(1) as f32,
            layer.src.height.max(1) as f32,
        );
        let fit = (w as f32 / sw).min(h as f32 / sh);
        let scale = fit * layer.zoom.max(0.01);
        // Sichtbarer Ausschnitt (halbe Breite/Höhe in Dia-Pixeln): Mitte so
        // begrenzen, dass beim Zoom kein Rand ins Bild läuft.
        let (hw, hh) = (w as f32 / (2.0 * scale), h as f32 / (2.0 * scale));
        let clamp = |c: f32, half: f32, size: f32| {
            if 2.0 * half >= size {
                size / 2.0
            } else {
                (c * size).clamp(half, size - half)
            }
        };
        Self {
            src: layer.src,
            inv: 1.0 / scale,
            ox: w as f32 * (0.5 + layer.dx),
            oy: h as f32 * (0.5 + layer.dy),
            sx: clamp(layer.cx, hw, sw),
            sy: clamp(layer.cy, hh, sh),
            alpha: layer.alpha.clamp(0.0, 1.0),
            w: w as f32,
            wipe: layer.wipe,
        }
    }

    /// Zeichnet die Ebene an Ausgabe-Pixel (x, y) über `px` (RGBA, „over").
    #[inline]
    fn draw(&self, px: &mut [u8], x: f32, y: f32) {
        let mut alpha = self.alpha;
        if let Some((edge, feather)) = self.wipe {
            let fx = x / self.w;
            alpha *= 1.0 - ease((fx - (edge - feather)) / (2.0 * feather).max(1e-6));
        }
        if alpha <= 0.0 {
            return;
        }
        let u = self.sx + (x - self.ox) * self.inv - 0.5;
        let v = self.sy + (y - self.oy) * self.inv - 0.5;
        let Some(s) = sample(self.src, u, v) else {
            return;
        };
        let a = s[3] / 255.0 * alpha;
        if a <= 0.0 {
            return;
        }
        let da = px[3] as f32 / 255.0;
        let oa = a + da * (1.0 - a);
        for c in 0..3 {
            let dc = px[c] as f32;
            let v = (s[c] * a + dc * da * (1.0 - a)) / oa.max(1e-6);
            px[c] = v.round().clamp(0.0, 255.0) as u8;
        }
        px[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

/// Bilineare Abtastung bei Dia-Koordinate (u, v); `None` außerhalb.
#[inline]
fn sample(src: &VideoFrame, u: f32, v: f32) -> Option<[f32; 4]> {
    let (w, h) = (src.width as i64, src.height as i64);
    if u < -0.5 || v < -0.5 || u > w as f32 - 0.5 || v > h as f32 - 0.5 {
        return None;
    }
    let (x0, y0) = (u.floor(), v.floor());
    let (fx, fy) = (u - x0, v - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let px = |x: i64, y: i64| {
        let (x, y) = (x.clamp(0, w - 1) as usize, y.clamp(0, h - 1) as usize);
        let i = (y * w as usize + x) * 4;
        &src.rgba[i..i + 4]
    };
    let (p00, p10, p01, p11) = (
        px(x0, y0),
        px(x0 + 1, y0),
        px(x0, y0 + 1),
        px(x0 + 1, y0 + 1),
    );
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = p00[c] as f32 + (p10[c] as f32 - p00[c] as f32) * fx;
        let bottom = p01[c] as f32 + (p11[c] as f32 - p01[c] as f32) * fx;
        out[c] = top + (bottom - top) * fy;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, rgba: [u8; 4]) -> VideoFrame {
        VideoFrame::new(w, h, rgba.repeat((w * h) as usize))
    }

    fn pixel(f: &VideoFrame, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * f.width + x) * 4) as usize;
        f.rgba[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn still_render_reproduces_the_slide() {
        let src = solid(64, 36, [10, 120, 200, 255]);
        let out = render(64, 36, &[Layer::new(&src, Camera::STILL)]);
        assert_eq!(pixel(&out, 0, 0), [10, 120, 200, 255]);
        assert_eq!(pixel(&out, 63, 35), [10, 120, 200, 255]);
    }

    #[test]
    fn ken_burns_zoom_never_shows_an_empty_edge() {
        let src = solid(160, 90, [255, 0, 0, 255]);
        for i in 0..4 {
            for p in [0.0, 0.5, 1.0] {
                let out = render(160, 90, &[Layer::new(&src, ken_burns(i, p))]);
                for (x, y) in [(0, 0), (159, 0), (0, 89), (159, 89)] {
                    assert_eq!(pixel(&out, x, y)[3], 255, "Rand sichtbar: {i} {p}");
                }
            }
        }
    }

    #[test]
    fn push_moves_the_new_slide_in_from_the_right() {
        let (red, blue) = (
            solid(100, 50, [255, 0, 0, 255]),
            solid(100, 50, [0, 0, 255, 255]),
        );
        let mid = transition_frame(
            (100, 50),
            SlideTransition::Push,
            Layer::new(&red, Camera::STILL),
            Layer::new(&blue, Camera::STILL),
            0.5,
        );
        assert_eq!(
            pixel(&mid, 10, 25),
            [255, 0, 0, 255],
            "links noch das alte Dia"
        );
        assert_eq!(
            pixel(&mid, 90, 25),
            [0, 0, 255, 255],
            "rechts schon das neue"
        );
    }

    #[test]
    fn every_transition_starts_on_the_old_and_ends_on_the_new_slide() {
        let (red, blue) = (
            solid(80, 45, [255, 0, 0, 255]),
            solid(80, 45, [0, 0, 255, 255]),
        );
        for tr in [
            SlideTransition::Crossfade,
            SlideTransition::Push,
            SlideTransition::Zoom,
            SlideTransition::Wipe,
            SlideTransition::Blur,
        ] {
            let at = |t| {
                transition_frame(
                    (80, 45),
                    tr,
                    Layer::new(&red, Camera::STILL),
                    Layer::new(&blue, Camera::STILL),
                    t,
                )
            };
            assert_eq!(pixel(&at(0.0), 40, 22), [255, 0, 0, 255], "{tr:?} Start");
            assert_eq!(pixel(&at(1.0), 40, 22), [0, 0, 255, 255], "{tr:?} Ende");
        }
    }

    #[test]
    fn blur_softens_a_hard_edge() {
        // Links weiß, rechts schwarz → nach dem Blur ein Verlauf an der Kante.
        let mut src = solid(200, 100, [0, 0, 0, 255]);
        for y in 0..100 {
            for x in 0..100 {
                let i = ((y * 200 + x) * 4) as usize;
                src.rgba[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let out = blurred(200, 100, &[Layer::new(&src, Camera::STILL)], 1.0);
        let edge = pixel(&out, 100, 50)[0];
        assert!(edge > 40 && edge < 215, "Kante sollte weich sein: {edge}");
    }

    #[test]
    fn mix_cycles_through_the_dynamic_transitions() {
        let picked: Vec<_> = (0..5).map(|i| resolve(SlideTransition::Mix, i)).collect();
        assert!(picked.contains(&SlideTransition::Blur));
        assert!(picked.contains(&SlideTransition::Push));
        assert_eq!(resolve(SlideTransition::Cut, 3), SlideTransition::Cut);
    }
}
