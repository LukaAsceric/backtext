# AGENTS.md — Leitfaden für KI-Coding-Agents (`backtext`)

Dieses Dokument bündelt Architektur, harte Invarianten, Build-/Test-Befehle, bekannte Fallstricke und die aktuelle UI-/Feature-Roadmap für alle Coding-Agents in diesem Repository (`backtext`, aktuell **`v1.9.15`**).

---

## 1. Projekt-Überblick & Produktprinzipien

- **Ziel:** Local-first **macOS-Desktop-App** (Apple Silicon M1–M5, macOS 13+) auf Basis von **Tauri v2**, **Rust**, **nativem Swift** (`backtext-macos-sensor`) und **React 18 + TypeScript + Vite**. Verbindet bot-freie Meeting-Notizen (Granola-inspiriert) mit kontinuierlichem Desktop-Arbeitsgedächtnis, systemweitem Voice Typing und lokalem MCP-Server.
- **Sprache & Design:** UI ist zweisprachig (**Deutsch** Standard, Englisch unterstützt via `src/lib/i18n.ts`). Farb-/Oberflächensystem nutzt Warm Linen (Hell) & Graphite Slate (Dunkel) in `src/styles/tokens.css` (keine Violett-/Neon-Töne).
- **Security & Privacy First:** Fail-closed-Design bei Privacy Shield, SQLCipher-Datenbankverschlüsselung (`AES-256`), lokalem Secret-/PII-Scrubber, Bearer-Token-Auth für den lokalen HTTP-Server sowie strikter Isolation lokaler Abo-CLIs.

---

## 2. Repository-Struktur & Architektur

### Rust Workspace (`Cargo.toml`)
| Crate / Pfad | Verantwortung |
|---|---|
| `crates/backtext-core` | Gemeinsame Domain-Modelle (`models.rs`, inkl. `ContextTask::has_screenshot`), Realtime-Events (`events.rs`, inkl. `MeetingActionItemUpdated`, `MeetingActionItemDeleted`, `VoiceTypingAudioLevel`), Remote-Sync-Protokoll & URL-Validierung (`sync.rs`), Personalisierung & Vektor-Helfer |
| `crates/backtext-storage` | SQLCipher-Persistenz (inkl. isolierter `open_replica`-DB ohne Demo-Seeding, indiziertem `list_scheduled_meetings`, `delete_screenshare_frame` & `get/set_hide_dock_icon` in `kv_settings`), Schema-Migrationen (`migrations.rs`, aktuell `LATEST_SCHEMA_VERSION = 6` mit `context_tasks.screenshot_data_url`), FTS5 + Embedding-Suche (`search.rs`), `persons.rs` (konservatives Voiceprint-Matching mit Gallery-Size-Scaling & Runner-Up-Margin ohne Unsafe-Bypass), `context_tasks.rs` (inkl. Abschluss-Nachweis, `auto_complete_context_task` & `set/get_context_task_screenshot`), `cloud_sync.rs` (Vorfilterung, SHA-256-Hash, atomarer Import, Kill-Switch), AES-GCM Secret-Vault (`secrets.rs` inkl. `open_file_only`), Granola-Importer (`granola_import.rs`) |
| `crates/backtext-context` | 3-Stufen-Kontextfilter (`lib.rs`: Privacy Gate → Scrubber → dHash-Dedup) & Pipeline für Kontext-Aufgaben inkl. Abschluss-Erkennung (`tasks.rs`: `has_completion_signal`, `extract_offline_task_completions`, `validate_task_completion_proposal`) |
| `crates/backtext-platform` | OS-Abstraktionen (`traits.rs`, inkl. `DictationCaptureSession::take_level_rx`, `set_ocr_custom_words`, `check_permissions_fresh`, `is_low_power_mode`, `capture_meeting_screenshot_ocr_with_dhash` & `share_mode`/`presenter_hint`), plattformunabhängige Sensor-Caches (`cache.rs`: `CachedStaticPermissions`, `ActiveWindowObservationCache`, `FrontmostWindowProbe`, `is_self_app_identity`), macOS Sensor-Bridge (`macos.rs`: In-Process CoreGraphics/CoreAudio/AppKit-Gates & Caches, `dictation-daemon` / `record-dictation` mit Echtzeit-Audio-Level-Weiterleitung / Audio / AX / Screenshots / Vision OCR Revision 3), Kalender (`ics.rs`) |
| `crates/backtext-meeting` | Bot-freier Meeting-Detektor (`lib.rs`, `ModelThresholds::for_model` mit konservativen Neural/DSP-Schwellen & strenger Online-Cluster-Trennung, `meeting_end_and_calendar_tests.rs`, `ScreenShareDeduplicator::last_saved_dhash`), Pure-Rust Echo-DSP (`audio_dsp.rs`), WeSpeaker/CoreML-Voiceprints (`neural_embeddings.rs` inkl. `build_conservative_pipeline_config`) & Diarization (`diarizer.rs`) |
| `crates/backtext-ai` | Multi-Provider LLM-Router (`lib.rs`, Meeting-Prep-Dossier, Kontext-Aufgaben & `auto_detect_completed_tasks_hybrid`), Streaming/JSON-Adapter (`providers.rs` inkl. Abo-CLIs mit RAII-`CliTempDirGuard` bei Abbruch & beliebige `custom:<id>` Endpunkte für Chat Completions / Responses / Messages API), STT-Integration (`stt.rs` inkl. `stop_crispasr_server_if_idle`) & Katalog (`stt_catalog.rs`, `stt-models.json`) |
| `crates/backtext-mcp` | MCP-Server (`stdio` via Binary `backtext-mcp` & HTTP-Adapter) mit 14 Tools, Governance (`McpGovernancePolicy`), Audit-Log & Remote-Replica-Hinweis (`build_live_context_markdown`) |
| `crates/backtext-sync-server` | Eigenständiger, headless Linux/macOS-Server (ohne Tauri/macOS-Deps, Axum + `backtext-mcp` + `backtext-storage`) für Stufe-1 Self-Hosted Opt-In Always-On MCP-Repliken inkl. `Dockerfile` & `docker-compose.example.yml` |
| `src-tauri` | Desktop-Orchestrierung (`lib.rs`: sichtbarkeitsabhängiges Event-Routing inkl. exklusivem `VoiceTypingAudioLevel`-Routing ans sichtbare `dictation`-HUD, `backtext://hud-hidden`, `backtext://window-shown`, `set_dock_icon_hidden`, `set_window_zoom`, Multi-Monitor-HUD-Positionierung), reine Multi-Monitor-/Mixed-DPI-HUD-Geometrie (`hud_geometry.rs`), deterministische Shortcut-Engine (`shortcut_engine.rs`), `AppController` (`controller/{mod,cloud_sync,dictation,favicons,recording,rpc}.rs` mit abbrechbaren KI-Läufen `cancel_ai_run`, SSRF-sicherem Raster-Favicon-Cache `get_company_favicons`, `delete_action_item`, `get_context_task_screenshot`, 60s-Telemetrie-/45s-Ollama-Cache, Teams-Chrome-Titelfilter & `delete_screenshare_frame`), adaptiver Hintergrund-Daemon (`daemon_loop.rs`: `compute_daemon_sleep_secs`, `Instant`-Timer, OCR-/Screen-Share-Backoff, Privacy-geprüfter Kontext-Screenshot-Cache, `crispasr`-Idle-Reaper), HTTP/SSE-Server (`http_server.rs`), Privacy Shield (`privacy_shield.rs`) & Updater (`updater.rs` mit `PERSISTENT_SIGNING_CACHE`) |

### Nativ / macOS & Scripts
- `macos-sensor/Sources/main.swift`: Native Swift-Single-File-Binary (`backtext-macos-sensor`) für `ScreenCaptureKit`-Dual-Audio (Zero-Copy-Buffer, `512`-Frame-Tap für Voice Typing mit ~16 Hz Peak-RMS-Audio-Levels / `2048`-Frame-Tap für Meetings) & Screen-Share-Only-Capture (`--allow-fallback`, `--last-dhash`-Pre-OCR-Dedup, lokale Freigabe-Bars/Border-Matching, Multi-Kandidaten-Ranking inkl. Teams-Web-/PWA-Document-PiP `isDocumentPiPMeetingWindow` & Ungelesen-Badge-Normalisierung `stripUnreadBadgePrefix`, `AXManualAccessibility`-Stage-Crop ohne `AXWebArea`, Fast-Strip-Banner-/Call-Chrome-Prüfung `inspectBannerAndCallChromeFast` & PiP-/WebRTC-Stage-OCR `hasSubstantialScreenShareText`), Apple Vision OCR (`VNRecognizeTextRequestRevision3`, `automaticallyDetectsLanguage`, `customWords`, Konfidenzfilter & Lesereihenfolge-Sortierung), `proc_pidpath` statt `/bin/ps`, `AXUIElement`/AppleScript-Browser-URLs, `EventKit`-Kalender sowie globalen `CGEventTap`-Hotkey-Watcher (`Fn`, Links/Rechts-Modifier, `DoubleTap`, Chords, `Esc`-Cancel, 1.5s Timer-Leeway & bedarfsgeprüfter Watchdog).
- `scripts/build-sensor.sh` & `scripts/build-crispasr.sh`: Deterministische macOS-Build-Skripte für `backtext-macos-sensor` und die statisch gelinkte Metal-STT-Engine `crispasr` (gepinnter Commit-SHA + Verification).
- `src-tauri/entitlements.plist` & `src-tauri/entitlements-sensor.plist`: Minimale Entitlements getrennt für Haupt-App und Sensor-Helper.
- `docs/CLOUD_SYNC.md` & `.dockerignore`: Stufe-1-Konzept (Format, Sicherheitsmodell, API, Docker-Compose-/Hermes-Agent-Setup, Stufe-2/3-Roadmap) sowie schlanker Docker-Kontext.

### Frontend (`src/`)
- `src/App.tsx`: Haupt-Shell (`MainApp`), globale UI-Skalierung (`Cmd/Ctrl + '+'/'-'/'0'`, persistiert in `localStorage` via `src/lib/uiZoom.ts` + nativem `setNativeWindowZoom`), abbrechbare KI-Läufe (`chatBusy` / `enhancingMeetingId` + `cancel_ai_run`), gebündeltes Firmen-Favicon-Caching (`get_company_favicons`), leichtgewichtiger Ambient-Refresh (`refreshAmbientBootstrap`), schlankes Hover-Refresh (`subscribeHoverShown`), `html.window-hidden`-Sichtbarkeitsklasse, `window=dictation` (`DictationHud`) & `window=hover` (`HoverModal`) Standalone-Routing.
- `src/views/`: `TodayView.tsx` (inkl. Firmen-Logo-Badges), `TasksView.tsx` (inkl. `"Mir zugewiesen"`-Filter, Hover-Papierkorb-Löschen für Meeting- & Kontext-Aufgaben, Kontext-Screenshot-Vorschau & Lightbox), `MeetingWorkspace.tsx` (inkl. Firmen-Logo-Badges in Meeting-Liste, Skeleton-Loading + Live-Status-Indikator + Stop-Button während KI-Zusammenfassung, Screenshot-Lightbox & Einzellöschen), `ContextTimelineView.tsx`, `PeopleAndProjectsView.tsx`, `RecipesStudioView.tsx` (3 Tabs: Recipes, Meeting-Templates & **Feinschliff-Templates** `#studio-tab-polish`), `PersonalizationView.tsx` (inkl. optionaler Profil-E-Mail), `SettingsView.tsx` (inkl. optionalem `#hide-dock-icon-toggle` unter System & Verweis auf Feinschliff-Templates in Recipes & Templates), `PrivacyShieldView.tsx`, `McpAndPrivacyView.tsx`.
- `src/components/`: `AppSidebar.tsx`, `UnifiedCommandDock.tsx` (reines Chat-Dock ohne Suche inkl. KI-Stop), `CompanyLogoBadge.tsx` (gecachte Raster-Favicons mit warmem Monogramm-Fallback), `DictationHud.tsx` (in Tauri versteckt komplett entkoppelt/`null`, abonniert `voice_typing_audio_level`), `RadialDictationHud.tsx` (3-Zonen-Zentrum: oben grünes `Ok`, Mitte Echtzeit-Mikrofon-Visualizer ohne Leerlauf-rAF, unten `Esc`; bedarfsgesteuerter Compass-rAF-Loop), `VoiceTypingWebPill.tsx`, `ShortcutTriggerPicker.tsx`, `RichNotepad.tsx`, `ChatModelSwitcher.tsx`, `CustomLlmEndpointsSection.tsx`, `CloudSyncSection.tsx`, `RecipeChatBar.tsx` (Auto-Resize-Multiline-`<textarea>` + Stop-Button im Composer & Streaming-/Thinking-Bubble), `SetupGuide.tsx`, u. a.
- `src/hooks/useBacktextEventStream.ts`: Live EventBus-SSE/Tauri-Stream (`backtext://event`, inkl. `meeting_action_item_updated`, `meeting_action_item_deleted`, 2.5s-Ambient-Debounce, `document.hidden`-Deferral, `subscribeMainWindowShown`-Flush & Hover-Filterung) & Notification-Deep-Links (`open_meeting`, `open_route` inkl. `tasks:suggestions`/`tasks:completed`).
- `src/lib/`: `rpcContract.ts` (typisierter RPC-Vertrag), `ipc.ts` (inkl. `subscribeHudHidden`, `subscribeMainWindowShown`, `setNativeHideDockIcon`, `setNativeWindowZoom`), `uiZoom.ts`, `i18n.ts`, `tasksViewModel.ts` (inkl. `assignedToMe` & `hasScreenshot`), `todayActions.ts` (inkl. E-Mail-Matching), `emailParser.ts`, `peopleMatching.ts` (inkl. `resolveMeetingCompanies` & `collectMeetingCompanyDomains`), `mediaSafety.ts`.
- `src/styles/`: `tokens.css`, `app.css` (inkl. `html.window-hidden` Animations-Pause für Spinner & Skeleton-Shimmer).

---

## 3. Build-, Lint- & Test-Befehle

### Lokal auf Linux & macOS (vor jedem Commit / PR ausführen)
```bash
# Rust: Format, strenges Clippy und komplette Workspace-Testsuite
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Frontend (CI nutzt pnpm; lokal funktioniert npm run ... oder pnpm run ...)
npm run lint          # eslint src --max-warnings 0
npm test              # vitest run (inkl. rpc_contract.test.ts)
npm run build         # tsc --noEmit && vite build

# Hygiene
git diff --check
```

### Nur auf macOS (Apple Silicon)
```bash
bash scripts/build-sensor.sh      # erfordert swiftc + Xcode macOS SDK
bash scripts/build-crispasr.sh    # baut statisches Metal-crispasr
```
> **Hinweis für Linux-Agents:** `swiftc` existiert unter Linux nicht; Änderungen in `macos-sensor/Sources/main.swift` müssen dort besonders sorgfältig geprüft und beim PR im Job `Build Apple Silicon · PR Verify` verifiziert werden.

---

## 4. Harte Invarianten & bekannte Fallstricke

0. **`AGENTS.md` immer aktuell halten (Pflichtregel):**
   - Sobald sich Architektur, Dateistruktur, Schema-Versionen, RPC-Befehle, Build-/Test-Kommandos oder Produktverhalten im Repository ändern, **muss `AGENTS.md` im selben Durchgang mitaktualisiert werden**, sodass dieses Dokument stets den wahren Stand des Repos abbildet (`CLAUDE.md` verweist per `@AGENTS.md` darauf).
1. **Typed RPC Contract Parity (`src/__tests__/rpc_contract.test.ts`):**
   - Jeder RPC-Befehl in `src-tauri/src/controller/rpc.rs` unter `match cmd {` **muss exakt 1:1** in `src/lib/rpcContract.ts` (`export interface RpcContract {`) deklariert sein.
   - Der Parser-Test prüft exakte Einrückung: **12 Leerzeichen** vor `"cmd" =>` in `rpc.rs` und **2 Leerzeichen** vor `cmd: {` in `rpcContract.ts`!
   - Im Frontend außerhalb von `src/lib/ipc.ts` niemals `callRpc<...>(...)` mit expliziten Generics aufrufen.
2. **Einheitliche Versionierung & `CHANGELOG.md`:**
   - Die Version muss in `Cargo.toml` (`[workspace.package]`), `package.json` und `src-tauri/tauri.conf.json` identisch sein (danach `cargo check --workspace` zum Synchronisieren von `Cargo.lock`). Der CI-Job `prepare` bricht bei Abweichungen ab.
   - Für jedes Release muss oben in `CHANGELOG.md` ein Abschnitt `## vX.Y.Z — Titel` stehen — der Workflow extrahiert daraus automatisch Titel & Release Notes.
3. **macOS Swift-Fallstricke & Shortcut-Engine (`macos-sensor/Sources/main.swift`, `src-tauri/src/shortcut_engine.rs`):**
   - `NSWorkspace.screensDidUnlockNotification` existiert **nicht** in AppKit! Für Unlock-Events immer `NSWorkspace.sessionDidBecomeActiveNotification` + `DistributedNotificationCenter.default()` (`com.apple.screenIsUnlocked`) nutzen.
   - Bei `.headInsertEventTap` liefert `CGEventSource.keyState(.combinedSessionState, kVKFunction)` beim Loslassen oft veraltete Werte: in `extractPhysMods` bei `flagsChanged` immer `rawFlags & maskSecondaryFn` autoritativ inkl. `trackedFnDown` verwenden und `eventKeyCode` vor `combinedSessionState` auswerten.
   - `CGEventSourceKeyState` kann für die Legacy-Basiskeycodes (`kVK_Command`/`55`, `kVK_Shift`/`56`, `kVK_Option`/`58`, `kVK_Control`/`59`) bei gedrückter rechter Modifier-Taste ebenfalls `true` liefern: `build_modifier_snapshot` (genutzt von `macos_modifier_poll::poll_flags` in `src-tauri/src/lib.rs`) und `extractPhysMods` in `main.swift` werten deshalb `NX_DEVICE*`-Bits autoritativ aus und prüfen `kVK_Right*` nur im Fallback exklusiv per `else` vor links; `ShortcutTriggerPicker.tsx` priorisiert explizite native Seiten pro Familie vor spekulativen DOM-Events (inkl. `e.location`).
   - `setDictationActive(false)` darf **niemals** `cancelActiveHold()` aufrufen (schluckt sonst Folge-Drücke); für explizites Abbrechen existiert `dictation_cancel`.
   - `shortcut_engine.rs` erzwingt deterministisches Konflikt-Scoping (`plan_shortcut_bindings`), sichere Carbon-Normalisierung (`Arrow*`-Tokens) ohne stilles Hover-Fallthrough, `watcher_generation`-Guards bei Rebinds und macOS Dead-Key-Auflösung via `e.code` in `ShortcutTriggerPicker.tsx`.
4. **Diktat-Rennen & persistenter Audio-Worker:**
   - `dictation_starting` / `pending_hold_release` (`src-tauri/src/controller/{mod,dictation}.rs`) synchronisieren ultraschnelles Drücken/Loslassen (Minimum `80 ms` Hold vor Mic-Warmup-Abschluss); `is_dictation_active_or_starting()` schützt das HUD vor verspäteten `!active`-Events.
   - `crates/backtext-platform/src/macos.rs::start_dictation_capture` darf nicht unbegrenzt auf `dictation_worker` warten (`250 ms` Timeout → One-Shot `record-dictation`-Fallback).
   - Multi-Monitor-HUD-Geometrie (`src-tauri/src/hud_geometry.rs` + `src-tauri/src/lib.rs`) rechnet in globalen macOS-Logical-Points (`set_size(Logical)` vor `set_position(Logical)`) und vermeidet dadurch Mixed-DPI-Versätze in `tao`.
5. **Privacy Gate, Abo-CLI-Isolation, Custom-LLMs & MCP:**
   - Das Privacy Gate (`check_privacy_gate_with_shield`) läuft strikt **vor** Vision OCR, Kontext-Screenshot-Caching und Persistenz (Fail-Closed; Screenshots nur bei `redacted_secrets_count == 0`, Raster-Validierung ohne SVG/HTML). Chromium-/PWA-Fenster (z. B. Outlook PWA) mit reinem Nav-Chrome-AX-Baum triggern auch `>= 120` Zeichen gezielt Vision OCR (`decide_vision_ocr`), und `MergedDuplicate` prüft ab `>= 8s` Dwell erneut auf neue Aufgaben (`daemon_loop.rs`).
   - Lokale Abo-CLIs (`claude_cli`, `codex_cli`, `antigravity_cli` in `crates/backtext-ai/src/providers.rs`) laufen in einem isolierten `0700`-Temp-Verzeichnis mit `CliTempDirGuard`-Cleanup (auch bei `cancel_ai_run`), deaktivierten User-Hooks, Projekt-Instructions und externen MCP-Servern sowie getrenntem Thinking-Effort (`llm_reasoning_effort` vs. `voice_typing_reasoning_effort`).
   - Beliebige HTTP-LLM-Endpunkte (`custom:<id>`) unterstützen `openai_chat_completions`, `openai_responses` und `anthropic_messages`; URLs werden via `resolve_custom_endpoint_urls` normalisiert und optionale API-Keys unter `custom_llm_api_key:<id>` im verschlüsselten `SecretVault` abgelegt (lokale Server ohne Key wie LM Studio sind explizit erlaubt).
   - Der lokale HTTP-Server (`127.0.0.1:39421` für MCP, `http_server.rs`) erfordert den Bearer-Token aus `~/.backtext-data/http.token`; `backtext-mcp` respektiert stets `McpGovernancePolicy` (`allow_live_context`, `max_history_days`, Blocklists).
6. **SQLite-Migrationen & `context_tasks`:**
   - Migrationen in `crates/backtext-storage/src/migrations.rs` müssen idempotent sein (aktuell `LATEST_SCHEMA_VERSION = 6` mit `completed_at`, `completion_source`, `completion_evidence`, `completion_app` & `screenshot_data_url` in `context_tasks`); neuere unbekannte Schema-Versionen schlagen fail-closed fehl.
   - `purge_recent_context` verwirft unbestätigte `suggested`/`dismissed` Kontext-Aufgaben, **behält aber** vom User übernommene (`accepted`) Aufgaben und leert den temporären Screenshot-Cache.
7. **Remote-MCP-Sync Stufe 1 (`docs/CLOUD_SYNC.md`, `crates/backtext-sync-server`):**
   - `backtext-sync-server` bleibt vollständig frei von Tauri-/macOS-Abhängigkeiten, exponiert **weder** `/api/invoke/:cmd` **noch** `/api/events` und erzwingt zwei unterschiedliche Tokens (`>= 24` Zeichen): `BACKTEXT_SYNC_TOKEN` ausschließlich für `/sync/*`, `BACKTEXT_MCP_TOKEN` ausschließlich für `/mcp`. `POST /sync/push` begrenzt Requests auf `16 MiB` (komprimiert) bzw. `64 MiB` (gzip-entpackt) und prüft `content_hash` immer vor dem `unchanged`-Kurzschluss.
   - Replik-DBs werden via `StorageEngine::open_replica` mit `SecretVault::open_file_only` (eigener `0600` `master.key`, kein macOS-Keychain-Zugriff) und ohne Demo-Seeding geöffnet. Zustand liegt schemafrei in `kv_settings` (`cloud_sync_settings`, `cloud_sync_status`, `cloud_sync_replica_meta`); das Desktop-Token liegt ausschließlich in `SecretVault` unter `KEY_CLOUD_SYNC_TOKEN`.
   - Kein Zero-Knowledge-E2EE für die projizierte Teilmenge; `allow_agent_writeback` ist in Stufe 1 strikt `false` (Einweg-Replik). `DELETE /sync/data` löscht alle Daten inkl. `mcp_audit_logs` & `kv_settings`, invalidiert aktive MCP-Sessions und setzt auf dem Desktop `settings.enabled = false`. `crates/backtext-mcp` darf keine `axum`/`tokio`-Abhängigkeiten erhalten.
8. **Akku- & Ressourcen-Budget (`macos.rs`, `daemon_loop.rs`, `lib.rs`, `DictationHud.tsx`, `RadialDictationHud.tsx`):**
   - Keine pauschalen `app_handle.emit("backtext://event", &ev)`-Broadcasts an versteckte WebViews einführen: `lib.rs` routet Events selektiv pro sichtbarem Fenster (`dictation` nur System-Voice-Typing, `VoiceTypingAudioLevel` & Shortcut-Änderungen wenn sichtbar, `hover` nur wenn sichtbar, `main` unterdrückt High-Churn-UI-Events im Tray und frischt per `backtext://window-shown` einmalig auf).
   - Versteckte Tauri-Fenster dürfen im Leerlauf **weder** Timer (`setInterval`), **noch** endlose CSS-Animationen (`html.window-hidden`), **noch** `requestAnimationFrame`-Loops ausführen: `DictationHud` rendert in Tauri vor Diktat-Start und nach `backtext://hud-hidden` `null`; `RadialDictationHud` plant `requestAnimationFrame` nur während einer aktiven Compass-Bewegung und stoppt nach Konvergenz (der Mikrofon-Visualizer nutzt reine CSS-Übergänge ohne rAF).
   - Hintergrund-Sensor-Gates (`permissions`, `active-window`, `clipboard`, `audio-env`), `codesign`-Prüfung (`PERSISTENT_SIGNING_CACHE`), Telemetrie-/Ollama-Probes sowie `crispasr`-Idle-Reaping (`stop_crispasr_server_if_idle`, 3 Min.) + `RunEvent::Exit`-Cleanup müssen aktiv bleiben, ohne Fail-Closed-Privacy (`AXSecureTextField`, Private Browsing) oder ~30ms-Diktat-Startlatenz zu kompromittieren.

---

## 5. CI-, Runner- & Release-Workflow (`.github/workflows/ci-and-macos-release.yml`)

- **Branching:** Niemals direkt auf `main` pushen — immer über Feature-Branch → PR → CI-Prüfung → Squash-Merge (`gh pr merge <N> --squash --delete-branch`).
- **Docs-only PRs:** Enthält ein PR ausschließlich `*.md`, `docs/**` oder `LICENSE`, setzt `prepare` automatisch `should_build_macos=false` und überspringt den macOS-Runner-Build.
- **macOS Runner (`macos_runner`):** Standardmäßig `auto` (nutzt selbstgehostetes MacBook-Runner-Setup, falls online; sonst GitHub `macos-26`/`macos-15`).
- **Release-Sicherheit (Fail-Closed):** Merges einer neuen Version auf `main` publizieren nur dann ein Release, wenn **Apple Developer ID Signatur (`SIGNING_MODE=developer_id`) + Apple-Notarisierung (`NOTARIZE_ENABLED=true`)** aktiv sind (`allow_unsigned_release` greift nur über expliziten manuellen `workflow_dispatch`). Tags werden mit `--target "$GITHUB_SHA"` exakt auf den gebauten Commit gesetzt; Assets erhalten Build-Provenance-Attestierung via `actions/attest-build-provenance`.

---

## 6. Aktueller Stand & geplante nächste Schritte (Stand `v1.9.15`)

### Zuletzt in `v1.9.15` ausgeliefert
- **Chat-Dock ohne Suche & KI-Abbruch (`UnifiedCommandDock.tsx`, `RecipeChatBar.tsx`, `HoverModal.tsx`, `MeetingWorkspace.tsx`, `App.tsx`, `controller/{mod,recording,rpc}.rs`, `providers.rs`):** Suche vollständig aus dem Chat-Dock entfernt; laufende KI-Läufe im Chat (Dock & Hover) und bei Meeting-Zusammenfassungen (`stop_and_summarize_meeting`, `enhance_meeting`, `rewrite_meeting_notes`) sind jederzeit per Stop-Button (`cancel_ai_run`) abbrechbar (inkl. RAII-TempDir-Cleanup für Abo-CLIs).
- **Meeting-Zusammenfassung Skeleton & Status-Indikator (`MeetingWorkspace.tsx`, `app.css`):** Sofortiger Wechsel auf den KI-Notizen-Tab mit ruhigem Editorial-Skeleton-Loader (`#meeting-summary-skeleton`), Topbar-Live-Indikator (`#meeting-enhancing-indicator` + Laufzeit-Zähler), Tab-Spinner und Stop-Buttons (`#stop-meeting-ai-btn`, `#meeting-skeleton-stop-btn`).
- **UI-Skalierung (`src/lib/uiZoom.ts`, `src-tauri/src/lib.rs::set_window_zoom`, `src/lib/ipc.ts`, `src/App.tsx`):** `Cmd/Ctrl + '+'`, `Cmd/Ctrl + '-'` und `Cmd/Ctrl + '0'` skalieren Haupt- & Hover-Fenster stufenweise (`75 %–150 %`, persistiert in `localStorage`, kurzes Zoom-Toast `#ui-zoom-toast`, deaktiviert während Shortcut-Aufzeichnung).
- **Konservativere Sprechertrennung & strengeres Stimmprofil-Matching (`crates/backtext-storage/src/persons.rs`, `crates/backtext-meeting/src/{lib,neural_embeddings,diarizer}.rs`, `src-tauri/src/controller/recording.rs`):** Höhere Neural- (`0.68`/`0.66`/`0.63`) & DSP-Schwellen (`0.80`/`0.78`/`0.76`), Gallery-Size-Skalierung ab 5+ Profilen, strikter Runner-Up-Margin ohne Unsafe-Bypass, konservativere `build_conservative_pipeline_config` (AHC/VBx/Smoothing) & CMVN-Bipartition sowie Post-Clustering-Merge-Guard.
- **Gesprächspartner-Firmen & gecachte echte Favicons (`src-tauri/src/controller/favicons.rs`, `src/lib/peopleMatching.ts`, `src/components/CompanyLogoBadge.tsx`, `MeetingWorkspace.tsx`, `TodayView.tsx`, `PersonalizationView.tsx`):** Externe Partnerfirmen werden aus Teilnehmern/Kontakten unter Ausschluss der eigenen Organisation/Domain ermittelt; `get_company_favicons` lädt SSRF-geprüfte Raster-Favicons mit lokalem Disk-Cache (14 Tage Hit / 24h Miss) und warmem Monogramm-Fallback.
- **Aufgaben-Verbesserungen (`migrations.rs` Schema v6, `context_tasks.rs`, `daemon_loop.rs`, `dictation.rs`, `tasksViewModel.ts`, `todayActions.ts`, `TasksView.tsx`):** Hover-Papierkorb zum direkten Löschen von Meeting- (`delete_action_item`) und Kontext-Aufgaben; Privacy-geprüfte Kontext-Screenshots (`get_context_task_screenshot`) mit Detail-Vorschau & Lightbox (`#task-screenshot-lightbox`); Filter `"Mir zugewiesen"` (`#tasks-filter-assigned-me`).
- **Feinschliff-Templates zentral unter Recipes & Templates (`RecipesStudioView.tsx`, `SettingsView.tsx`, `App.tsx`):** Neuer 3. Tab `#studio-tab-polish` (Feinschliff) mit komplettem Master-Detail-CRUD; aus `SettingsView.tsx` entfernt und durch kompakten Sprunglink ersetzt.
- **Radial-Diktat-Zentrum & Multi-Monitor-HUD-Positionierung (`macos-sensor/Sources/main.swift`, `crates/backtext-platform/{traits,macos,simulator}.rs`, `src-tauri/src/hud_geometry.rs`, `src-tauri/src/lib.rs`, `DictationHud.tsx`, `RadialDictationHud.tsx`):** 3-Zonen-Zentrum im Radial-HUD (oben grünes `Ok` zum Bestätigen, Mitte Echtzeit-Mikrofon-Visualizer aus ~16 Hz nativen Audio-Levels, unten `Esc`); globale Logical-Point-Positionierung für `minimal` (versetzt unter Mauszeiger), `radial` (cursor-zentriert auf jedem Monitor) und `detailed` (unten zentriert auf dem Monitor des Mauszeigers inkl. Mixed-DPI-Support).

### Vorher in `v1.9.14` ausgeliefert
- **Teams-Web- & Teams-PWA-Screen-Capture (`macos-sensor/Sources/main.swift`, `src-tauri/src/controller/recording.rs`):** Ungelesen-Badge-Normalisierung (`stripUnreadBadgePrefix`), Document-PiP-Erkennung (`isDocumentPiPMeetingWindow`, inkl. unbenannter Browser-PiPs), Multi-Kandidaten-Ranking (PiP/Call strikt über Chat-/Kalender-Tabs), `AXManualAccessibility`-Stage-Crop ohne `AXWebArea`, PiP-/Teams-Chrome-Zuschnitt, Fast-Strip-/WebRTC-Stage-Erkennung (`inspectBannerAndCallChromeFast`, `hasSubstantialScreenShareText`), Slide-Titel-Chrome-Filter (`is_meeting_ui_chrome_line`) & deduplizierte Quellen-Labels.
- **Screenshot-Einzellöschung (`meetings.rs`, `recording.rs`, `rpc.rs`, `rpcContract.ts`, `MeetingWorkspace.tsx`):** `delete_screenshare_frame` löscht Bildzeile & FTS5-/Vektor-Indexeintrag (`screenshare:<id>`) atomar; Delete-Buttons auf jeder Slide-Karte (`#delete-screenshare-*`) und im Lightbox-Header (`#screenshare-lightbox-delete-btn`) inkl. sauberem Nachrücken/Schließen.
- **Multiline-Chatfenster (`RecipeChatBar.tsx`, `app.css`):** Auto-Resize-`<textarea>` in Standard- & Hover-Chat (`Shift+Enter` für Zeilenumbrüche, `Enter` zum Absenden, `pre-wrap` in Recipe-Argumenten).
- **Optionales Ausblenden des Dock-Icons (`settings.rs`, `models.rs`, `lib.rs`, `ipc.ts`, `SettingsView.tsx`):** `hide_dock_icon` in `kv_settings` + `DaemonTelemetry`, nativer Tauri-Befehl `set_dock_icon_hidden` (`ActivationPolicy::Accessory`/`Regular` live & beim macOS-Start) sowie Schalter `#hide-dock-icon-toggle` unter *Einstellungen → System*.

### Vorher in `v1.9.13` ausgeliefert
- **macOS In-Process-Sensor-Gates & Caches (`crates/backtext-platform/{cache,macos}.rs`):** In-Process CoreGraphics/CoreAudio/AppKit-Gates für Idle/Screen-Lock, `NSPasteboard.changeCount`, `NSProcessInfo.isLowPowerModeEnabled`, CoreAudio-Input-Geräte (macOS 14.2+), Self-App-Skip, 2-Attribut-AX-Precheck (`ActiveWindowObservationCache`) & 300s-Permission-Cache (`check_permissions_fresh` für explizite UI-Checks) — reduziert Leerlauf-Subprocess-Spawns um >95 %.
- **Swift-Sensor-Effizienz (`macos-sensor/Sources/main.swift`):** `proc_pidpath` statt `/bin/ps`, `--last-dhash`-Pre-OCR-/JPEG-Abbruch bei statischen Slides, Fast-Strip-Banner-OCR (`detectRemoteShareBannerFast`), Zero-Copy-Mic-Buffer + `2048`-Frame-Tap für lange Meetings (Voice Typing bleibt `512` Frames), `Set<String>`-AX-Dedup sowie 1.5s-Watchdog-Leeway & bedarfsgeprüfte Modifier-Flags.
- **Adaptiver Daemon, Caching & STT-Speicherfreigabe (`daemon_loop.rs`, `updater.rs`, `controller/mod.rs`, `meetings.rs`, `stt.rs`):** Adaptive Sleep-Kadenz (`4s` aktiv/Meeting, `8s` Stromsparmodus, `12s` Idle >60s, `15s` Pause/gesperrt), `Instant`-Timer, gekapselte Kalender-/indizierte `list_scheduled_meetings()`-Abfragen, Ambient-OCR-Idle-/48s-Backoff, Screen-Share-Backoff (`8s → 16s`), gedrosselte Telemetrie-Events, gecachte `codesign`-/`get_telemetry`-/`ollama`-Probes sowie `crispasr`-Idle-Reaper (3 Min.) und Cleanup bei `RunEvent::Exit`.
- **Versteckte WebViews & GPU/UI-Ruhe (`lib.rs`, `DictationHud.tsx`, `RadialDictationHud.tsx`, `useBacktextEventStream.ts`, `App.tsx`, `app.css`):** Selektives sichtbarkeitsabhängiges Event-Routing, verstecktes `DictationHud` unmounted (`null`), bedarfsgesteuerter `RadialDictationHud`-rAF-Loop, 2.5s-Ambient-Debounce + `document.hidden`-Deferral + leichtgewichtiger `refreshAmbientBootstrap`, schlankes Hover-Refresh on-show sowie `html.window-hidden` Animations-Pause.

### Vorher in `v1.9.12` ausgeliefert
- **Screen-Share-Only Capture & Privacy-Gate:** `captureMeetingWindowSCImage` (`main.swift`) erfasst automatisch nur noch tatsächlich geteilte Bildschirme (lokale Freigabe-Bars + Border-Matching gegen `SCWindow`/`SCDisplay`, Remote-Share per AX-/Stage-Crop- oder OCR-Banner-Prüfung); ohne aktive Freigabe wird `no_active_screenshare` gemeldet (außer bei manuellem Klick mit `--allow-fallback`). `recording.rs` prüft `check_privacy_gate_with_shield` vor dem Speichern und kennzeichnet eigene vs. fremde Freigaben.
- **Verbessertes Apple Vision OCR:** `VNRecognizeTextRequestRevision3`, `automaticallyDetectsLanguage = true`, `customWords` aus Vokabular & Profil (`set_ocr_custom_words`), Konfidenzfilter (`>= 0.30`), Zeilen-/Spalten-Sortierung und höhere `SCWindow`-Auflösung (`2560×1600`) / Meeting-JPEG (`1600 px`, `q=0.82`).
- **Screen-Captures UI & Lightbox (`MeetingWorkspace.tsx`):** `ocr_text` aus Karten entfernt (bleibt in SQLite für Suche/KI/MCP erhalten); Klick öffnet `#screenshare-lightbox` mit Vor/Zurück, `ArrowLeft`/`ArrowRight`/`Escape`.
- **Eigene Aufgaben-Seite (`TasksView.tsx`, `#nav-tasks`, `tasksViewModel.ts`):** Aggregiert Meeting-Action-Items, übernommene/erledigte Kontext-Aufgaben & Vorschläge inkl. Status-/Quellen-/Suchfiltern, Detailansicht mit Herkunft, `evidence_quote`, sicherem `http(s)`-Link und Abschluss-Nachweis; Sidebar-Badge von `#nav-today` nach `#nav-tasks` verlagert.
- **Opt-in Auto-Abschluss aus Kontext (`context_tasks_auto_complete`, Schema v5):** Erkennt eindeutig erledigte offene Aufgaben (Meeting- & Kontext-Aufgaben) hybrid/offline ab `4 s` Dwell (mit Negations-/Zukunfts-Guard & Belegzitat), emittiert `MeetingActionItemUpdated` / `ContextTaskUpdated` und Benachrichtigungen (`tasks:completed`).
- **Settings-Umbau:** *Kontext-Aufgaben* aus *„Meetings & Kalender“* (`2` Sub-Tabs) in eine eigene Kategorie *„Aufgaben & Kontext“* (`SettingsTab = 'tasks'`, insgesamt **`8` Settings-Kategorien**) ausgelagert inkl. `context_tasks_auto_complete`-Schalter.

### Vorher in `v1.9.11` ausgeliefert
- **Remote-MCP-Sync (Stufe 1 · Self-Hosted Opt-In Always-On MCP-Replik):** Konzept & Setup-Doku in `docs/CLOUD_SYNC.md`; geteilte Protokoll-Modelle & URL-Validierung (`crates/backtext-core/src/sync.rs`, `CLOUD_SYNC_FORMAT_VERSION = 1`); isolierte Replik-DB (`StorageEngine::open_replica`, `SecretVault::open_file_only`) samt Vorfilterung, SHA-256-Hash, atomarem Import & Kill-Switch (`crates/backtext-storage/src/cloud_sync.rs`, ohne Schema-Migration); Frische-Hinweis & `include_tasks`-Unterstützung in `crates/backtext-mcp/src/lib.rs`; eigenständiger headless Axum-Server `crates/backtext-sync-server` inkl. `Dockerfile`, `.dockerignore` & `docker-compose.example.yml`; Desktop-Sync-Client (`src-tauri/src/controller/cloud_sync.rs`), nicht-blockierender Daemon-Hook (`daemon_loop.rs`), 5 typisierte RPCs (`rpc.rs` / `rpcContract.ts`) sowie 4. MCP-Untertab `#mcp-subtab-sync` (`CloudSyncSection.tsx` in `McpAndPrivacyView.tsx`) inkl. kopierfertigem Hermes-Agent-YAML-Snippet.

### Vorher in `v1.9.10` ausgeliefert
- **Fix für rechte Modifier-Tasten (`⇧`, `⌥`, `⌘`, `⌃`):** `build_modifier_snapshot` / `resolve_polled_modifier_family` in `shortcut_engine.rs` (genutzt von `macos_modifier_poll::poll_flags` in `src-tauri/src/lib.rs`) werten `NX_DEVICEL*`/`NX_DEVICER*`-Bits autoritativ aus und fragen `CGEventSourceKeyState` nur noch im exklusiven Fallback (rechts vor links) ab, wenn die Familien-Maske ohne Device-Bit gesetzt ist. `extractPhysMods` in `main.swift` nutzt denselben exklusiven Fallback; `ShortcutTriggerPicker.tsx` priorisiert explizite native Seiten pro Familie vor DOM-Events (inkl. `nativeConfirmed`-Bereinigung, `DoubleTap`-Schutz und `KeyboardEvent.location`), abgesichert durch neue Rust- und Vitest-Tests.

### Vorher in `v1.9.9` ausgeliefert
- **Shortcut-Zuverlässigkeit & Testabdeckung:** Deterministische State-Machine & Konfliktprüfung in `shortcut_engine.rs`, `watcher_generation`-Race-Guard, `Arrow*`-Normalisierung, Rollback bei Rebind-Fehlern, macOS Dead-Key-Handling in `ShortcutTriggerPicker.tsx` sowie breite Rust- und Vitest-Suites.
- **Kontext-Aufgaben / Outlook-PWA-Fix:** AX-Depth/Node-Limits in `main.swift` erhöht, Chromium-/PWA-Chrome-only-Heuristik für Vision OCR (`decide_vision_ocr`), Dwell-Re-Check auf `MergedDuplicate` (`>= 8s`), formelle „Sie“-Anfragen & 1:1-E-Mail-Prior in `tasks.rs`.
- **Automatisches Meeting-Prep:** Migration v4 (`calendar_description`), EventKit/ICS-Notizen & Ort, Bereinigung von HTML/Teams/Zoom-Boilerplate (`sanitize_calendar_description`), Dossier aus Ordnern/Personen/Vorterminen/Aufgaben/Memory Search, asynchrone LLM-Veredelung beim Kalender-Sync & manueller Refresh-Button in `MeetingWorkspace.tsx` (`refresh_meeting_prep_brief`).
- **Beliebige Custom-LLM-Endpunkte:** Konfigurierbare Endpunkte (`CustomLlmEndpointsSection.tsx`) für OpenAI Chat Completions (`/chat/completions`), OpenAI Responses API (`/responses`) und Anthropic Messages API (`/messages`) inkl. LM-Studio-/Strata-Vorlagen, `/models`-Discovery, Verbindungstest, optionalem SecretVault-Key & Integration in Haupt-LLM, Chat-Model-Switcher und Diktat-Feinschliff.

### Vorher in `v1.9.8` ausgeliefert
- **Zuverlässigere Diktat-Shortcuts:** Fix über alle Tasten & Modi (`Fn`, Left/Right Modifier, Chords, `DoubleTap`, Key-Combos), 4s-`CGEventTap`-Watchdog, Sleep/Wake/Unlock-Reset, Auto-Restart-Supervisor, `pending_hold_release`-Race-Fix, `80 ms` Hold-Mindestdauer & `250 ms` Mic-Fallback.
- **Hybride Kontext-Aufgaben:** SQLite-Migration v3 (`context_tasks`), Offline-Vorfilter + Hybrid-LLM/Offline-Fallback (30/Tag LLM-Budget) + wörtliches Zitat-Grounding (`evidence_quote`) + 14-Tage-Dismiss-Dedup, Background-Batching + Post-Diktat-Hook, störungsfreie macOS-Notifications (`today:context-tasks`), Vorschlags-Inbox in `TodayView`, Sidebar-Badge, Settings-Untertab *„Kontext-Aufgaben“* & MCP `list_action_items` (`include_suggested`).

### Nächstes geparktes Großthema: **UI-Overhaul (UX-Vereinfachung)**
Der User wünscht sich ein deutlich ruhigeres, intuitiveres UI: **weniger Text**, **einfachere Menüs**, **intuitivere Bedienelemente** und **sauberere Oberflächen**.
Aktuelle Reibungspunkte im Bestand:
- **Zu viele Menü-Ebenen:** `8` Haupttabs in `AppSidebar.tsx`, **`8` Settings-Kategorien mit insgesamt `16` Sub-Tabs** (`9` direkt in `SettingsView.tsx` [~197 KB], `3` in `PrivacyShieldView.tsx`, `4` in `McpAndPrivacyView.tsx`) sowie eine **Doppel-Sidebar** im aktiven Meeting-Workspace (`MeetingWorkspace.tsx` + `AppSidebar.tsx`).
- **Hohe Textdichte & Box-in-Box-Chrome:** Viele Erklär-Absätze unter Schaltern/Karten statt kompakter `?`-Hinweise; teils inkonsistente Toggle-/Button-Stile.

Dafür wurden 4 UX-Richtungen entworfen (warten noch auf Auswahl durch den User vor einer Umsetzung):
1. **Calm Editorial** — `7 → 4` Menüs, offene Listen mit Haarlinien statt Box-in-Box, `?`-Tooltips, durchsuchbares Einspalten-Einstellungsblatt mit eingeklapptem „Erweitert“.
2. **macOS Native Studio** — Transluzente Favoriten-Sidebar, kompakte macOS-Toolbar oben, echte iOS/macOS-Switches in Inset-Listen, Einstellungen als `⌘,`-Overlay-Sheet (4 Kategorien).
3. **3-Hub Focus Flow** — Keine linke App-Sidebar mehr (löst Doppel-Sidebar), zentrierte 3-Tab-Kapsel oben (*Heute · Meetings · Einstellungen*), Settings mit **Einfach / Experte**-Toggle (Standard: 6 Kern-Schalter).
4. **Command-First Workspace** — Schmale 56px Icon-Rail, zentrierte Smart-Leiste oben (`⌘K`, ersetzt unteres `UnifiedCommandDock`), optionaler Slide-In-Inspector rechts nur bei Bedarf.

> **Wichtige Arbeitsregel:** Vor einer größeren UI-Umstellung zuerst beim User klären, welche der 4 Richtungen (oder Hybrid-Kombination, z. B. *Top-Kapsel + macOS-Switches*) umgesetzt werden soll. Beim Refactoring insbesondere `SettingsView.tsx` sauber in fokussierte Sub-Komponenten zerlegen und sicherstellen, dass bestehende Tests (`src/__tests__/*.test.tsx`) angepasst oder sauber weitergeführt werden.
