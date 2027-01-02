<div align="center">

# backtext

**Bot-freies Meeting-Gedächtnis, stiller Desktop-Kontext & lokaler MCP-Server für macOS (Apple Silicon).**

[![Release](https://img.shields.io/github/v/release/LukaAsceric/backtext?style=flat-square&color=2F6B53)](https://github.com/LukaAsceric/backtext/releases/latest)
[![Platform](https://img.shields.io/badge/macOS-Apple%20Silicon%20(M1%E2%80%93M5)-18181B?style=flat-square&logo=apple&logoColor=white)](https://github.com/LukaAsceric/backtext/releases)
[![Stack](https://img.shields.io/badge/Tauri%20v2-Rust%20%C2%B7%20Swift%20%C2%B7%20React-B85838?style=flat-square)](https://v2.tauri.app)
[![Security](https://img.shields.io/badge/Storage-SQLCipher%20AES--256-2F6B53?style=flat-square)](#sicherheit--datenschutz)
[![MCP](https://img.shields.io/badge/MCP-10%20Tools%20%28stdio%20%2B%20HTTP%29-4F6D8A?style=flat-square)](#mcp-server-f%C3%BCr-claude-cursor--ki-agenten)
[![License](https://img.shields.io/badge/License-MIT-64748B?style=flat-square)](LICENSE)

</div>

---

**`backtext`** (*background* + *context*) ist eine Local-First **macOS-Desktop-App** auf Basis von **Tauri v2, Rust, nativem Swift und React/TypeScript**. Sie verbindet das ruhige, bot-freie Meeting-Erlebnis von **Granola** mit dem kontinuierlichen Hintergrund-Arbeitsgedächtnis von **Littlebird** — AES-256-verschlüsselt auf deinem Mac und direkt ansprechbar für deine KI-Agenten via **Model Context Protocol (MCP)**.

<p align="center">
  <img src="docs/screenshots/meeting-dark.png" alt="backtext Meeting-Workspace im Dark Mode mit KI-Notizen, klickbaren Transkript-Referenzen und Action Items" width="100%" />
</p>

<details>
<summary><strong>Weitere Screenshots ansehen (Rich Notepad mit Bildern &amp; Heute-Dashboard)</strong></summary>
<br />
<p align="center">
  <img src="docs/screenshots/notepad-rich-light.png" alt="backtext Rich Notepad im Light Mode mit Auto-Listen, interaktiven Checkboxen und eingebetteten Bildern" width="100%" />
  <em>Granola-inspiriertes Rich Notepad ohne Editor-Ballast: automatische Listen &amp; Checkboxen, Bilder per ⌘V / Drag &amp; Drop und Live-Aufnahme im Fokus-Modus.</em>
</p>
<br />
<p align="center">
  <img src="docs/screenshots/today-dark.png" alt="backtext Heute-Dashboard mit Kalender-Briefings und Hintergrund-Kontext-Episoden" width="100%" />
  <em>Heute-Dashboard: Automatische Vorbereitungs-Briefings für anstehende Termine, verdichtete Arbeits-Episoden und hybride Gedächtnissuche.</em>
</p>
</details>

---

## Highlights

| Bereich | Was `backtext` kann |
|---|---|
| **Bot-freie Meetings** | Nimmt Mikrofon + System-Audio direkt via `ScreenCaptureKit` & `AVAudioEngine` auf — **ohne Meeting-Bot**, ohne macOS-Audio-Ducking (100 % Gesprächslautstärke) und mit mehrstufigem Pure-Rust-Echo-Filter. Automatische Erkennung für Microsoft Teams (Desktop & Browser), Zoom, Google Meet & Webex. |
| **High-Accuracy-Metal-STT & CoreML `speakrs`** | Lokale **High-Accuracy-Metal-Engine** (`crispasr` mit Fluid Speech Pro, Parakeet Ultra, Cohere Transcribe 2B & Nemotron 3.5) + gebündeltes **`speakrs` (Apple CoreML)** für neuronale Sprechertrennung (pyannote community-1 + WeSpeaker ResNet34) am Ende jeder Aufnahme + optional Cloud-STT (**Deepgram Nova-3**, **Groq**, **OpenAI**, **OpenRouter**) und optionale **KI-Transkript-Korrektur** über dein Standard-LLM. |
| **Rich Notepad, KI-Notizen & Revisionen** | Ruhiges Notizblatt mit automatischer Formatierung (`- ` Listen, `1. ` Nummerierung, `[] ` Checkboxen, `## ` Titel), **Bild-Support via `⌘V` & Drag & Drop**, **KI-Notizen-Revisionen** (vollständige Versionshistorie mit Zeitstempel, KI-Modell, Vorschau & 1-Klick-Wiederherstellung), **automatischen Meeting-Titeln**, klickbaren **`[MM:SS]`-Transkript-Referenzen**, 3-stufiger Lesebreite, Ordnern, Serien-Verknüpfung & frei editierbaren **Templates** + **`/`-Recipes**. |
| **Kontext-Gedächtnis** | Stiller Hintergrund-Sensor (`AXUIElement`, `ScreenCaptureKit`, Apple `Vision` OCR, sichere Zwischenablage) mit **3-Stufen-Filter**: Privacy-Blocklisten (`1Password`, Banking, Privatfenster, `AXSecureTextField`), lokaler Secret-/PII-Scrubber (API-Keys, JWTs, IBANs, Kreditkarten) & `dHash`-Deduplizierung. |
| **Systemweites Voice Typing** | Flexible Auslöser (`Fn`, Modifier, Hold-to-Talk, `⌥⇧ D`) mit transparentem, **nicht-fokussierendem Diktat-HUD** in drei Modi (**Minimal**, **Radial** am Mauscursor, **Detailliert**), optionalem **Kontext-Diktat** (OCR + Vision), In-Process-CoreGraphics-Paste (`Word`, `Safari`, `Slack`, …) & konfigurierbarem KI-Feinschliff. [Screenshots →](#systemweites-voice-typing--diktat-hud) |
| **Suche, Export & Backup** | `⇧⌘F` durchsucht Meetings, Transkripte, KI-Notizen, Kontakte und Kontext. Notizen und Transkripte als Markdown oder PDF sichern, alle Daten als verschlüsseltes Backup, gelöschte Meetings 30 Tage im Papierkorb. |
| **Aufgaben, Zeitpläne & Import** | Aufgaben aus Meetings und Kontext, selbst angelegt oder bearbeitet, mit Fälligkeit. Recipes laufen nach Zeitplan. Audio- und Videodateien werden zu Meetings mit Transkript und KI-Notizen. |
| **Multi-LLM Router & Abo-CLIs** | Natives SSE-Streaming für **OpenRouter**, **PrimaLabs (Zero Data Retention)**, **Anthropic Claude**, **OpenAI**, **Google Gemini**, **DeepSeek**, **Mistral**, **xAI Grok**, **Groq**, **Cohere**, **Moonshot Kimi**, **Alibaba Qwen**, **Z.ai GLM**, **MiniMax**, **Together AI**, **Fireworks AI**, **Cerebras**, eigene Endpunkte (z. B. **Azure OpenAI**, **Amazon Bedrock**), lokales **Ollama** sowie bestehende **Abo-Modelle ohne API-Key** über die lokale **`claude`**, **`codex`** und **`agy`** (Antigravity) CLI. |
| **Hover-Assistent (`⌥ Space`)** | Minimalistisches, vor Bildschirmfreigaben geschütztes Overlay (`NSWindowSharingNone`) für schnelle Fragen mit Live-Fensterkontext, direkter Spracheingabe & `/`-*Recipes*. |
| **1-Klick In-App Auto-Updater** | Zeigt Release Notes direkt vor dem Update an, benachrichtigt bei neuen Versionen (abschaltbar), lädt Releases direkt in der App und bewahrt die offizielle **Apple-Developer-ID-Signatur**, sodass macOS-Berechtigungen dauerhaft erhalten bleiben. |

---

## Systemweites Voice Typing & Diktat-HUD

Das globale, nicht-fokussierende Diktat-HUD schwebt über jeder macOS-App und lässt sich wahlweise per **Gedrückt halten** oder **Antippen** auslösen (`Fn`, einzelne Modifier-Taste oder Shortcut wie `⌥⇧ D`; `Esc` bricht ab). Transkribiert wird lokal über Metal (`crispasr`) oder per Cloud-STT — optional mit eigenen KI-Feinschliff-Templates und **Kontext-Diktat** (Apple Vision OCR + Screenshot für Vision-LLMs, vorab vom lokalen Privacy Shield geprüft).

<table>
  <tr>
    <td width="50%" valign="top" align="center">
      <img src="docs/screenshots/dictation-minimal.png" alt="backtext Minimal-HUD im Dark Mode mit pulsierendem Punkt, animierter Wellenform und Abbrechen-Button" width="100%" />
      <br />
      <sub><strong>Minimal-HUD (Standard)</strong><br /><em>Kompakte Status-Pille mit animierter Wellenform und 1-Klick-Abbruch direkt über dem aktiven Fenster.</em></sub>
    </td>
    <td width="50%" valign="top" align="center">
      <img src="docs/screenshots/dictation-detailed.png" alt="backtext Detailliert-HUD im Dark Mode über Slack mit Live-Vorschau, Timer, STT-Engine und Feinschliff-Auswahl" width="100%" />
      <br />
      <sub><strong>Detailliert-HUD</strong><br /><em>Schwebende Karte mit Live-Transkript, Ziel-App, Engine-Anzeige, Timer und direkter Feinschliff-Umschaltung.</em></sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top" align="center">
      <img src="docs/screenshots/dictation-radial.png" alt="backtext Radial-HUD im Dark Mode über Mail mit hervorgehobenem Professionell-Segment und Kompass-Indikator" width="100%" />
      <br />
      <sub><strong>Radial-HUD (Mauscursor-Ring)</strong><br /><em>Erscheint direkt am Mauscursor: Zentrum für reines Diktat, Ring-Segmente für eigene Feinschliff-Templates (Halten: ziehen &amp; loslassen).</em></sub>
    </td>
    <td width="50%" valign="top" align="center">
      <img src="docs/screenshots/dictation-radial-context.png" alt="backtext Radial-HUD im Light Mode mit aktiviertem Screen-Kontext-Badge, sechs Template-Segmenten und Seitenwechsel 1/2" width="100%" />
      <br />
      <sub><strong>Radial-HUD · Kontext-Diktat &amp; Seitenwechsel</strong><br /><em>Optionaler Bildschirmkontext (<code>Screen</code>-Badge via OCR &amp; Vision) und automatischer Seitenwechsel (<code>1/2</code>) ab mehr als 6 Templates.</em></sub>
    </td>
  </tr>
</table>

---

## Architektur

```mermaid
flowchart LR
  subgraph macOS["macOS Native Layer (Apple Silicon)"]
    SW["backtext-macos-sensor (Swift)<br/>ScreenCaptureKit · Vision OCR · EventKit · Audio"]
    FFI["In-Process FFI (Rust)<br/>AXUIElement · CoreGraphics · Keychain"]
    WH["Bundled Metal crispasr &amp; CoreML speakrs<br/>lokale High-Accuracy-Transkription &amp; Sprechertrennung"]
  end

  subgraph Core["backtext Core Engine (Rust / Tauri v2)"]
    DL["Daemon Loop & 3-Stufen-Filter<br/>Privacy · Secret Scrubber · dHash"]
    DSP["Audio DSP & Voiceprints<br/>Pure-Rust Echo-Gate · 256-dim MFCC · CMVN"]
    AI["Hybrid AI Router<br/>OpenRouter · PrimaLabs · Claude · OpenAI · Gemini · DeepSeek · Mistral u. a. · Ollama"]
    DB[("SQLCipher AES-256 + FTS5 + Vektoren<br/>Single-Master-Key Vault")]
  end

  subgraph Surfaces["Oberflächen & Agenten"]
    UI["React 18 / TypeScript UI<br/>Overlay-Titelleiste · Rich Notepad · Hover · Diktat-HUD"]
    MCP["MCP Server (stdio & HTTP :39421)<br/>10 Tools · Governance · Audit-Log"]
  end

  SW --> DL
  FFI --> DL
  SW --> DSP
  DSP --> WH
  DL --> DB
  WH --> AI
  AI --> DB
  DB --> UI
  DB --> MCP
```

---

## Installation auf macOS (Apple Silicon M1–M5)

1. Lade unter [**GitHub Releases**](https://github.com/LukaAsceric/backtext/releases/latest) die aktuelle **`backtext_<Version>_macos_arm64.dmg`** herunter (z. B. `backtext_1.8.9_macos_arm64.dmg`). Alternativ gibt es dort die `.app.zip` sowie die eigenständige `backtext-mcp-macos-arm64`-Binary.
2. Ziehe **`backtext.app`** in deinen `/Applications`-Ordner (`backtext-mcp`, `backtext-macos-sensor`, die Metal-STT-Engine `crispasr` sowie die CoreML-Sprechertrennung `speakrs` sind bereits vollständig integriert).
3. Starte `backtext` direkt per Doppelklick. Die App und die `.dmg` sind seit v1.8.1 offiziell mit **Apple Developer ID** signiert und notarisiert, ein Gatekeeper-Hilfsskript oder `xattr -cr` ist nicht mehr nötig (auch auf MDM-verwalteten Firmengeräten).
4. Beim ersten Start führt dich der **Setup-Guide** durch macOS-Berechtigungen, KI-Anbieter, Spracherkennung und Voice Typing (jederzeit erneut startbar unter **Einstellungen → System**).
5. **Updates** installierst du per **1 Klick direkt in der App**. Der Updater bewahrt die Developer-ID-Signatur, sodass *Bedienungshilfen*, *Bildschirmaufnahme*, *Mikrofon* und *Kalender* freigegeben bleiben.

---

## MCP-Server für Claude, Cursor & KI-Agenten

`backtext` startet automatisch einen lokalen **Streamable-HTTP MCP-Server** auf `http://127.0.0.1:39421/mcp` und liefert zusätzlich die eigenständige `stdio`-Binary `backtext-mcp` mit. Alle 10 Tools lassen sich unter **Einstellungen → MCP & Datenschutz** feingranular steuern und live im Inspector testen:

`get_live_context` · `search_memory` · `list_meetings` · `get_meeting_context` · `get_meeting_transcript` · `get_meeting_screenshots` · `get_person_dossier` · `get_project_context` · `get_user_profile` · `remember_agent_insight`

### Cursor / Windsurf (`.cursor/mcp.json`)
```json
{
  "mcpServers": {
    "backtext": {
      "url": "http://127.0.0.1:39421/mcp"
    }
  }
}
```

### Claude Code CLI
```bash
HTTP_TOKEN="$(tr -d '\r\n' < "$HOME/.backtext-data/http.token")"
claude mcp add --transport http backtext http://127.0.0.1:39421/mcp \
  --header "Authorization: Bearer $HTTP_TOKEN"
```

### Claude Desktop (`claude_desktop_config.json`)
Kopiere die fertige `stdio`-Konfiguration direkt mit einem Klick in **Einstellungen → MCP & Datenschutz**.

---

## Sicherheit & Datenschutz

- **Local-First & AES-256 at Rest:** Alle Meetings, Transkripte, Notizen, Voiceprints und Kontext-Episoden werden lokal in einer mit **SQLCipher (AES-256)** verschlüsselten SQLite-Datenbank gespeichert.
- **Maximal 1× Schlüsselbund-Abfrage:** `backtext` verwaltet nur einen einzigen Master-Key (`db_master_key`) im macOS-Schlüsselbund; alle API-Keys werden in einem `0600`-geschützten AES-256-GCM-Tresor (`BTKV3`, HKDF-SHA-256 Domain-Separation) abgelegt.
- **Authentifizierte lokale HTTP-/MCP-Endpunkte:** Die lokale Bridge auf `127.0.0.1:39421` prüft `Host`-Header sowie striktes Loopback-CORS und verlangt für `/mcp`, `/api/invoke/*` und `/api/events` einen konstanten `Authorization: Bearer <token>`-Abgleich (`$HOME/.backtext-data/http.token`, Modus `0600`).
- **Strikte CSP & Offline-Font-Stack:** Tauri erzwingt eine restriktive Content Security Policy ohne externe Font-CDNs oder `unsafe-eval`.
- **Anonyme Nutzerzahlen, abschaltbar:** Release-Builds zählen höchstens einmal im Monat mit, wie viele Installationen es pro Land gibt. Übertragen werden nur der Monat und ob die Installation neu ist, keine Kennung und keine Inhalte. Das Land ergibt sich aus der IP-Adresse, die nicht gespeichert wird. Abschalten unter *Einstellungen → System & Updates*.
- **Lokaler Privacy-Shield vor jedem Write:** Passwortmanager (`1Password`, `Bitwarden`, `Keychain`), `AXSecureTextField`, Inkognito-/Privatfenster sowie erkannte API-Keys, JWTs, PEM-Blöcke, IBANs und Kreditkarten werden lokal herausgefiltert bzw. geschwärzt.

---

## Lokale Entwicklung

Voraussetzungen auf macOS (Apple Silicon): **Rust** (`rustup`), **Node.js 22+**, **pnpm**, **Xcode Command Line Tools** (`swiftc`).

```bash
git clone https://github.com/LukaAsceric/backtext.git
cd backtext
pnpm install

# Nativen macOS-Sensor kompilieren (für echte Audio-/OCR-/EventKit-Signale)
mkdir -p macos-sensor/build
swiftc -O -target arm64-apple-macos13.0 macos-sensor/Sources/main.swift \
  -framework AppKit -framework ApplicationServices -framework CoreGraphics \
  -framework CoreAudio -framework CoreMedia -framework AVFoundation \
  -framework Vision -framework EventKit -framework ScreenCaptureKit \
  -o macos-sensor/backtext-macos-sensor

# Desktop-App im Dev-Modus starten
pnpm tauri dev
```

### Tests ausführen
```bash
cargo test --workspace
pnpm run typecheck && pnpm run test && pnpm run lint && pnpm run build
```

---

## Lizenz

MIT © [Luka Asceric](https://github.com/LukaAsceric)
