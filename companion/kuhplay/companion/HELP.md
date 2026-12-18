## KuhPlay

Steuert KuhPlay über TCP. In KuhPlay ist der Companion-Port standardmäßig 9999 aktiv.

**Konfiguration:** IP-Adresse des KuhPlay-Rechners und TCP-Port.

**Aktionen**
- Playback: GO, Panic, Pause All, Resume All, Pause/Resume umschalten, Reset
- Cues (Auswahl aus der geöffneten Show oder eigene Nummer): GO Cue … (springen und starten), Stop, Pause, Fortsetzen, Start/Pause umschalten, Start/Stop umschalten, Arm/Disarm (setzen oder umschalten), Playhead auf Cue setzen (ohne Start)
- Show-Mode setzen oder umschalten
- Testgrid an/aus/umschalten – alle Ausgänge oder ein bestimmter
- Playout: Vollbild an/aus/umschalten, nur Vorschau
- HTML: JSON-Daten oder einen einzelnen Wert (Feld = Wert) an einen laufenden HTML-Cue senden, Data-Cue senden – Companion-Variablen sind erlaubt
- Timecode-Generator (LTC/MTC-Ausgang): Start, Stop, Start/Stop umschalten, Reset, auf Wert setzen (Companion-Variablen erlaubt)

**Feedbacks:** Cue läuft / spielt / pausiert / hat Status …, disarmed, ist Standby, Playhead steht auf Cue, Restzeit unter …, irgendein Cue läuft / pausiert, Show-Mode, Testgrid, Vollbild, Timecode-Eingang läuft / steht, Timecode-Ausgang läuft / steht, verbunden / keine Verbindung.

**Variablen**
- Show, Cart, Show-Mode, Anzahl Cues und Carts
- Playhead (Nummer, Name, Position x/y), Standby-Cue, Cue danach
- Laufende Cues; aktueller Cue mit verstrichener Zeit, Restzeit, Dauer, Fortschritt in %
- Pro Cue: Status, verstrichen, Restzeit (`cue_5_1_remaining` für Cue 5.1)
- Timecode-Eingang: Zeit, Bildrate, Quelle (LTC/MTC/OSC/GEN), Status (läuft / steht / kein Signal)
- Timecode-Ausgang: Zeit, Bildrate, aktive Ausgänge (LTC/MTC), Status (läuft / steht)
- Alle Bildraten inkl. 23,976, 29,97 und Drop-Frame (`HH:MM:SS;FF`)
- Testgrid, Video-Ausgabe, letztes Ereignis, letzter Fehler

Laufzeiten werden zwischen den Status-Meldungen der App (mind. 1×/s) im Modul weitergezählt.

Testgrid, Playhead setzen, Vollbild, HTML-Daten und Timecode-Anzeige brauchen KuhPlay ab 0.1.13; Timecode-Ausgang, Generator-Steuerung und exakte Drop-Frame-Anzeige ab 0.1.15.

Der Port hat keine Anmeldung. Nur in einem geschützten Netz verwenden.
