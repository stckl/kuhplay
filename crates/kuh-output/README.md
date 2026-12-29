# kuh-output – gemeinsame Codebasis von KuhPlay und Bauchbinder

Diese Crate enthält die Ausgabe-Teile, die **KuhPlay** (dieses Repo) und **Bauchbinder** (eigenes Repo)
gemeinsam nutzen. Sie wird nur hier entwickelt; Bauchbinder bindet sie als Git-Abhängigkeit ein
(feste Version bzw. Commit). So kommen Verbesserungen und Fehlerbehebungen in beiden Programmen an.

## Was drin ist

| Modul | Was | Feature |
|---|---|---|
| `webview_backend` | HTML-Renderer-Prozess steuern: Seite laden, JavaScript ausführen, Daten schicken, Bilder empfangen | – |
| `frame_shm` | Bilder vom Renderer über Shared Memory (RGBA, straight alpha) | – |
| `page` | `PageSource`: was der Renderer lädt (Datei, URL, HTML-Text) | – |
| `frame` | `VideoFrame`: das gemeinsame Bildformat | – |
| `sync` | `LockExt::lock_safe` | – |
| `cef_renderer` | der Renderer-Prozess selbst (CEF offscreen, transparenter Grund, 60 fps) | `cef` |
| `cef_bundle` | legt die CEF-Laufzeit neben den Renderer | `cef` |
| `decklink`, `decklink_native`, `decklink_com` | DeckLink-Playout: Vollbild RGBA → Fill-Port, Alpha als Luma → Key-Port, Scheduled Playback, Geräte/Modi, Treiber-Hinweise | `decklink` (Windows: COM) |
| C++-Brücke (`decklink_bridge.cpp`) | DeckLink auf macOS/Linux über das Blackmagic SDK 16.0 | `decklink-sdk` |

**Nicht drin** (bleibt im jeweiligen Programm): Layer, Regionen, Routing, Compositor, Display-Ausgabe,
Testbilder, Server, Updater.

## Regeln für Änderungen

- **Verbesserungen hier machen, nie in einer Kopie.** Wer im anderen Programm etwas am Renderer oder an
  DeckLink verbessert, bringt es hierher zurück.
- Die Crate kennt keines der beiden Programme: keine KuhPlay- oder Bauchbinder-Typen, keine Programmlogik.
  Programmspezifisches bleibt im Programm (z. B. KuhPlays `HtmlSource` → `PageSource` per `From`).
- **Schnittstelle stabil halten:** Ändert sich etwas, das Programme aufrufen (Funktionen, JSON-Befehle des
  Renderers, Shared-Memory-Format), beide Programme anpassen und das hier im Abschnitt „Änderungen“ notieren.
- Vor jedem Commit im kuhplay-Repo: `cargo test --workspace`, `cargo clippy --workspace --all-targets`,
  `cargo fmt --all --check`, auch für Windows (`cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets`).

## Einbinden

```toml
# KuhPlay (im Repo):
kuh-output = { path = "crates/kuh-output", features = ["decklink"] }
# anderes Programm (Git, feste Revision):
kuh-output = { git = "https://github.com/stckl/kuhplay", rev = "<commit>", features = ["cef"] }
```

Ein Programm baut den Renderer als eigenes kleines Programm:

```rust
fn main() { kuh_output::cef_renderer::main(); }
```

## Änderungen

- 2026-12-26: Crate aus KuhPlay herausgelöst (vorher `src/engine/{webview_backend,frame_shm,decklink*}.rs`,
  `src/bin/kuhplay-cef*.rs`, `src/sync.rs`). KuhPlay leitet die alten Pfade weiter (`kuhplay::engine::decklink` usw.).
- 2026-12-29: `DecklinkConfig` hat das Feld `psf` (progressive Formate bis 30 fps als PsF ausgeben; `false` schaltet
  PsF ausdrücklich ab). Wer `DecklinkConfig { … }` von Hand baut, ergänzt `psf: false`. Windows: Die DeckLink-Ausgabe
  nimmt jetzt die Bildrate aus `DecklinkConfig::fps` (vorher fest 25p); der Renderer arbeitet in seinem eigenen
  Ordner (mit `C:\Windows\System32` als Arbeitsordner brach CEF auf dem Desktop beim Laden ab).
