# Changelog

Alle wesentlichen Änderungen pro Version von **backtext**. Der Release-Workflow liest beim Merge auf `main` automatisch den passenden `## vX.Y.Z`-Abschnitt für die GitHub Release Notes aus.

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
