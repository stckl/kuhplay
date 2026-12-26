# KuhPlay – Hinweise für KIs (Claude, Codex, Gemini, Copilot …)

## Gemeinsame Codebasis mit Bauchbinder

`crates/kuh-output` (HTML-Renderer mit CEF offscreen, DeckLink-Playout) wird von KuhPlay **und** von
Bauchbinder (eigenes Repo) genutzt. Details und Regeln: `crates/kuh-output/README.md`.

- Verbesserungen am Renderer oder an DeckLink dort machen, nie in einer Kopie.
- Die Crate kennt keines der Programme: keine KuhPlay-Typen, keine Programmlogik hinein.
- Schnittstelle (Funktionen, JSON-Befehle des Renderers, Shared-Memory-Format) stabil halten; Änderungen
  im Abschnitt „Änderungen“ der Crate-README notieren, damit Bauchbinder nachziehen kann.

## Prüfen vor jedem Commit

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all --check
cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets
```

Nichts committen oder pushen ohne ausdrückliche Freigabe. Antworten auf Deutsch.
