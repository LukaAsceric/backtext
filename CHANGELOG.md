# Changelog

Alle wesentlichen Änderungen pro Version von **backtext**. Der Release-Workflow liest beim Merge auf `main` automatisch den passenden `## vX.Y.Z`-Abschnitt für die GitHub Release Notes aus.

## v1.8.4 — 1-Klick-Rückgängig für Sprecher-Merges, Abschnitts-Zuordnung & Stimmprofil-Reset

- **1-Klick-„Rückgängig“ für Sprecher-Merges:** Vor jedem manuellen Zusammenführen sowie vor jedem automatischen Namens-Merge speichert backtext einen vollständigen Vorher-Snapshot (Teilnehmer, alle ursprünglichen Transkript-Zuordnungen, Cluster-Stimmprofile und Personen-Voiceprint). Ein versehentlicher Merge lässt sich sowohl direkt im **Teilnehmer-Popover** als auch oben im **Transkript-Tab** jederzeit verlustfrei rückgängig machen.
- **Einzelne Transkript-Abschnitte umhängen:** Beim Klick auf ein Sprecher-Badge im Transkript kannst du jetzt zwischen **„Gesamter Sprecher“** und **„Nur dieser Abschnitt“** (inkl. 1-Klick-**„→ Ich“**) umschalten. Einzelabschnitte lassen sich so einer anderen Person zuweisen, ohne gespeicherte Stimmprofile zu verändern — auch für fälschlich zugeordnete „Ich“-Abschnitte.
- **„Stimmprofil zurücksetzen“ unter *Personen & Projekte*:** Neuer Button direkt neben dem Voiceprint-Status einer Person, der nur das gelernte Stimmprofil zurücksetzt und alle Kontaktdaten sowie die gesamte Meeting-Historie vollständig erhält.

## v1.8.3 — High-Accuracy-Fokus, Live-Feinschliff im Diktat-HUD, Privacy-Ausnahmen & neues MCP-Audit-Log

- **Whisper.cpp (Apple Metal) entfernt:** Lokale Transkription nutzt jetzt durchgehend die deutlich stärkere **High-Accuracy-Metal-Engine** (Fluid Speech Pro, Parakeet Ultra, Cohere Transcribe 2B & Nemotron 3.5). Bestehende `local_whisper`-Konfigurationen werden beim Laden automatisch migriert; `whisper-cli` & `whisper-server` wurden aus Einstellungen, Setup-Guide, Updater und macOS-Bundle entfernt (Cloud-STT via OpenAI/Groq/Deepgram/OpenRouter bleibt unverändert verfügbar).
- **Aufgeräumte Spracherkennung:** Der nicht abschaltbare Unterpunkt „Stimmprofile (CoreML)“ sowie die dadurch überflüssige Unter-Tab-Leiste unter **Einstellungen → Spracherkennung** wurden entfernt.
- **Setup-Guide mit „Später“-Wiedervorlage:** Der Setup-Guide öffnet sich beim ersten Start automatisch; ein Klick auf **„Später“** schließt ihn nur für die aktuelle Sitzung, sodass er beim nächsten App-Start erneut startet (über **„Nicht mehr zeigen“** oder **„Fertig“** dauerhaft ausblendbar). Aus der linken Navigationsleiste entfernt — jederzeit startbar unter **Einstellungen → System**.
- **Feinschliff-Stil direkt im Diktat-Pop-Up (auch während der Aufnahme):** Im schwebenden Diktat-HUD (und im Web-Fallback) lässt sich der gewünschte Stil (`Aus`, `Minimal`, `Klar`, `Stichpunkte` und ggf. `Eigener`) jetzt elegant mit einem Klick direkt vor oder **während der laufenden Sprachaufnahme** umschalten, ohne den Fokus in der aktiven App zu verlieren.
- **Privacy Shield „Alle Apps, mit Ausnahmen“:** Zeigt in den Listen *Apps* und *Websites* jetzt explizit nur noch die ausgeschlossenen Ausnahmen an. Neue Ausnahmen lassen sich per 1-Klick-Schnellauswahl unter **+ Ausnahme hinzufügen** oder direkt über die Suchleiste hinzufügen.
- **Neugestaltetes MCP-Audit-Log:** Ersetzt die überlaufende Tabelle durch einen klaren, strukturierten 2-Zeilen-Audit-Feed mit kontrastreichem Tool-Badge, einzeiligem Client-/Transport-Tag, rechtsbündiger Latenz/Zeit/Status-Anzeige, allen Protokolleinträgen und Klick zum Aufklappen langer Abfragen.

## v1.8.2 — Zuverlässige Meeting-Ende-Erkennung, Teams Screen-Captures & Sprecher-Merge

- **Zuverlässige Meeting-Ende-Erkennung:** Behebt zwei Bugs, durch die Aufnahmen nach Meeting-Ende weiterliefen (`observe_audio_environment` überschreibt die CoreAudio-Prozessprüfung nicht mehr mit dem eigenen Mikrofon-Stream, und der Daemon-Loop pausiert bei Idle/gesperrtem Bildschirm nicht mehr die Meeting-Ende-Erkennung). Zusätzlich werden macOS-Audio-Systemdaemons ignoriert, Browser-Tab-Checks auf tatsächlich mikrofon-aktive Browser beschränkt und beendete Calls auch bei laufenden Hintergrund-Audio-Apps sauber nach 30 Sek. beendet.
- **Teams Screen-Captures (Desktop, Browser & Web-App/PWA):** Erfasst gezielt das aktive Teams-Meeting-, Browser- oder PWA-Fenster (sowie Zoom, Meet, Webex & Slack Huddle) per 3-stufigem ScreenCaptureKit — auch wenn du in `backtext` Notizen schreibst oder passiv zusiehst, inkl. optionalem **„Jetzt erfassen“**-Button im Live-Meeting.
- **Doppelte Sprecher zusammenführen:** Wenn eine reale Person in mehrere Sprecher-Cluster aufgeteilt wurde, verschmelzen diese jetzt automatisch beim Zuweisen desselben Namens — oder per neuem **Zusammenführen-Button** im Teilnehmer-Popover (auch für anonyme Cluster wie `Sprecher 2 → Sprecher 1` oder `→ Ich`). Transkript-Blöcke, Sprechzeiten und Stimmprofile (Voiceprints) werden sauber zusammengeführt.
- **Klarerer Reiter „Screen-Captures“:** Der bisherige Reiter „Folien“ auf der Meeting-Detail-Seite heißt jetzt **Screen-Captures** (EN: *Screen Captures*), passend zu geteilten Bildschirmen, Live-Demos und Präsentationen.
- **Strikter Datums- & Uhrzeit-Abgleich für geplante Termine:** Automatisch gestartete Aufnahmen werden nur noch dann einem geplanten Kalender-Termin (EventKit & ICS) zugeordnet, wenn Datum und Startzeit innerhalb einer engen Toleranz (`-10 Min.` bis `+15 Min.`) liegen und der Termin noch läuft (keine Zuordnung zu ganztägigen Blockern oder Terminen anderer Tage/Uhrzeiten).
- **Aufgeräumte Berechtigungen:** Der seit der offiziellen Apple-Developer-ID-Signierung & Notarisierung überflüssige Punkt „App neu signieren“ wurde aus **Einstellungen → System → Berechtigungen** entfernt.

## v1.8.1 — Apple Developer ID Signierung & Notarisierung (Gatekeeper- & MDM-kompatibel)

- **Offiziell von Apple signiert & notarisiert:** Sowohl `backtext.app` (inkl. aller eingebetteten Helfer-Binaries `backtext-macos-sensor`, `backtext-mcp`, `whisper-cli`, `whisper-server` & `crispasr`) als auch die `.dmg` sind jetzt mit Apple **Developer ID Application**, Hardened Runtime und Apple Notarization + Stapling versehen.
- **Direkter Start auch auf Firmengeräten (MDM):** Kein Gatekeeper-Hilfsskript und kein „Dennoch öffnen“ mehr nötig — `backtext.app` einfach nach `/Applications` ziehen und direkt starten.
- **Dauerhafte macOS-Berechtigungen bei Updates:** Der 1-Klick-In-App-Updater erkennt und bewahrt die offizielle Apple-Developer-ID-Signatur beim Update, sodass Mikrofon-, Bildschirmaufnahme-, Bedienungshilfen- und Kalender-Freigaben dauerhaft erhalten bleiben.

## v1.8.0 — Interaktiver Setup-Guide, Live-Granola-Import & schnelleres Voice Typing

- **Interaktiver Setup-Guide:** Geführte 7-Schritte-Tour mit Live-Statuserkennung für offene Einrichtungsschritte (macOS-Berechtigungen, KI-Anbieter, Spracherkennung, Voice Typing, Stimmprofil & Meetings), automatischer Navigation zum jeweiligen Zielbereich, nicht-blockierendem Spotlight-Highlight und direkten Aktions-Buttons. Beim ersten Start automatisch aktiv und jederzeit über die Sidebar (**Setup-Guide**) oder **Einstellungen → System** abrufbar.
- **Granola-Import mit Live-Status & korrekter Feldzuordnung:** Läuft komplett im Hintergrund ohne UI-Freeze, zeigt Live-Fortschritt (Prozentbalken, aktueller Meeting-Titel, Zähler) und mappt offizielle Granola-CSV-Spalten (`document_title`, `document_created`, `document_summary`, `document_transcript`, `people`), PostgreSQL-Zeitstempel, `cache-v3.json`-Kalenderdaten sowie Multi-Speaker-Transkripte zuverlässig.
- **Blitzschnelles Löschen von Meetings:** Indexierte FTS5-`rowid`-Löschung in einer einzigen SQLite-Transaktion, Hintergrund-Bereinigung von Audio-Ordnern und sofortiges optimistisches UI-Update reduzieren die Löschdauer von mehreren Sekunden auf wenige Millisekunden.
- **Kürzere STT-Startlatenz & geschützte Zwischenablage:** Ein vorgewärmter `dictation-daemon` (ohne aktives Mikrofon im Leerlauf), ein 512-Frame-Audio-Tap und sofortiger Capture-Start verkürzen die Zeit bis zur Aufnahme deutlich. Beim Einfügen sichert `clipboard-guard` alle `NSPasteboardItem`-Datentypen (Text, Bilder, Dateien, RTF/HTML), markiert Voice-Typing-Text als transient und stellt die originale Zwischenablage exakt wieder her.
- **Meeting-UX verfeinert:** Neue Built-in-Vorlage **„Ausführliches Meeting“**, Anzeige der **Meeting-Dauer** statt der Segmentanzahl in der Meetingliste und bereinigte Versions-Verlauf-Leiste (nur noch der `Verlauf (N)`-Button).

## v1.7.0 — Aufgeräumte Einstellungen, Flexible Shortcuts & Sprecher-Combobox

- **Komplett neu strukturierte Einstellungen mit klarer Zwischenebene:** Gruppierte Navigation (**KI & Sprache**, **Aufnahme & Schutz**, **System & Agenten**) mit klaren Unter-Tabs pro Bereich.
- **Flexible Shortcuts inkl. Doppelklick-Modifier & Push-to-Talk:** Modifier-Auslöser (`2× ⌥ Option`, `⌥ Option`, `2× ⌘ Command`, `2× ⌃ Control`, `Fn`), Live-Tasten-Recorder und umschaltbarer Toggle-/Hold-Modus via nativem macOS `CGEventTap`.
- **Intuitive Sprecher-Zuordnung per Such- & Anlage-Combobox:** Durchsuchbare Combobox im Teilnehmer-Popover und direkt auf Sprecher-Badges im Transkript.
