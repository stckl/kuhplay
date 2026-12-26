//! **kuh-output** – gemeinsame Ausgabe von KuhPlay und Bauchbinder.
//!
//! GEMEINSAME CODEBASIS: Diese Crate liegt im kuhplay-Repo und wird von KuhPlay und von Bauchbinder
//! (eigenes Repo, bindet sie per Git-Abhängigkeit ein) genutzt. Änderungen hier betreffen beide Programme;
//! Verbesserungen werden hier gemacht, nicht in Kopien. Siehe `README.md` dieser Crate.
//!
//! * [`webview_backend`]: HTML-Renderer-Prozess steuern (CEF offscreen, transparenter Grund) –
//!   Seite laden, JavaScript ausführen, Daten schicken; Bilder kommen über [`frame_shm`].
//! * [`cef_renderer`] / [`cef_bundle`] (Feature `cef`): der Renderer-Prozess selbst und das Werkzeug,
//!   das die CEF-Laufzeit danebenlegt. Programme binden sie über eine kleine `main` ein.
//! * [`decklink`], [`decklink_native`] (Feature `decklink`): DeckLink-Playout – Vollbild RGBA mit Alpha
//!   → Fill-Port, Alpha als Luma → Key-Port; Scheduled Playback.

pub mod error;
pub mod frame;
pub mod frame_shm;
pub mod page;
pub mod sync;
pub mod webview_backend;

#[cfg(feature = "cef")]
pub mod cef_bundle;
#[cfg(feature = "cef")]
pub mod cef_renderer;

#[cfg(feature = "decklink")]
pub mod decklink;
#[cfg(all(feature = "decklink", target_os = "windows"))]
pub mod decklink_com;
#[cfg(feature = "decklink")]
pub mod decklink_native;

pub use error::{OutputError, OutputResult};
pub use frame::VideoFrame;
pub use page::PageSource;
