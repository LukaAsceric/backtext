# Remote-MCP-Sync — Konzept & Betrieb (Stufe 1)

Dieses Dokument beschreibt **Stufe 1** der optionalen Remote-Verfügbarkeit von `backtext`: eine **Self-Hosted Opt-In Always-On MCP-Replik** (`backtext-sync-server`). Das zugrunde liegende Protokoll (`CloudSyncSnapshot` v1) ist bewusst so gestaltet, dass es später unverändert als Basis für **Stufe 2** (Delta-Sync & Writeback-Inbox) und **Stufe 3** (optionales Multi-Tenant-SaaS) dient.

---

## 1. Ziel & Architekturüberblick

Bisher läuft der `backtext`-MCP-Server ausschließlich lokal (`stdio` oder `127.0.0.1:39421`) auf dem Mac. Ist der Mac zugeklappt oder offline, verlieren Remote-Agenten (z. B. **Hermes Agent** auf einem Gateway-Server) den Zugriff.

In **Stufe 1** schiebt die Desktop-App **per Opt-In** in konfigurierbarem Intervall (15–3600 s, Standard 60 s) eine **vorgefilterte, kanonisch sortierte und gzip-komprimierte Teilmenge** als Einweg-Snapshot (`Mac → Server`) auf eine eigene `backtext-sync-server`-Instanz:

```text
┌────────────────────────────────────┐        HTTPS + Bearer BACKTEXT_SYNC_TOKEN
│  macOS: backtext-desktop (Master)  │ ────── POST /sync/push (gzip JSON v1) ───► ┌──────────────────────────────────────┐
│  • SQLCipher + macOS Keychain      │ ◄───── GET  /sync/status ───────────────── │  Linux/Docker: backtext-sync-server  │
│  • Privacy Gate + Secret Scrubber  │ ────── DELETE /sync/data (Kill-Switch) ──► │  • Isolierte SQLCipher-Replik        │
│  • Vorfilterung + SHA-256-Hash     │                                            │    (eigener 0600 file-only Key)      │
└────────────────────────────────────┘                                            │  • Kein Demo-Seeding                 │
                                                                                  │  • Atomarer Import + FTS5/Vektor-Idx │
                                                                                  │  • Kein /api/invoke, kein /api/events│
                                                                                  └──────────────────▲───────────────────┘
                                                                                                     │
                                                                        Bearer BACKTEXT_MCP_TOKEN    │  POST/GET/DELETE /mcp
                                                                        (separates Read-Only-Token)  │  (Streamable HTTP)
                                                                                  ┌──────────────────┴───────────────────┐
                                                                                  │  Remote-Agent (z. B. Hermes Agent)   │
                                                                                  │  ~/.hermes/config.yaml + .env        │
                                                                                  └──────────────────────────────────────┘
```

### Warum ohne SQLite-Schema-Migration?
`LATEST_SCHEMA_VERSION` bleibt bei **`4`**. Alle neuen Zustände liegen in `kv_settings` (`cloud_sync_settings`, `cloud_sync_status` auf dem Mac; `cloud_sync_replica_meta` auf dem Server) sowie `cloud_sync_token` im verschlüsselten `SecretVault`.

---

## 2. Datenformat (`CloudSyncSnapshot` v1) & Vorfilterung

Definiert in `crates/backtext-core/src/sync.rs` (`CLOUD_SYNC_FORMAT_VERSION = 1`):

```json
{
  "format_version": 1,
  "app_version": "1.9.10",
  "exported_at": "2026-12-15T09:00:00Z",
  "device_name": "MacBook Pro",
  "content_hash": "<sha256-hex über {format_version, policy, payload}>",
  "policy": { "max_history_days": 90, "include_meetings": true, ... },
  "counts": { "meetings": 12, "context_tasks": 5, ... },
  "payload": { ... }
}
```

### Konfigurierbare Kategorien (`CloudSyncSettings`)

| Feld | Standard | Hinweis |
|---|---|---|
| `enabled` | `false` | Striktes Opt-In |
| `include_meetings` | `true` | Meetings, Notizen, Zusammenfassungen, verknüpfte Ordner |
| `include_transcripts` | `false` | Nur aktivierbar, wenn `include_meetings = true` |
| `include_screenshare_ocr` | `false` | Nur OCR-Texte & Slide-Titel (ohne Bilder); erfordert `include_meetings = true` |
| `include_tasks` | `true` | Kontext-Aufgaben ohne `status = "dismissed"`; `accepted` bleibt auch über `max_history_days` hinaus erhalten |
| `include_persons` | `true` | Personen & offene Zusagen (ohne Voiceprints) |
| `include_profile` | `true` | Nutzerprofil, Vokabular, aktive gelernte Präferenzen (ohne Voiceprint) |
| `include_recipes` | `true` | Rezepte / Prompt-Vorlagen |
| `include_dictations` | `false` | Diktat-Verlauf |
| `include_context_snapshots` | `false` | Ambient-Snapshots & Arbeits-Episoden |
| `include_clipboard` | `false` | Gefilterte Zwischenablage |

### Niemals übertragen (harte Ausschlussliste)
- `master.key`, `secrets.vault.enc`, API-Keys, `http.token`
- `self_voiceprint` sowie Personen-/Teilnehmer-Voiceprints (`voiceprint_blob`, `samples`, `confidence`)
- `screenshare_frames.image_data_url` sowie eingebettete `data:image/...`-URIs in Meeting-Notizen (via `strip_inline_data_images`)
- Lokale Tabellen: `chat_messages`, `privacy_rules`, `meeting_note_revisions`, `speaker_merge_history`, `meeting_templates`
- Verworfene Kontext-Aufgaben (`status = "dismissed"`)

Beim Import auf dem Server werden alle Listen defensiv erneut bereinigt, `REPLICA_DATA_TABLES` (inkl. lokaler Tabellen) geleert, Embeddings außerhalb des SQLite-Locks berechnet und alle Daten samt FTS5-/Vektor-Index in **einer einzigen Transaktion** ersetzt. `mcp_audit_logs` bleiben bei regulären Pushes erhalten.

### Read-Only in Stufe 1 & Staleness-Hinweis
- **Kein Writeback:** Da Stufe 1 eine Einweg-Replik ohne Writeback-Inbox ist, erzwingt `CloudSyncPolicyProjection::to_replica_mcp_policy()` strikt `allow_agent_writeback: false`. Aufrufe von `remember_agent_insight` liefern einen sauberen Tool-Fehler, statt beim nächsten Push still überschrieben zu werden.
- **Kontext-Aufgaben ohne Live-Snapshots:** Ist `include_tasks = true` und `include_context_snapshots = false`, liefert `list_action_items` auf der Replik trotzdem die explizit synchronisierten Aufgaben (inkl. älterer `accepted`-Einträge).
- **Frische-Hinweis:** `build_live_context_markdown` (`get_live_context`) ergänzt auf Repliken automatisch einen `> **Remote-Replica-Hinweis:**`-Block mit Zeitstempel, relativem Alter und `device_name`.

---

## 3. Sicherheitsmodell & ehrliche E2EE-Grenze

- **Kein Zero-Knowledge-E2EE für die synchronisierte Teilmenge:** Damit der Remote-Server FTS5-Volltextsuche und MCP-Tools ausführen kann, während dein Mac offline ist, muss er die freigegebene Teilmenge im Arbeitsspeicher lesen können. Auf der Festplatte verschlüsselt `StorageEngine::open_replica` die Datenbank jedoch mit **SQLCipher (AES-256)** und einem eigenen `0600`-`master.key` im Server-Datenverzeichnis (`SecretVault::open_file_only` — kollidiert auch bei lokalem macOS-Test nie mit der Desktop-Keychain).
- **Transport:** `normalize_cloud_sync_server_url` erzwingt `https://` für alle Nicht-Loopback-Hosts (sofern `allow_insecure_http` nicht explizit für privates LAN/VPN aktiviert wird). Der Desktop-Client nutzt `reqwest::redirect::Policy::none()`, sodass `3xx`-Weiterleitungen niemals das Bearer-Token an fremde Hosts weiterreichen.
- **Strikte Token-Trennung:** Der Server verweigert den Start, wenn `BACKTEXT_SYNC_TOKEN` oder `BACKTEXT_MCP_TOKEN` kürzer als **24 Zeichen** sind, Leer-/Steuerzeichen enthalten oder identisch sind.
  - `/sync/*` akzeptiert ausschließlich `BACKTEXT_SYNC_TOKEN`.
  - `/mcp` akzeptiert ausschließlich `BACKTEXT_MCP_TOKEN`.
  - Beide Tokens werden zeitkonstant verglichen (`constant_time_eq`).
- **Reduzierte Angriffsfläche:** `backtext-sync-server` exponiert **weder** `/api/invoke/:cmd` **noch** `/api/events`. Optional prüft `BACKTEXT_SYNC_ALLOWED_HOSTS` den `Host`-Header (fail-closed mit `403`).
- **DoS-Schutz:** `POST /sync/push` begrenzt den HTTP-Body auf **16 MiB** und die entpackte gzip-Nutzlast auf **64 MiB** (`413 Payload Too Large` gegen gzip-Bomben). Gleichzeitige Pushes/Deletes werden per `tokio::sync::Mutex` serialisiert. `content_hash` wird immer vor dem `unchanged`-Kurzschluss neu berechnet.
- **Kill-Switch (`DELETE /sync/data`):** Löscht alle Tabellen inkl. `mcp_audit_logs` und `kv_settings`, setzt `mcp_policy` auf `empty_replica_mcp_policy()`, invalidiert alle aktiven MCP-Sessions (nächster Call liefert `404`) und setzt auf dem Desktop `settings.enabled = false`, damit der Daemon nicht sofort erneut hochlädt.

---

## 4. HTTP-API-Vertrag (`backtext-sync-server`)

| Methode & Pfad | Auth | Verhalten |
|---|---|---|
| `GET /health` | keine | `{ status, service, version, format_version, db_encrypted }` (keine Nutzerdaten) |
| `GET /sync/status` | `SYNC_TOKEN` | Server-Version, `has_replica`, `CloudSyncReplicaMeta` |
| `POST /sync/push` | `SYNC_TOKEN` | Plain JSON oder `Content-Encoding: gzip` (max. 16 MiB / 64 MiB entpackt). Optional `X-Backtext-Force-Import: 1`. Bei identischem `content_hash` → `{ ok: true, unchanged: true }` und Update von `last_checked_at`. |
| `DELETE /sync/data` | `SYNC_TOKEN` | Vollständiges Löschen der Replik + Session-Invalidierung |
| `POST /mcp` | `MCP_TOKEN` | Streamable HTTP JSON-RPC 2.0 (1 MiB Limit, `MCP-Session-Id`-Lifecycle, `202` für Notifications) |
| `GET /mcp` | `MCP_TOKEN` | `405 Method Not Allowed` (`Allow: POST, DELETE`) wenn `Accept` `text/event-stream` ohne `application/json` anfordert; sonst `200` Info-JSON |
| `DELETE /mcp` | `MCP_TOKEN` | Beendet `MCP-Session-Id` (`204` / `404` / `400`) |

---

## 5. Self-Hosted Setup (Docker Compose + Hermes Agent)

### 1. Zwei getrennte Tokens erzeugen
```bash
export BACKTEXT_SYNC_TOKEN="$(openssl rand -hex 32)"
export BACKTEXT_MCP_TOKEN="$(openssl rand -hex 32)"
```

### 2. Server starten (aus dem Repository-Wurzelverzeichnis)
```bash
docker compose -f crates/backtext-sync-server/docker-compose.example.yml up -d --build
```
Alternativ lassen sich die Tokens über `BACKTEXT_SYNC_TOKEN_FILE` und `BACKTEXT_MCP_TOKEN_FILE` einbinden.

### 3. Per HTTPS für den Mac erreichbar machen
Der Compose-Dienst bindet standardmäßig nur an `127.0.0.1:8787`. Beispiel mit Tailscale Serve:
```bash
tailscale serve --bg http://127.0.0.1:8787
```
*(Oder über Caddy/Nginx mit TLS-Zertifikat; optional `BACKTEXT_SYNC_ALLOWED_HOSTS` setzen.)*

### 4. In `backtext` und Hermes Agent verbinden
- **In `backtext` (macOS):** *Einstellungen → MCP Server → Remote-Sync* öffnen, HTTPS-URL und **`BACKTEXT_SYNC_TOKEN`** eintragen, Kategorien wählen, *Speichern*, *Verbindung testen* und *Jetzt synchronisieren*.
- **In Hermes Agent:** `BACKTEXT_MCP_TOKEN=...` in `~/.hermes/.env` ablegen und das kopierfertige Snippet aus dem Tab *Remote-Sync* in `~/.hermes/config.yaml` übernehmen (läuft Hermes auf demselben Host, genügt `url: "http://127.0.0.1:8787/mcp"`):
  ```yaml
  mcp_servers:
    backtext:
      url: "http://127.0.0.1:8787/mcp"
      headers:
        Authorization: "Bearer ${BACKTEXT_MCP_TOKEN}"
        X-MCP-Client-Name: "hermes-agent"
      connect_timeout: 15
      timeout: 60
      sampling:
        enabled: false
  ```

---

## 6. Roadmap: Stufe 2 & Stufe 3

- **Stufe 2 (Delta-Sync & Writeback):** `sync_tombstones` + inkrementelle Deltas statt Full-Snapshot-Push, Writeback-Inbox (`GET /sync/inbox`) für offline erzeugte `remember_agent_insight`-Einträge (mit Review/Merge auf dem Mac), sowie mehrere gescopte MCP-Tokens pro Agent.
- **Stufe 3 (Optionales Multi-Tenant-SaaS):** Mandantenfähigkeit (getrennte Datenbanken/Keys pro Nutzer), OAuth 2.1 / PKCE (kompatibel mit Remote-MCP-Clients), Quotas & Billing — auf Basis desselben `CloudSyncSnapshot`/Delta-Vertrags.
