# KuhPlay

**Show-Control- und Cue-Playback-Software in Rust.**
Audio, Video, HTML5 und Diashows laufen als Cues in einer Liste und werden mit
GO abgefahren, vom Theater bis zur Eventtechnik. Die Software ist ausgelegt für
macOS, Windows und Linux und lässt sich komplett aus dem Browser bedienen.

> **Status: in Entwicklung.** Entwickelt und getestet wird auf macOS (Apple
> Silicon). Für Windows ist bisher nur `cargo check` gelaufen, für Linux nur das
> Build-Skript auf Syntax geprüft. Die Vollbild-Ausgabe über mehrere Displays ist
> noch nicht an echter Hardware erprobt.

## Was KuhPlay kann

| Bereich | Funktionen |
|---|---|
| **Cues** | Audio, Video, Bild, HTML5, Diashow, Fade, Group, Stop, Control, HTML-Data, **Wait, Memo, Text, Network, MIDI, Light (Art-Net DMX)**; Pre-Wait, Duration, Post-Wait, Auto-Continue und Auto-Follow; Dateien (Audio, Video, Bild, HTML) per Drag & Drop in die Liste oder direkt in Gruppen, Cues verschieben mit Einfügelinie, Ziele per Drag & Drop oder Auswahlliste |
| **Ablauf** | Playhead und GO, mehrere Cue-Listen (Carts), Gruppen (Sequential, Timeline mit Timeline-Editor, Shuffle mit fester Shuffle-ID und „New Shuffle“; ein GO spielt die Kinder nacheinander oder je GO eins, Wiederholung bis endlos, „eins weiter“, Fade-In/-Out der ganzen Gruppe, Gesamtlaufzeit auch in Active Cues), Load-/Unload-Cues zum gezielten Vorladen, alte Cues beim Start ausblenden (je Stage), Timecode-Chasing (LTC/MTC) |
| **Audio** | Dekodierung mit symphonia, Ausgabe mit cpal, Geräteauswahl, Fades (Volume, Rate, Opacity; linear oder dB), Slices mit Play-Count |
| **Audio-Routing** | Pro Cue: Datei-Kanal → 16 benannte Kanäle; Patch-Matrix in den Workspace Settings: Kanal → mehrere Ausgänge UND mehrere Ausgabegeräte parallel; Umlegen wirkt live |
| **Video** | Playout über ffmpeg, Stages mit Layern, Surfaces, Area of Interest, Hard Edge; Video-Routing: **Stage → Region → Output Route → Device** mit Edge Blending und Testbildern (auch LED-Wand); **Key/Fill pro Stage** (Fill-Route + Key-Route mit Alpha; Alpha aus Video/Bild/HTML, HTML default transparent) |
| **Ausgabe** | Ein randloses Fenster pro belegtem Display (alle Routen des Displays, auch Teilbereiche) oder Vorschau-Fenster pro Route, ideal für die Arbeit am Laptop; Stage-Monitor pro Stage |
| **HTML5** | Eigene WebView (Feature `cef`), JavaScript-Trigger und JSON-Push für Lower-Thirds, Spielstände, Countdowns |
| **Fernsteuerung** | Web-Remote, Bitfocus Companion, OSC, MIDI |
| **Sicherheit im Betrieb** | Show-Mode sperrt alle Bearbeitungen, Panic, Erkennung kaputter Cues |

## Schnellstart

Voraussetzungen: [Rust](https://rustup.rs) und für Video-Cues `ffmpeg` samt
`ffprobe` im `PATH`. Unter Linux zusätzlich die Bibliotheken aus
`scripts/build-linux.sh`.

Zum Bauen von CEF (HTML5-Renderer, Feature `cef`, default) braucht es
zusätzlich **CMake** und **Ninja**, unter Windows die MSVC Build Tools.

```sh
git clone https://github.com/stckl/kuhplay.git
cd kuhplay
cargo build --release
# HTML5-Renderer samt CEF-Runtime nach target/release/cef/ legen
# (macOS: kuhplay-cef.app mit Framework und Helper-Apps):
cargo run --release --bin kuhplay-cef-bundle
cargo run --release
```

### Release-Build / Dist

`scripts/build-mac.sh`, `scripts/build-windows.ps1` und `scripts/build-linux.sh`
bauen fertige Pakete nach `dist/` – inklusive CEF (macOS:
`KuhPlay.app/Contents/Helpers/kuhplay-cef.app`, Windows/Linux: Ordner `cef/`
neben dem Programm). Ohne CEF: `--no-cef` bzw. `-NoCef`.

Fertige Builds liegen zum Testen bereit:
- **macOS:** `/Users/stocke/Desktop/KuhPlay-macOS/` (kuhplay + kuhplay-cef)
- **Windows (ZBOOK):** `C:\Users\wolfb\kuhplay-dist\` (kuhplay.exe + kuhplay-cef.exe)

Web-Remote läuft default auf Port 8080; der PIN wird beim ersten Start generiert
und liegt in `%APPDATA%\KuhPlay\remote_pin` (Windows) bzw.
`~/Library/Application Support/KuhPlay/remote_pin` (macOS) — oder
`KUHPLAY_REMOTE_PIN=off` zum Abschalten. Windows-Firewall: nach dem ersten Start
kann Windows eine **Blockieren**-Regel für `kuhplay.exe` angelegt haben — die
überschreibt Allow-Regeln (`netsh advfirewall firewall delete rule name="kuhplay.exe"`).

Beim ersten Start öffnet sich eine Demo-Show. Ihre Medien liegen nicht bei,
Audio- und Video-Cues sind dort deshalb als kaputt markiert. Eigene Dateien
zieht man einfach aus dem Finder ins Fenster.

Wichtige Tasten: **Space** GO · **Esc** Panic · **↑/↓** Playhead ·
**⌘I / ⌘L / ⌘K** Inspector, Sidebar, Toolbox. Alle Kürzel stehen unter
*Help → Keyboard Shortcuts*.

## Web-Remote

Die Oberfläche läuft im Browser unter `http://<rechner>:8080`, auch am Handy:
Cue-Liste, Inspector mit allen Tabs, Audio-Routing, Stages und Output Routes.

Show öffnen und „Speichern unter" gibt es dort ebenfalls, für `.kuhplay`-Dateien
auf dem KuhPlay-Rechner (Pfad eintippen). Nur in der App gibt es die nativen
Datei-Dialoge, Waveforms und die Stage-Karte zum Ziehen.

Beim Verbinden fragt der Browser nach einem **PIN**. KuhPlay legt ihn beim ersten
Start zufällig an, er steht unter *Settings → Network* und lässt sich dort ändern.

> **Grenzen des Schutzes:** Der PIN sichert gegen Unbefugte im Netz, die Verbindung
> ist aber unverschlüsselt (HTTP) und lässt sich mitlesen. Companion, OSC und MIDI
> haben keine Anmeldung und dürfen deshalb nur Playback auslösen (GO, Panic, Arm,
> Show-Mode). KuhPlay gehört also in ein vertrauenswürdiges Show-Netz. Abschalten
> mit `KUHPLAY_REMOTE=off` und `KUHPLAY_OSC=off`.

## Konfiguration

Alles läuft über Umgebungsvariablen beim Start.

| Variable | Bedeutung | Standard |
|---|---|---|
| `KUHPLAY_ENGINE` | `mock` = virtuelle Engine ohne Hardware | echte Engine |
| `KUHPLAY_REMOTE` | `off` = Web-Remote und Companion aus | an |
| `KUHPLAY_REMOTE_WEB`, `KUHPLAY_REMOTE_COMPANION` | `off` schaltet einzeln ab | an |
| `KUHPLAY_REMOTE_WEB_PORT`, `KUHPLAY_REMOTE_COMPANION_PORT` | Ports | 8080, 9999 |
| `KUHPLAY_REMOTE_PIN` | PIN der Web-Remote, `off` = keine Anmeldung | gespeicherter Zufalls-PIN |
| `KUHPLAY_OSC`, `KUHPLAY_OSC_PORT` | OSC an/aus, Eingangsport | an, 9000 |
| `KUHPLAY_OSC_OUT`, `KUHPLAY_OSC_PREFIX` | Ziel `host:port` oder `off`, Adress-Präfix | `127.0.0.1:9001`, `/kuhplay` |
| `KUHPLAY_MIDI`, `KUHPLAY_MIDI_DEVICE` | MIDI an/aus, Gerätename (Teilstring) | an, erstes Gerät |
| `KUHPLAY_MIDI_MAP` | Noten, z. B. `go=36,panic=37,pause=38,resume=39,reset=40` | Noten 0–4 |
| `KUHPLAY_MIDI_OUT_DEVICE` | MIDI-Ausgabegerät für MIDI-Cues (Teilstring) | erstes Output-Device |
| `KUHPLAY_DECKLINK_DEVICE`, `_STAGE`, `_WIDTH`, `_HEIGHT`, `_FPS` | DeckLink-Ausgabe direkt über das Blackmagic SDK 16.0 (Build mit `--features decklink`): Die Stage liefert über ihre Region das Route-Bild auf die Karte, Scheduled Playback mit late/dropped-Zählern | aus |
| `KUHPLAY_DECKLINK_KEY_DEVICE` | Zweiter DeckLink-Port für Key/Fill: Die Key-Region der Stage geht als Graubild (Alpha) auf diesen Port | aus |

**DeckLink-Hardware (SDI/HDMI):** Ausgabe läuft direkt über das Blackmagic SDK
(Header unter `third_party/decklink-sdk-16.0/`, nur Include-Dateien eingecheckt,
Lizenzkopf erhalten). Mindestversion Desktop Video **16.0** – bei älterem Treiber
zeigt die App eine klare Meldung; fehlt die Karte nach einem macOS-Update, Desktop
Video neu installieren und registrieren. Kompatibilität: „KuhPlay compatible with
Blackmagic Design DeckLink“. Ohne Treiber/Gerät: Meldung in GUI und Web-Remote.
Build: `cargo build --release --features cef,decklink` (CEF ist default).
Hardware-Tests: macOS live gegen UltraStudio Monitor 3G bestanden (Dauerlauf
30 s Farbalken, 0 Aussetzer; Key/Fill kann diese Karte nicht). Windows-Tests
auf dem ZBOOK folgen, Linux ohne Karte ohne Hardware-Test.
| `KUHPLAY_CEF_BIN` | Pfad zum WebView-Prozess | neben dem Programm |
| `KUHPLAY_HWACCEL` | `off` schaltet Hardware-Dekodierung ab (VideoToolbox/NVDEC/VAAPI/DXVA, auto mit Software-Fallback) | an |

**Performance:** Video-Dekodierung läuft per Hardware-Beschleunigung (auto,
Abschalten mit `KUHPLAY_HWACCEL=off`). Compositing/Routen-Rendering ist
CPU-seitig, aber mit Fast Paths (1:1-Memcpy, inkrementelle Skalierung) und
parallel über alle Stage-/Routen-Kerne; nur geänderte Stages/Routen werden neu
gerechnet (Dirty-Tracking). GPU-Compositing (wgpu) ist als nächster Schritt
notiert (docs/TODO-offen.md).

## Release bauen

Jedes Skript baut auf seiner eigenen Plattform nach `dist/`.

```sh
./scripts/build-mac.sh        # KuhPlay.app und Zip
./scripts/build-linux.sh      # tar.gz
.\scripts\build-windows.ps1   # Zip
```

Mit `--no-cef` (Windows: `-NoCef`) entfällt der CEF-Subprocess (virtueller Fallback). Die
macOS-App ist nur ad hoc signiert: Auf fremden Macs braucht sie eine Developer-ID
und Notarisierung, sonst blockiert Gatekeeper den Start.

## Aufbau

```text
src/
├── core/      Domain ohne GUI: Cues, Cue-Listen, Stages/Regionen, Output Routes, Show-Datei
├── engine/    Playout im eigenen Thread: Audio, Video, Compositor, Route-Renderer
├── gui/       Oberfläche mit egui: Workspace, Inspector, Stage-Editor, macOS-Menü
├── remote/    Web-Remote (axum), Companion, OSC, MIDI
└── bin/       Renderer-Prozess für HTML5-Cues (kleine main, Code in kuh-output)
crates/kuh-output/  HTML-Renderer (CEF) und DeckLink-Playout – gemeinsam mit Bauchbinder
companion/     Modul für Bitfocus Companion
scripts/       Build-Skripte
tests/         Integrationstests
docs/          UI-Richtlinie, Konzepte und Backlog
```

GUI und Remote schicken Befehle über Kanäle an den Engine-Thread und bekommen
Ereignisse zurück. Bedienung und Oberfläche blockieren das Playout dadurch nicht.
Das `MediaEngine`-Trait trennt die echte Engine von einer virtuellen, mit der die
Timing-Tests millisekundengenau und ohne Hardware laufen.

### Gemeinsame Codebasis mit Bauchbinder

HTML-Renderer (CEF offscreen) und DeckLink-Playout liegen in der Crate
[`crates/kuh-output`](crates/kuh-output/README.md). Sie wird nur hier entwickelt und
auch von **Bauchbinder** (eigenes Repo) eingebunden. Verbesserungen am Renderer oder an
DeckLink gehören dorthin – nicht in eine Kopie –, damit beide Programme sie bekommen.
Änderungen an ihrer Schnittstelle müssen in beiden Programmen nachgezogen werden.

## Entwicklung

```sh
cargo test                  # rund 490 Tests, auch die GUI läuft headless
cargo clippy --all-targets
KUHPLAY_ENGINE=mock cargo run
```

Die MIDI-Tests überspringen sich mit `SKIP`, wenn CoreMIDI in diesem Prozess
keinen Client zulässt. Das passiert gelegentlich und ist kein Fehler im Code.

Weiterführend:

- [`docs/UI.md`](docs/UI.md): verbindliche UI-Richtlinie
- [`docs/BACKLOG.md`](docs/BACKLOG.md): offene Funktionen
- [`ROADMAP.md`](ROADMAP.md) und [`TODO.md`](TODO.md): Verlauf und Planung

## Lizenz

[MIT](LICENSE). Die Phosphor-Icons stehen ebenfalls unter MIT, siehe
[`assets/fonts/phosphor`](assets/fonts/phosphor).
