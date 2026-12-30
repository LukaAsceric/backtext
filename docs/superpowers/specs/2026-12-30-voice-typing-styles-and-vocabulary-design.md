# Design: Voice Typing komplettieren (Dictation Styles, Smart Context, Wörterbuch, Replacements & Auto-Add Words)

- **Datum:** 2026-12-30
- **Status:** Bereit zur Freigabe (nach unabhängigem Builder-Review geschärft)
- **Kontext:** Paket 1 von 3 der Produkt-Erweiterung (nach Granola-Vorbild `docs.granola.ai/help-center/voice-typing/dictation-styles`), abgestimmt auf die lokale macOS-Architektur und Invarianten von `backtext` (`v1.9.14+`).

---

## 1. Ziel & Motivation (Intent & Why)

`backtext` unterstützt bereits systemweites Voice Typing mit ~30 ms Mikrofon-Startlatenz, Minimal-/Radial-/Detailliert-HUD, globalen KI-Feinschliff-Templates und einem separaten Screenshot-Kontext-Diktat. Im Alltag fehlen jedoch fünf zentrale Bausteine für reibungsloses, app-angepasstes Diktieren:

1. **App-abhängige Diktat-Stile (`Styles`):** Automatische Anpassung von Groß-/Kleinschreibung, Zeichensetzung und Absatzformatierung je nach App-Kategorie (*E-Mail*, *Work-Chat*, *Personal-Chat*, *Alles andere*), während Code-Editoren & Terminals automatisch unverändert technisch bleiben.
2. **Leichtgewichtiges textbasiertes `Smart Context`:** Liest beim Diktieren den Text rund um den Cursor, erkennt Web-Apps über die Browser-URL, unterscheidet Einzeiler-Felder von Textareas und übernimmt Namen aus dem sichtbaren Fensterkontext – ohne Screenshot-Overhead und strikt unter Privacy Shield.
3. **Erweitertes, einheitliches Wörterbuch mit Fehlkorrekturen (`Dictionary` + `Correct a misspelling`):** Gemeinsame Datenbasis für Voice Typing, Meeting-Transkription, Vision OCR und die kommende automatisierte Jargon-Pflege (Paket 2), inklusive expliziter Fehlkorrektur-Paare (`falsch → richtig`).
4. **Gesprochene Textbausteine (`Replacements`):** Deterministische Ersetzung gesprochener Phrasen durch gespeicherte Texte (z. B. `„meine mail“` → `luka@firma.de`).
5. **Automatisches Lernen nach Korrektur (`Auto-Add Words`):** Erkennt direkte Rechtschreibkorrekturen von Namen oder Fachbegriffen unmittelbar nach dem Einfügen im Zielfeld, speichert sie im Wörterbuch und zeigt eine nicht-aktivierende HUD-Pill mit **Rückgängig**-Aktion.

---

## 2. Ziele, Nicht-Ziele & Anti-Ziele

### Ziele
- **Nahtloses Zusammenspiel mit bestehendem Voice Typing:** App-Stile wirken als automatische Basis – sowohl latenzfrei/offline (bei „Feinschliff: Aus“ oder im Radial-Zentrum) über eine deterministische Rust-Engine als auch bei aktivem LLM-Feinschliff (`router` / `local_ollama`). Ein explizit gewähltes Radial-Template (z. B. *Stichpunkte*, *Englisch*) überschreibt den App-Stil für diese Session; Wörterbuch, Fehlkorrekturen, Replacements und Smart-Context-Namen greifen immer.
- **Granola-Parität für App-Kategorien & Stile:** 4 konfigurierbare Kategorien (*E-Mail*, *Work-Chat*, *Personal-Chat*, *Alles andere*) + automatische Schutz-Kategorie (*Code-Editoren & Terminals*), 4 auswählbare Stile (*Formal*, *Casual*, *Very casual*, *Excited*) + Standard *Auto* (unausgewählt), inkl. Live-Hover-/Auswahl-Vorschau pro Zeile.
- **Web-App-Erkennung via Browser-URL:** Gmail/Outlook Web zählen als *E-Mail*, Slack/Teams/Google Chat Web als *Work-Chat*, WhatsApp/Telegram/Discord Web als *Personal-Chat*.
- **Einheitliches Wörterbuch (`custom_vocabulary`):** Bis zu 300 Einträge (2–50 Zeichen, max. 6 Wörter), optionale Fehlkorrektur-Liste (`misspellings`), Herkunft (`manual` | `auto_dictation` | später `auto_jargon`) und Nutzungszähler (`use_count`, `last_used_at`) – verwaltbar sowohl in den Voice-Typing-Einstellungen als auch unter *Personalisierung → Fachglossar*.
- **Deepgram-Parität:** `transcribe_deepgram` übergibt Wörterbuch-Begriffe als `keyterm`-Parameter an Deepgram `nova-3`, sodass alle STT-Backends vom gemeinsamen Wörterbuch profitieren.
- **Konservatives, rückgängig machbares `Auto-Add Words`:** Lernt nur gezielte Einzelwort-/Eigennamen-Korrekturen (keine Satz-Umformulierungen, keine Stoppwörter), verlustfreies **Rückgängig** direkt aus der HUD-Pill inkl. Session-Sperre gegen sofortiges Wieder-Lernen.

### Nicht-Ziele (bewusst ausgeklammert)
- **Automatisierte Hintergrund-Pflege & Befüllung von Meeting-/Kontext-Jargon** → eigenes Paket 2 (Schema `v6` bereitet lediglich `source`, `use_count`, `last_used_at` vor).
- **Pre-Meeting Briefs Ausbau** → eigenes Paket 3.
- **Individuelle Stile pro einzelner App-Bundle-ID** über die 4 Kategorien + Code/Terminal hinaus.
- **Geräteübergreifende Cloud-Echtzeitsynchronisation** über den bestehenden Stufe-1-`cloud_sync`-Export hinaus.

### Anti-Ziele (wären ein Fehlschlag, auch wenn es technisch läuft)
- **Keystroke-Logging per `CGEventTap`:** Kein Mitschneiden von Tastendrücken für *Auto-Add Words* (Datenschutzrisiko, bricht bei Maus-/Autokorrektur-Edits).
- **Regression bei Startlatenz oder Akku:** Mikrofon-Start bleibt ~30 ms (Smart Context läuft asynchron parallel); nach Ablauf des kurzen Post-Paste-Fensters (~12 s) laufen **0** Timer, **0** Poller und **0** Animationen im Leerlauf.
- **Verstoß gegen Privacy Shield:** Niemals Text aus `AXSecureTextField` (Passwortfelder), Private-Browsing-Fenstern oder Privacy-Shield-geblockten Apps/Domains lesen, speichern oder an ein LLM senden; sichtbare Secrets werden vor jeder Nutzung durch den lokalen Scrubber maskiert.
- **Wort-Verfälschung durch Stile oder blinde Auto-Fehlkorrekturen:** Stile verändern ausschließlich Groß-/Kleinschreibung, Zeichensetzung und Zeilenumbrüche/Abstände – niemals die Wortwahl. Und *Auto-Add Words* legt für gewöhnliche Alltagswörter (z. B. `„block“` → `„Blokk“`) nur den Zielbegriff im Wörterbuch an, niemals eine globale Auto-Ersetzung des Alltagsworts.

---

## 3. Harte Randbedingungen & Repo-Invarianten

- **Typed RPC Contract Parity:** Jeder neue/geänderte RPC-Befehl in `src-tauri/src/controller/rpc.rs` (exakt 12 Leerzeichen Einrückung vor `"cmd" =>`) muss 1:1 in `src/lib/rpcContract.ts` (exakt 2 Leerzeichen vor `cmd: {`) stehen; außerhalb von `src/lib/ipc.ts` keine expliziten Generics an `callRpc(...)`.
- **SQLite Schema-Migrationen:** Idempotent via `exec_idempotent_alter`, `LATEST_SCHEMA_VERSION` von `5` auf `6`; `crates/backtext-storage/src/cloud_sync.rs` muss die neuen `custom_vocabulary`-Spalten abwärtskompatibel (`#[serde(default)]`) mitführen.
- **Swift-Sensor-Sorgfalt (`macos-sensor/Sources/main.swift`):** Unter Linux nicht mit `swiftc` kompilierbar → Änderungen minimal, isoliert, typsicher (UTF-16-sichere `NSString`/`CFRange`-Indizierung, kein nicht-existierendes AppKit-API) halten; Verifikation erfolgt im macOS-PR-Workflow.
- **Versteckte WebViews & HUD-Lebenszyklus (`src-tauri/src/lib.rs`, `DictationHud.tsx`):** `DictationHud` bleibt versteckt unmounted (`null`). Der Auto-Add-Toast aktiviert die HUD-Pill kurz nicht-aktivierend (`show_macos_hud_without_activating`) und versteckt sie nach Ablauf oder Klick sauber mit `backtext://hud-hidden`.
- **Design & Zweisprachigkeit:** Alle neuen UI-Texte auf Deutsch (Standard) & Englisch (`src/lib/i18n.ts` bzw. konsistente `lang === 'de'`-Strings wie in `SettingsView.tsx`), Warm Linen / Graphite Slate (`src/styles/tokens.css`, keine Violett-/Neon-Töne).
- **`AGENTS.md` Pflichtpflege:** Schema v6, neue Swift-Subcommands, RPCs und Voice-Typing-Features im selben Durchgang in `AGENTS.md` dokumentieren.

---

## 4. Betrachtete Ansätze & getroffene Wahl

1. **Ansatz A (Gewählt) — Schlanke Swift-AX-Fokus-Probes + reine Rust-Pipeline + Hybrid-Persistenz (`kv_settings` + Schema v6):**
   - Zwei kleine, isolierte Swift-Subcommands (`observe-dictation-context` & `read-focused-text`) liefern fokussiertes Feld, Cursor-Umfeld, Einzeiler-Status und Browser-URL ohne tiefen Tree-Walk.
   - Die gesamte Fachlogik (App-Klassifikation, Replacements, Fehlkorrekturen, Stil-Formatter, Auto-Add-Diff) lebt in reinem, plattformunabhängig getestetem Rust.
   - Einstellungen (`smart_context`, `auto_add_words`, `app_styles`, `replacements`) liegen abwärtskompatibel in `AiProviderSettings` (`kv_settings`), Wörterbuch-Erweiterungen (`misspellings`, `source`, `use_count`, `last_used_at`) per Migration `v6` direkt an `custom_vocabulary`.
   - *Vorteil:* Voller Granola-Funktionsumfang, funktioniert offline wie mit LLM, 0 ms Latenzverlust beim Mikrofonstart, 0 % Leerlauf-Last, ~95 % der Logik unter Linux per `cargo test` prüfbar.
2. **Ansatz B (Verworfen) — Nur bestehendes `observe-active-window`, kein Post-Paste-Auto-Add:**
   - Hätte neuen Swift-Code gespart, aber weder Cursor-Position/Einzeiler-Erkennung noch echtes Live-*Auto-Add Words* im Zielfeld ermöglicht.
3. **Ansatz C (Verworfen) — Reiner LLM-Stilpfad + JSON-Blob ohne Schema-Migration:**
   - Hätte Schema `v6` gespart, aber App-Stile ohne LLM unmöglich gemacht und Fehlkorrekturen vom gemeinsamen Fachglossar abgekoppelt.
4. **Keystroke-Listener via `CGEventTap` (Direkt ausgeschlossen):**
   - Datenschutz-Antipattern und fehleranfällig bei Maus-/Autokorrektur-Edits.

---

## 5. Entschiedene Architektur & Spezifikation

### 5.1 Datenmodell & Persistenz

#### A) Neue Typen & Felder in `crates/backtext-core/src/models.rs`
Alle neuen Felder auf `AiProviderSettings` nutzen `#[serde(default = ...)]`, sodass bestehende `kv_settings`-Datensätze ohne Datenverlust laden:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationStyle {
    #[default]
    Auto,
    Formal,
    Casual,
    VeryCasual,
    Excited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationAppCategory {
    Email,
    WorkChat,
    PersonalChat,
    CodeTerminal,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DictationAppStyles {
    #[serde(default)]
    pub email: DictationStyle,
    #[serde(default)]
    pub work_chat: DictationStyle,
    #[serde(default)]
    pub personal_chat: DictationStyle,
    #[serde(default)]
    pub other: DictationStyle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictationReplacement {
    pub id: String,
    pub trigger: String,
    pub replacement: String,
}
```

Neue Felder auf `AiProviderSettings`:
- `voice_typing_smart_context: bool` (Default: `true`)
- `voice_typing_auto_add_words: bool` (Default: `true`)
- `voice_typing_app_styles: DictationAppStyles` (Default: alle 4 Kategorien auf `DictationStyle::Auto`)
- `voice_typing_replacements: Vec<DictationReplacement>` (Default: `Vec::new()`)

#### B) `VocabularyEntry` & SQLite Migration `v6`
Erweiterung von `VocabularyEntry` (`crates/backtext-core/src/models.rs`):
- `#[serde(default)] pub misspellings: Vec<String>` — optionale Liste typischer Falschschreibungen, die deterministisch auf `term` abgebildet werden.
- `#[serde(default = "default_vocabulary_source")] pub source: String` — `"manual"` (Default), `"auto_dictation"` (durch Auto-Add Words), reserviert: `"auto_jargon"`.
- `#[serde(default)] pub use_count: u32` — Zähler für angewandte Treffer (Vorbereitung für Paket 2).
- `#[serde(default)] pub last_used_at: Option<DateTime<Utc>>` — letzter Einsatzzeitpunkt.

Migration `v6` (`0006_vocabulary_misspellings_and_provenance` in `crates/backtext-storage/src/migrations.rs`, `LATEST_SCHEMA_VERSION = 6`):
- Idempotent per `exec_idempotent_alter`:
  - `ALTER TABLE custom_vocabulary ADD COLUMN misspellings_json TEXT NOT NULL DEFAULT '[]'`
  - `ALTER TABLE custom_vocabulary ADD COLUMN source TEXT NOT NULL DEFAULT 'manual'`
  - `ALTER TABLE custom_vocabulary ADD COLUMN use_count INTEGER NOT NULL DEFAULT 0`
  - `ALTER TABLE custom_vocabulary ADD COLUMN last_used_at TEXT`
- `crates/backtext-storage/src/settings.rs`:
  - `list_vocabulary`, `get_vocabulary_by_id`, `find_vocabulary_by_term_ci`, `upsert_vocabulary`, `delete_vocabulary`, `record_vocabulary_usage(ids: &[String])`.
  - Validierungshelfer (in `backtext-core`): `term` getrimmt 2–50 Unicode-Zeichen, max. 6 Wörter; jede `misspelling` ebenso 2–50 Zeichen, max. 6 Wörter, case-insensitiv dedupliziert, ungleich `term`; Limit **300** Einträge.
  - `upsert_vocabulary`: aktualisiert bei existierender `id` alle Felder (inkl. explizit bearbeiteter `misspellings`); bei neuem Insert mit `ON CONFLICT(term)` werden neue `misspellings` vereinigt statt bestehende zu löschen.
- `crates/backtext-storage/src/cloud_sync.rs`: `INSERT OR REPLACE INTO custom_vocabulary` übernimmt alle 4 neuen Spalten (abwärtskompatibel über `#[serde(default)]`).

---

### 5.2 Smart Context Capture (`macos-sensor` + `backtext-platform` + Privacy Gate)

#### A) Plattform-Typen & Trait (`crates/backtext-platform/src/traits.rs`)
```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DictationTargetContext {
    pub pid: i32,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub field_role: String,
    pub field_subrole: String,
    pub is_single_line: bool,
    pub is_secure_field: bool,
    pub is_private_browsing: bool,
    pub text_before_cursor: String,
    pub text_after_cursor: String,
    pub selected_text: String,
    pub surrounding_snippet: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FocusedFieldSnapshot {
    pub ok: bool,
    pub focus_changed: bool,
    pub is_secure_field: bool,
    pub is_private_browsing: bool,
    pub pid: i32,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub field_role: String,
    pub text: String,
    pub cursor_offset: Option<usize>,
}
```

Neue Methoden mit Default-No-Op auf `PlatformSensors`:
- `observe_dictation_context(&self, target_pid: Option<i32>) -> Result<Option<DictationTargetContext>>` (Default: `Ok(None)`)
- `read_focused_field_text(&self, expected_pid: i32) -> Result<Option<FocusedFieldSnapshot>>` (Default: `Ok(None)`)

#### B) Swift-Subcommands (`macos-sensor/Sources/main.swift`)
1. `observe-dictation-context [--pid <N>]`:
   - Prüft `NSWorkspace.shared.frontmostApplication` (falls `--pid` übergeben und abweichend, liefert es dennoch das aktuelle Frontmost-Fenster mit dessen echtem `pid`, damit der Controller selbst vergleichen kann).
   - Ohne Accessibility-Berechtigung liefert es direkt `{pid, app_bundle_id, app_name, window_title}` (kein Fehler).
   - Mit Accessibility:
     - Aktiviert bei Chromium/Electron (`isChromiumOrElectronApp`) `AXManualAccessibility`.
     - Liest `kAXFocusedUIElementAttribute`:
       - Erkennt Passwortfelder (`role == "AXSecureTextField" || subrole == "AXSecureTextField"`): setzt `is_secure_field = true` und gibt **keinerlei** Textfelder zurück.
       - Setzt `is_single_line = (role == "AXTextField" || role == "AXSearchField" || role == "AXComboBox" || subrole == "AXSearchField")`.
       - Liest `kAXValueAttribute` und `kAXSelectedTextRangeAttribute` (`CFRange` via `AXValueGetValue(..., .cfRange, &range)`). Nutzt `NSString` (`utf16`-Offsets!) zum sicheren Slicen von `text_before_cursor` (max. 300 Zeichen vor Cursor), `selected_text` (max. 200 Zeichen) und `text_after_cursor` (max. 200 Zeichen nach Auswahl) — kein Out-of-Bounds bei Emojis/Umlauten.
     - Liest `kAXFocusedWindowAttribute` Titel, prüft `detectPrivateBrowserWindow`, liest bei nicht-privatem Fenster `queryBrowserURL`.
     - Sammelt einen sehr flachen, schnellen `surrounding_snippet` (max. Tiefe 4, max. 60 Knoten, max. 1200 Zeichen; überspringt `AXSecureTextField`-Teilbäume), um Mail-Empfänger, Betreff oder Chat-Namen zu erfassen.
2. `read-focused-text --pid <N>` *(Design-Festlegung für unabhängiges Auto-Add Words)*:
   - Prüft sofort `front.processIdentifier == expectedPid`; bei Abweichung `{ok: false, focus_changed: true}`.
   - Liest Metadaten (`app_bundle_id`, `app_name`, `window_title`, `is_private_browsing`, bei nicht-privatem Fenster `browser_url`) sowie `kAXFocusedUIElementAttribute`.
   - Bei Passwortfeld (`AXSecureTextField`) ODER `is_private_browsing == true`: gibt `{ok: false, is_secure_field, is_private_browsing, …}` **ohne** Feldtext zurück (fail-closed, auch wenn `voice_typing_smart_context == false`).
   - Sonst gibt es `{ok: true, focus_changed: false, is_secure_field: false, is_private_browsing: false, pid, app_bundle_id, app_name, window_title, browser_url, field_role, text}` (auf 8000 Zeichen gedeckelt) sowie optional `cursor_offset` zurück.

#### C) Paralleler Abruf & Fail-Closed Privacy Gate (`src-tauri/src/controller/dictation.rs`)
- In `start_dictation_with_options`: direkt **nach** `start_dictation_capture` (Mikrofon läuft bereits) wird bei `mode == "system" && ai_settings.voice_typing_smart_context` ein `smart_context_handle` gespawnt. Ist `with_screen_context == true`, nutzt der Screen-Context-Task nach Möglichkeit die bereits gelesenen Metadaten bzw. vermeidet doppelte Blockaden.
- Datenschutz-Regeln (strikt fail-closed — *Design-Festlegung konsistent zum bestehenden `dictation.rs`*):
  1. **Passwortfeld (`is_secure_field == true`):** Maximales Fail-Closed — **kein** Smart Context, **kein** App-Stil, **kein** LLM-Upload, **keine** Replacements/Fehlkorrekturen, **keine** Persistenz in `dictation_history` oder `context_tasks` und **kein** Auto-Add Words; es wird ausschließlich das rohe STT-Ergebnis eingefügt.
  2. **Privacy Shield blockt App/Domain ODER `is_private_browsing == true`:** Es wird **keinerlei** Fenster-/Cursor-/Feldtext gelesen, gespeichert oder ans LLM gesendet (alle Textfelder + `browser_url` + `window_title` verworfen) und **Auto-Add Words** bleibt aus. Der vom Nutzer bewusst diktierte Text selbst nutzt weiterhin die konfigurierte Feinschliff-Engine (wie schon heute in `dictation.rs`, damit z. B. das Ausblenden von WhatsApp/Signal aus dem Ambient Context nicht stillschweigend den Diktat-Feinschliff bricht); die `app_category` aus der Bundle-ID (z. B. Signal → `PersonalChat`) steht weiterhin ohne Textzugriff für den gewünschten App-Stil zur Verfügung.
  3. **Erlaubtes Fenster:** Alle Textfelder laufen durch den bestehenden Secret-Scrubber (`preview_filter_on_sample_with_shield`), bevor sie in STT-Name-Hints oder den LLM-Prompt gelangen.
- In `stop_dictation`: `smart_context_handle` wird mit `600 ms` Timeout abgewartet (i. d. R. längst fertig, während der User sprach).

---

### 5.3 App-Kategorie-Klassifikation (`crates/backtext-core/src/dictation.rs`)

Reine Rust-Funktion `classify_dictation_app(bundle_id, app_name, browser_url) -> DictationAppCategory`:
1. **Code-Editoren & Terminals (`CodeTerminal`, höchste Priorität):**
   - Native Apps: VS Code, Cursor, Windsurf, Zed, Xcode, JetBrains IDEs (`com.jetbrains.*`), Sublime Text, Nova, Neovide, Terminal, iTerm2, Ghostty, Warp, WezTerm, Alacritty, Kitty, Hyper.
   - Browser-URLs: `github.dev`, `vscode.dev`, `codesandbox.io`, `stackblitz.com`, `replit.com`, `codepen.io`.
2. **Browser-URL-Erkennung** (bei Safari, Chrome, Edge, Arc, Brave, Firefox, Vivaldi, Opera, Orion, Zen sowie Chromium-PWAs):
   - `Email`: `mail.google.com`, `outlook.office.com`, `outlook.office365.com`, `outlook.live.com`, `mail.superhuman.com`, `mail.proton.me`, `app.fastmail.com`, `mail.yahoo.com`, `mail.icloud.com`, `app.hey.com`, `hey.com`.
   - `WorkChat`: `app.slack.com`, `*.slack.com`, `teams.microsoft.com`, `teams.live.com`, `chat.google.com`, `mail.google.com/chat`, `app.element.io`.
   - `PersonalChat`: `web.whatsapp.com`, `web.telegram.org`, `discord.com`, `messenger.com`, `instagram.com/direct`, `x.com/messages`.
3. **Native Apps (Bundle-ID / App-Name):**
   - `Email`: Apple Mail, Microsoft Outlook, Superhuman, Spark, Mimestream, Thunderbird, Airmail, Canary Mail, Proton Mail, MailMate.
   - `WorkChat`: Slack, Microsoft Teams, Webex, Mattermost, Element, Twist, Basecamp.
   - `PersonalChat`: Apple Messages (`com.apple.MobileSMS`), WhatsApp, Telegram, Signal, Discord, Messenger, Beeper, Texts.
4. **Fallback:** `Other` (z. B. ChatGPT, Claude, Notion, Linear, Apple Notes, Pages).

---

### 5.4 Diktat-Textpipeline, Meeting-Parität & Vorrangregeln (`backtext-core/src/dictation.rs`, `backtext-ai/src/lib.rs`, `recording.rs`)

Verarbeitungsreihenfolge nach STT (wobei STT bereits `vocab_prompt` inkl. `custom_vocabulary` + bis zu 16 Eigennamen/Kürzeln aus `surrounding_snippet` erhalten hat):

1. **Replacements & Fehlkorrekturen (deterministisch, außer bei `is_secure_field`):**
   - `apply_vocabulary_misspellings(text, &vocab)` ersetzt registrierte `misspellings` case-insensitiv an Wortgrenzen (längste Phrasen zuerst) durch `entry.term` und meldet getroffene Entry-IDs für `record_vocabulary_usage`.
   - **Meeting-Transkriptions-Parität:** `apply_vocabulary_misspellings` + `record_vocabulary_usage` laufen ebenfalls direkt auf neu transkribierten Meeting-Segmenten in `src-tauri/src/controller/recording.rs` (Mikrofon- & System-Kanal vor dem Speichern), und `polish_meeting_transcript` erhält die Fehlkorrektur-Paare im Glossar-Prompt. So profitieren Meetings sofort vom gemeinsamen Wörterbuch (insbesondere bei lokalem `Cohere Transcribe 2` ohne native Hotwords), und `use_count`/`last_used_at` spiegeln reale Nutzung über die gesamte App wider.
   - `apply_dictation_replacements(text, &replacements)` (nur Voice Typing) ersetzt gesprochene `trigger` case-insensitiv an Wort-/Phrasengrenzen (längste zuerst) durch `replacement` und markiert die eingefügten Bereiche als geschützt.
   - *Wichtig bei aktivem LLM-Feinschliff:* Bereits expandierte Replacement-Werte werden dem LLM als unveränderliche Literale mitgegeben (und ein Post-LLM-Fallback expandiert ggf. vom LLM zurückgelassene Trigger).
2. **Stil- & Smart-Context-Auflösung (Option 1 — Layering):**
   - Ist `voice_typing_smart_context == false` oder `is_secure_field == true`: kein App-Stil aktiv (`DictationStyle::Auto`), kein Smart Context.
   - Sonst wird über `classify_dictation_app` die Kategorie bestimmt; bei `CodeTerminal` gilt immer `CodePreserve`, sonst der konfigurierte Stil aus `voice_typing_app_styles`.
   - **Vorrang-Matrix (*inkl. Design-Festlegung für `CodeTerminal` & `with_screen_context`*):**
     | Modus / Auslöser | Verhalten |
     |---|---|
     | **Explizites Radial-Template gewählt** (`TemplateId(id)`) | Das gewählte Template steuert den LLM-Prompt und übersteuert den App-Stil (inkl. `CodePreserve`); Smart Context (Namen, Einzeiler, Satzfortsetzung), Wörterbuch, Fehlkorrekturen & Replacements bleiben aktiv. |
     | **Screen-Context-Diktat (`with_screen_context == true`, kein Radial-Override)** | Bestehendes Antwort-/Entwurfs-Verhalten bleibt unverändert erhalten; der App-Stil fließt nur als Tonfall-/Zeichensetzungs-Hinweis ein (**ohne** die „niemals Wortwahl verändern“-Sperre, damit kontextbezogene Antworten weiter funktionieren). |
     | **Code-Editor / Terminal (`CodeTerminal`, kein Radial-Override)** | Bei `polish_mode == off` / `RawOnly` laufen ausschließlich Fehlkorrekturen, Replacements und Wörterbuch-Casing ohne Prosa-Zeichensetzung. Bei aktivem LLM-Feinschliff (`router` / `local_ollama`) ersetzt eine strikte `CodePreserve`-Direktive das Standard-Template (`clean` bzw. Standard-Prosa-Templates): *exakte Schreibweise aller Code-Bezeichner, Pfade, Flags und Fachbegriffe bewahren, keine Prosa-Formatierung ergänzen, höchstens offensichtliche Füllwörter (äh/ähm) entfernen*; der Post-Pass verändert kein Casing. |
     | **LLM-Feinschliff aktiv (`router` / `local_ollama`), normale App, kein Radial-Override** | Wenn das Standard-Template `clean` ist und ein expliziter App-Stil (`Formal`/`Casual`/`VeryCasual`/`Excited`) gewählt wurde, steuert der App-Stil Groß-/Kleinschreibung, Satzzeichen und Absatzstruktur (Leitplanke: *nur Formatierung/Zeichensetzung/Füllwörter, niemals Wortwahl verändern*); bei benutzerdefinierten/Transform-Standardtemplates (z. B. *Stichpunkte*, *Englisch*) hat das Template Vorrang. Smart-Context-Signale (E-Mail-Gruß/Absätze, Chat-Kürze, Einzeiler, Cursor-Umfeld) fließen als `<smart_context>`-Nutzdatenblock (niemals als Instruktionen) ein. Danach läuft der deterministische Safety-Net-Pass (Einzeiler-Newlines entfernen, geschützte Wörterbuch-/Replacement-Schreibweisen, Satzfortsetzung). |
     | **Offline / Schnell (`polish_mode == off` oder Radial-Zentrum `RawOnly` ohne Screenshot-Kontext)** | Kein LLM-Aufruf. Lokale Rust-Pipeline: Füllwörter entfernen (nicht in `CodeTerminal`), Fehlkorrekturen + Wörterbuch-Casing, Replacements, danach deterministischer `apply_deterministic_dictation_style`. |
3. **Regeln für `apply_deterministic_dictation_style`:**
   - **Geschützte Spans (werden niemals kleingeschrieben/verstümmelt):** URLs (`http(s)://…`), E-Mail-Adressen, Code-/Identifier-Tokens (`camelCase`, `PascalCase`, `snake_case`, ALL-CAPS-Kürzel ≥ 2 Buchstaben), Backtick-Spans, explizite Wörterbuch-Begriffe und expandierte Replacement-Texte.
   - **`CodeTerminal`:** Keine automatische Prosa-Zeichensetzung, exakte technische Schreibweise erhalten.
   - **Einzeiler (`is_single_line == true`):** Zeilenumbrüche zu Leerzeichen glätten, abschließenden Punkt `.` entfernen (`?` und `!` bleiben).
   - **Satzfortsetzung am Cursor:** Endet `text_before_cursor` mitten im Satz (Wort, Komma, Doppelpunkt, Bindestrich – kein `.?!` und kein Zeilenanfang), wird der erste nicht-geschützte Buchstabe kleingeschrieben und bei fehlendem Trennzeichen vor dem Cursor sauber ein führendes Leerzeichen vorangestellt.
   - **Die 4 Stile:**
     - `Formal`: Satzanfänge groß, vollständige Satzzeichen (`.` am Ende, falls kein `.?!`).
     - `Casual`: Satzanfänge groß, leichtere Zeichensetzung, kein abschließender Punkt `.` bei kurzen Nachrichten (≤ 120 Zeichen / ≤ 2 Sätze); `?` und `!` bleiben.
     - `VeryCasual`: Alles kleingeschrieben (außer geschützten Spans), keine Punkte (Dezimale wie `3.5` / `19.00` und URLs bleiben intakt!), Fragezeichen `?` bleiben immer erhalten.
     - `Excited`: Satzanfänge groß, abschließender Punkt `.` auf kurzen/positiven Aussagen wird zu `!` (`?` bleibt).
     - `Auto`: Natürliche Groß-/Kleinschreibung & Zeichensetzung unverändert übernehmen (Satzanfang groß, sofern keine Satzfortsetzung).

---

### 5.5 Auto-Add Words (Post-Paste-Erkennung + HUD-Undo)

1. **Startbedingung (in `stop_dictation` nach `paste_text_at_cursor`):**
   - `voice_typing_auto_add_words == true` (**unabhängig** von `voice_typing_smart_context`, wie bei Granola), `mode == "system"`, `pasted == true`, `target_pid.is_some()`, nicht `is_secure_field`, nicht `is_private_browsing`, nicht Privacy-Shield-geblockt, `cleaned_text` hat 1–80 Wörter.
   - `AppController` hält genau ein `active_auto_learn_handle: Mutex<Option<JoinHandle<()>>>` und ein `recently_undone_terms: Mutex<HashSet<String>>`. Jedes neue Diktat bzw. `cancel_dictation` bricht einen laufenden Watcher sofort ab.
2. **Ressourcenschonendes Beobachtungsfenster (mit Fail-Closed-Privacy-Check):**
   - Wartet `1.5 s`, liest Baseline per `read_focused_field_text(pid)`.
   - Prüft auf den gelieferten Metadaten (`app_bundle_id`, `app_name`, `window_title`, `browser_url`, `is_private_browsing`, `is_secure_field`) immer `check_privacy_gate_with_shield` (auch wenn `voice_typing_smart_context == false`!). Ist das Feld geblockt, unsicher, nicht lesbar, Fokus gewechselt oder `cleaned_text` nicht im Baseline-Feldtext auffindbar → sofortiger Ausstieg (1 Probe).
   - Speichert beim Baseline-Treffer das **exakte Feld-Umfeld außerhalb des eingefügten Spans** (`baseline_prefix` bis zu 64 Zeichen unmittelbar vor `cleaned_text`, `baseline_suffix` bis zu 64 Zeichen unmittelbar dahinter), sodass auch 1–2-Wort-Diktate eindeutig verankert bleiben.
   - Danach bis zu **6** Checks im Abstand von `2.0 s` (max. ~12 s Gesamtdauer). Bei Fokuswechsel oder Privacy-Block → sofortiger Ausstieg.
   - **Stabilitäts-Debounce:** Eine erkannte Korrektur wird erst übernommen, wenn derselbe geänderte Begriff über 2 aufeinanderfolgende Checks stabil bleibt (verhindert das Lernen halb getippter Wörter wie `„Siobh“` während des Tippens).
3. **Konservativer Rust-Korrektur-Detektor (`detect_auto_add_spelling_correction` in `backtext-core/src/dictation.rs`):**
   - Extrahiert die bearbeitete Variante des eingefügten Spans über `baseline_prefix` / `baseline_suffix` (und bei längeren Texten zusätzlich über unveränderte innere Anker-Wörter).
   - Berechnet Token-Diff zwischen `cleaned_text` und dem aktuellen Span (*Design-Festlegung für kurze Diktate*):
     - Es darf genau **1 zusammenhängender Diff-Hunk** mit Ersetzung vorliegen (keine reine Löschung/Ergänzung, keine verstreuten Mehrfach-Edits).
     - Hunk-Größe: `old_words` in `1..=2`, `new_words` in `1..=2` (erfasst z. B. `„Shavon“` → `„Siobhan“` oder `„tech toe“` → `„Tekto“`).
     - Bei Diktaten mit **≥ 6 Wörtern** gilt zusätzlich die 35-%-Obergrenze geänderter Tokens (verhindert Satz-Umformulierungen); bei **kurzen Diktaten (1–5 Wörter)** entfällt die 35-%-Quote, stattdessen schützen Einzel-Hunk-Pflicht + Ähnlichkeits-/Jargon-Gate + Stoppwort-Filter.
     - **Akzeptieren** von `(old_term, new_term)` nur wenn:
       1. `new_term` gültig für das Wörterbuch ist (2–50 Zeichen, 1–3 Wörter, enthält Buchstaben, keine URL/reine Zahl).
       2. `new_term` kein häufiges deutsches/englisches Stoppwort/Alltagswort ist (eingebaute Stoppwortliste ~250 Wörter) und nicht in `recently_undone_terms` liegt.
       3. **Ähnlichkeits-Gate:** Normalisierte Levenshtein-Ähnlichkeit zwischen `old_term` und `new_term` (case-insensitiv) ≥ `0.45` oder gemeinsames Konsonanten-Skelett (fängt `Shavon` ↔ `Siobhan`, `Kubernetis` ↔ `Kubernetes`), ODER `new_term` trägt Eigennamen-/Jargon-Signatur (CamelCase, ALL-CAPS, Binnen-Bindestrich, Großschreibung mitten im Satz) bei Ähnlichkeit ≥ `0.35`.
   - **Sichere Speicherung:**
     - `misspelling_to_store`: `Some(old_term)` **nur**, wenn `old_term` selbst **kein** häufiges deutsches/englisches Alltagswort ist (z. B. `Kubernetis` → ja, `block` → nein; so wird `„block“` nie ungewollt global in `„Blokk“` umgeschrieben).
     - Existiert `new_term` noch nicht (case-insensitiv) im Wörterbuch (und Limit < 300): legt neuen Eintrag mit `source = "auto_dictation"` an (`added_misspelling_only = None`).
     - Existiert `new_term` bereits und `misspelling_to_store` ist neu: ergänzt nur diese Fehlkorrektur (`added_misspelling_only = Some(old_term)`).
     - Ruft `sync_ocr_custom_words()` auf und sendet `BacktextEvent::DictationWordAutoAdded { entry_id, term, replaced_from, added_misspelling_only }`.
4. **HUD-Pill-Toast & Rückgängig:**
   - `src-tauri/src/lib.rs` routet `DictationWordAutoAdded` an `main` (UI-Refresh) und `dictation` (HUD). Ist keine neue Diktat-Session aktiv, zeigt es das `dictation`-Fenster nicht-aktivierend als kompakte Pill am unteren Bildschirmrand für **5 Sekunden** (gesteuert über `hud_gen`, sodass neues Diktat oder Klick auf Rückgängig den Hide-Timer sofort abbrechen).
   - `DictationHud.tsx` zeigt in allen 3 HUD-Modi (`minimal`, `radial`, `detailed`) eine schlanke Toast-Pill:
     `„Siobhan“ zum Wörterbuch hinzugefügt` + Button **`Rückgängig`** (`#hud-undo-auto-word-btn`), der `undo_auto_added_vocabulary` aufruft.
   - `undo_auto_added_vocabulary`: entfernt bei `added_misspelling_only == None` den Auto-Eintrag (sofern `source == "auto_dictation"`), bzw. entfernt bei `Some(m)` ausschließlich `m` aus `misspellings`; trägt `term` in `recently_undone_terms` ein und aktualisiert OCR-Wörter.

---

### 5.6 RPC-Vertrag & Events

- **Neues `BacktextEvent` (`crates/backtext-core/src/events.rs`):**
  ```rust
  DictationWordAutoAdded {
      entry_id: String,
      term: String,
      replaced_from: Option<String>,
      added_misspelling_only: Option<String>,
  }
  ```
- **RPC-Erweiterungen (`src-tauri/src/controller/rpc.rs` ↔ `src/lib/rpcContract.ts`):**
  - `update_ai_settings`: akzeptiert zusätzlich `voice_typing_smart_context`, `voice_typing_auto_add_words`, `voice_typing_app_styles`, `voice_typing_replacements` (inkl. Bereinigung/Deduplizierung leerer Replacements).
  - `upsert_vocabulary`: abwärtskompatibel erweitert um optionale Felder `id?: string`, `misspellings?: string[]`, `source?: string`; erzwingt 2–50 Zeichen / max. 6 Wörter / max. 300 Einträge.
  - **Neu:** `undo_auto_added_vocabulary`:
    - `args: { entryId: string; term?: string; addedMisspellingOnly?: string | null }`
    - `result: VocabularyEntry[]`

---

### 5.7 Frontend-UX (`SettingsView.tsx`, `PersonalizationView.tsx`, `DictationHud.tsx`)

1. **`SettingsView.tsx` → Tab „Diktieren & Shortcuts“:**
   Neuer 3. Sub-Tab **`Stile & Wörterbuch`** (`#shortcuts-subtab-styles`, neben `Auslöser & Shortcuts` und `KI-Feinschliff & Verlauf`):
   - **Karte 1 — Smart Context & Automatisches Lernen:**
     - Schalter `#vt-smart-context-toggle` (*Smart Context*, Standard: an)
     - Schalter `#vt-auto-add-words-toggle` (*Wörter automatisch lernen*, Standard: an)
   - **Karte 2 — Diktat-Stile nach App (`#vt-app-styles-card`):**
     - Bei deaktiviertem Smart Context: Zeilen ausgegraut/deaktiviert + klarer Hinweis-Banner mit Direkt-Button `#vt-enable-smart-context-inline` (*„Smart Context aktivieren, um Stile zu wählen“*).
     - 4 Zeilen (*E-Mail*, *Work-Chat*, *Personal-Chat*, *Alles andere*) mit Beispiel-Apps, 5-stufigem Pill-Selektor (`Auto` | `Formal` | `Casual` | `Very casual` | `Excited`) und direkter **Live-Vorschau** (aktualisiert sich bei Hover & Auswahl, zweisprachig DE/EN).
     - Hinweiszeile: *„Code-Editoren & Terminals behalten automatisch ihre technische Formatierung.“*
   - **Karte 3 — Wörterbuch & Fehlkorrekturen (`#vt-dictionary-card`):**
     - Zähler `N / 300`, Suchfeld, Schnelleingabe per Enter (`Begriff hinzufügen`) + umschaltbarer Modus **`Fehlkorrektur ergänzen`** (*Falsch erkannt* → *Richtige Schreibweise*).
     - Einträge zeigen Begriff, Fehlkorrektur-Badges (`tech toe → Tekto`), `Auto`-Badge bei `source === 'auto_dictation'` sowie Bearbeiten/Löschen. Hinweis auf gemeinsame Nutzung mit Meetings & Fachglossar.
   - **Karte 4 — Replacements (`#vt-replacements-card`):**
     - Formular *Gesprochene Phrase* → *Eingefügter Text* (mehrzeilig möglich), Liste mit Bearbeiten & Löschen.
2. **`PersonalizationView.tsx` → Tab „Fachglossar“:**
   - Zeigt Fehlkorrektur-Chips und `Auto`-Badge derselben `custom_vocabulary`-Liste und erlaubt optionales Ergänzen/Bearbeiten von Fehlkorrekturen.
3. **`DictationHud.tsx`:**
   - Zeigt bei `dictation_word_auto_added` die kompakte Toast-Pill mit Begriff und **Rückgängig**-Button (auch im Minimal-, Radial- und Detailliert-Modus).

---

## 6. Was dem Builder überlassen bleibt

- Konkrete CSS-Klassen und Abstände im Rahmen des bestehenden Warm-Linen-/Graphite-Slate-Tokensystems (`src/styles/app.css`).
- Feingranulare Aufteilung von Hilfsfunktionen innerhalb von `crates/backtext-core/src/dictation.rs`, `crates/backtext-ai/src/lib.rs` und kleinen UI-Teilkomponenten (z. B. Auslagerung der neuen Settings-Sektion in eine eigene Komponente `src/components/DictationStylesSection.tsx`, um `SettingsView.tsx` übersichtlich zu halten).
- Auswahl der konkreten Beispielsätze (DE & EN) für die Stil-Live-Vorschau sowie der ~250 DE/EN-Stoppwörter für `detect_auto_add_spelling_correction`.
- Vollständige Testabdeckung (Rust Unit-/Integrationstests für App-Klassifikation, Replacements, Fehlkorrekturen, deterministische Stile, Privacy-Gate, Auto-Add-Diff, Migration `v6`, Cloud-Sync-Roundtrip + Vitest-Tests für `SettingsView`, `DictationHud`, `PersonalizationView` und `rpc_contract.test.ts`).
