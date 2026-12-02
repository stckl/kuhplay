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

**Feedbacks:** Cue läuft / spielt / pausiert / hat Status …, disarmed, ist Standby, Playhead steht auf Cue, Restzeit unter …, irgendein Cue läuft / pausiert, Show-Mode, Testgrid, Vollbild, Timecode läuft / steht, verbunden / keine Verbindung.

**Variablen**
- Show, Cart, Show-Mode, Anzahl Cues und Carts
- Playhead (Nummer, Name, Position x/y), Standby-Cue, Cue danach
- Laufende Cues; aktueller Cue mit verstrichener Zeit, Restzeit, Dauer, Fortschritt in %
- Pro Cue: Status, verstrichen, Restzeit (`cue_5_1_remaining` für Cue 5.1)
- Timecode-Eingang: Zeit, Bildrate, Status (läuft / steht / kein Signal)
- Testgrid, Video-Ausgabe, letztes Ereignis, letzter Fehler

Laufzeiten werden zwischen den Status-Meldungen der App (mind. 1×/s) im Modul weitergezählt.

Testgrid, Playhead setzen, Vollbild, HTML-Daten und Timecode-Anzeige brauchen KuhPlay ab 0.1.13.

Der Port hat keine Anmeldung. Nur in einem geschützten Netz verwenden.
