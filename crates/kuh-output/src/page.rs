//! Was der HTML-Renderer laden soll.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Quelle einer Seite für den Renderer (so wird sie über die Steuer-Pipe geschickt: `{"load": …}`).
/// KuhPlays `HtmlSource` hat dieselbe Form und wird hierhin umgewandelt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageSource {
    /// Lokale HTML-Datei.
    File(PathBuf),
    /// URL (http/https oder `file://`).
    Url(String),
    /// HTML direkt als Text.
    Inline(String),
}

impl From<&PageSource> for PageSource {
    fn from(p: &PageSource) -> Self {
        p.clone()
    }
}
