//! Video-Frames: RGBA-Puffer, die die Engine für die GUI (Stage-Fenster)
//! bereitstellt.
//!
//! Die Real-Engine dekodiert Video (ffmpeg) und Diashows (`image`) in
//! RGBA-Frames und legt den jeweils neuesten Frame hier ab. Die GUI liest
//! den Store **direkt** (shared `Arc<Mutex<…>>`) – so gibt es keine
//! Kanal-Spam bei 25/30 fps, und der UI-Thread blockiert nie (ein Lock,
//! eine `Arc`-Kopie).
//!
//! Die GUI wandelt [`VideoFrame`] per `egui::ColorImage::from_rgba_unmultiplied`
//! in eine Textur um (`Context::load_texture` mit stabilem Namen aktualisiert
//! die Textur in-place).

pub use kuh_output::frame::VideoFrame;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use uuid::Uuid;

/// Geteilter Frame-Store: Cue-ID → neuester Frame.
///
/// Wird zwischen Engine-Thread (schreibend) und GUI (lesend) geteilt.
pub type FrameStore = Arc<Mutex<HashMap<Uuid, Arc<VideoFrame>>>>;

/// Erzeugt einen leeren Frame-Store.
pub fn new_frame_store() -> FrameStore {
    Arc::new(Mutex::new(HashMap::new()))
}

/// Deckkraft (Opacity) pro Cue-ID – wird von Fade-Cues (Opacity) aktualisiert.
pub type OpacityStore = Arc<Mutex<HashMap<Uuid, f32>>>;

/// Erzeugt einen leeren Opacity-Store.
pub fn new_opacity_store() -> OpacityStore {
    Arc::new(Mutex::new(HashMap::new()))
}

/// Kompositioniertes Stage-Canvas pro Stage-Name (Compositor).
pub type StageFrameStore = Arc<Mutex<HashMap<String, Arc<VideoFrame>>>>;

/// Erzeugt einen leeren Stage-Frame-Store.
pub fn new_stage_frame_store() -> StageFrameStore {
    Arc::new(Mutex::new(HashMap::new()))
}

/// Gerendertes Route-Bild pro Route-ID (Video-Routing, Route-Renderer).
pub type RouteFrameStore = Arc<Mutex<HashMap<Uuid, Arc<VideoFrame>>>>;

/// Erzeugt einen leeren Route-Frame-Store.
pub fn new_route_frame_store() -> RouteFrameStore {
    Arc::new(Mutex::new(HashMap::new()))
}

#[cfg(test)]
mod blend_size_tests {
    use super::*;

    #[test]
    fn blend_of_different_sizes_yields_a_complete_frame() {
        // Wie in der Diashow: ein großes und ein kleines Bild.
        let big = VideoFrame::new(8, 4, [255, 0, 0, 255].repeat(32));
        let small = VideoFrame::new(2, 2, [0, 0, 255, 255].repeat(4));
        for (a, b) in [(&big, &small), (&small, &big)] {
            let out = VideoFrame::blend(a, b, 0.5);
            assert_eq!((out.width, out.height), (8, 4));
            assert_eq!(out.rgba.len(), 8 * 4 * 4, "Puffer muss zur Größe passen");
        }
    }

    #[test]
    fn composite_skips_a_frame_with_wrong_buffer_length() {
        let bad = std::sync::Arc::new(VideoFrame {
            width: 8,
            height: 8,
            rgba: vec![255; 16],
        });
        let surface = crate::core::SurfaceGeometry::fit();
        let entries = vec![(uuid::Uuid::new_v4(), 1, surface, Some(bad), 1.0)];
        let out = crate::engine::compositor::composite_canvas((8, 8), &entries);
        assert!(
            out.iter().all(|&v| v == 0),
            "kaputter Frame bleibt unsichtbar"
        );
    }
}
