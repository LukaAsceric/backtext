use super::AppController;
use anyhow::{anyhow, bail, Context, Result};
use backtext_core::*;
use backtext_storage::{secrets, StorageEngine};
use chrono::{DateTime, Utc};
use flate2::{write::GzEncoder, Compression};
use reqwest::header;
use serde::Deserialize;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SYNC_TEST_TIMEOUT_SECS: u64 = 10;
const SYNC_PUSH_TIMEOUT_SECS: u64 = 60;
const SYNC_PURGE_TIMEOUT_SECS: u64 = 30;
const MAX_ERROR_SNIPPET_CHARS: usize = 240;

struct InFlightGuard(Arc<AtomicBool>);

impl InFlightGuard {
    fn try_acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(Arc::clone(flag)))
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn resolve_default_device_name() -> String {
    for var in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(raw) = std::env::var(var) {
            let clean: String = raw
                .trim()
                .trim_end_matches(".local")
                .chars()
                .take(80)
                .collect();
            if !clean.is_empty() {
                return clean;
            }
        }
    }
    "Mac".to_string()
}

fn effective_device_name(settings: &CloudSyncSettings) -> String {
    let trimmed = settings.device_name.trim();
    if trimmed.is_empty() {
        resolve_default_device_name()
    } else {
        trimmed.chars().take(80).collect()
    }
}

fn validate_sync_token(token: &str) -> Result<()> {
    if token.len() < MIN_CLOUD_SYNC_TOKEN_LEN {
        bail!("Das SYNC-Token muss mindestens {MIN_CLOUD_SYNC_TOKEN_LEN} Zeichen lang sein.");
    }
    if token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("Das SYNC-Token darf keine Leer- oder Steuerzeichen enthalten.");
    }
    Ok(())
}

pub(crate) fn build_sync_http_client(timeout_secs: u64) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        // Never follow redirects automatically so the Bearer token is never leaked to another host.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("backtext-desktop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .context("HTTP-Client für Remote-Sync konnte nicht erstellt werden")
}

fn redact_token(msg: &str, token: &str) -> String {
    if token.is_empty() {
        msg.to_string()
    } else {
        msg.replace(token, "[REDACTED]")
    }
}

fn build_cloud_sync_state_blocking(
    storage: &StorageEngine,
    preview_override: Option<CloudSyncCounts>,
) -> Result<CloudSyncStateResponse> {
    let mut settings = storage.get_cloud_sync_settings()?;
    if settings.device_name.trim().is_empty() {
        settings.device_name = resolve_default_device_name();
    }
    let has_sync_token = storage.secrets().has_secret(secrets::KEY_CLOUD_SYNC_TOKEN);
    let status = storage.get_cloud_sync_status()?;
    let preview_counts = match preview_override {
        Some(counts) => counts,
        None => {
            storage
                .export_cloud_sync_snapshot(
                    &settings,
                    env!("CARGO_PKG_VERSION"),
                    &effective_device_name(&settings),
                )?
                .counts
        }
    };
    let hermes_config_yaml = render_hermes_mcp_snippet(&settings.server_url);
    Ok(CloudSyncStateResponse {
        settings,
        has_sync_token,
        status,
        preview_counts,
        hermes_config_yaml,
    })
}

fn extract_server_error(body: &str, token: &str) -> String {
    let raw = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    let clean = redact_token(&raw, token);
    clean.chars().take(MAX_ERROR_SNIPPET_CHARS).collect()
}

#[derive(Deserialize)]
struct SyncStatusApiResponse {
    version: Option<String>,
    #[serde(default)]
    has_replica: bool,
    replica: Option<SyncReplicaTimestamp>,
}

#[derive(Deserialize)]
struct SyncReplicaTimestamp {
    last_synced_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize, Default)]
struct SyncPushApiResponse {
    #[serde(default)]
    unchanged: bool,
}

enum PreparedSnapshot {
    Skipped {
        counts: CloudSyncCounts,
    },
    Ready {
        content_hash: String,
        counts: CloudSyncCounts,
        raw_bytes: u64,
        compressed_body: Vec<u8>,
    },
}

impl AppController {
    async fn load_cloud_sync_state(
        &self,
        preview_override: Option<CloudSyncCounts>,
    ) -> Result<CloudSyncStateResponse> {
        let storage = self.storage.clone();
        tokio::task::spawn_blocking(move || {
            build_cloud_sync_state_blocking(&storage, preview_override)
        })
        .await
        .map_err(|e| anyhow!("Remote-Sync-Status konnte nicht geladen werden: {e}"))?
    }

    pub async fn get_cloud_sync_state(&self) -> Result<CloudSyncStateResponse> {
        self.load_cloud_sync_state(None).await
    }

    pub async fn save_cloud_sync_settings(
        &self,
        settings: CloudSyncSettings,
        sync_token: Option<String>,
        clear_sync_token: bool,
    ) -> Result<CloudSyncStateResponse> {
        let mut normalized = settings.normalized();
        if !normalized.server_url.is_empty() || normalized.enabled {
            normalized.server_url = normalize_cloud_sync_server_url(
                &normalized.server_url,
                normalized.allow_insecure_http,
            )
            .map_err(anyhow::Error::msg)?;
        }

        let new_token = sync_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref tok) = new_token {
            validate_sync_token(tok)?;
        }

        let currently_has_token = self
            .storage
            .secrets()
            .has_secret(secrets::KEY_CLOUD_SYNC_TOKEN);
        let will_have_token = if new_token.is_some() {
            true
        } else if clear_sync_token {
            false
        } else {
            currently_has_token
        };

        if normalized.enabled && !will_have_token {
            bail!(
                "Zum Aktivieren des Remote-Sync ist ein SYNC-Token (mindestens {MIN_CLOUD_SYNC_TOKEN_LEN} Zeichen) erforderlich."
            );
        }

        if let Some(ref tok) = new_token {
            self.storage
                .secrets()
                .set_secret(secrets::KEY_CLOUD_SYNC_TOKEN, tok)?;
        } else if clear_sync_token {
            self.storage
                .secrets()
                .delete_secret(secrets::KEY_CLOUD_SYNC_TOKEN)?;
        }

        self.storage.save_cloud_sync_settings(&normalized)?;

        let mut status = self.storage.get_cloud_sync_status()?;
        status.last_error = None;
        status.state = if normalized.enabled {
            if status.state == "disabled" {
                "idle".to_string()
            } else {
                status.state
            }
        } else {
            "disabled".to_string()
        };
        self.storage.save_cloud_sync_status(&status)?;

        self.load_cloud_sync_state(None).await
    }

    pub async fn test_cloud_sync_connection(
        &self,
        server_url: Option<String>,
        allow_insecure_http: Option<bool>,
        sync_token: Option<String>,
    ) -> Result<CloudSyncTestResult> {
        let saved = self.storage.get_cloud_sync_settings()?;
        let raw_url = server_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&saved.server_url);
        let allow_http = allow_insecure_http.unwrap_or(saved.allow_insecure_http);
        let normalized_url = match normalize_cloud_sync_server_url(raw_url, allow_http) {
            Ok(u) => u,
            Err(message) => {
                return Ok(CloudSyncTestResult {
                    ok: false,
                    message,
                    server_version: None,
                    has_replica: false,
                    last_synced_at: None,
                    latency_ms: 0,
                });
            }
        };

        let token = match sync_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.storage
                    .secrets()
                    .get_secret(secrets::KEY_CLOUD_SYNC_TOKEN)
            }) {
            Some(tok) if !tok.is_empty() => tok,
            _ => {
                return Ok(CloudSyncTestResult {
                    ok: false,
                    message: "Kein SYNC-Token angegeben oder gespeichert.".to_string(),
                    server_version: None,
                    has_replica: false,
                    last_synced_at: None,
                    latency_ms: 0,
                });
            }
        };

        let client = build_sync_http_client(SYNC_TEST_TIMEOUT_SECS)?;
        let started = Instant::now();
        let resp = match client
            .get(format!("{normalized_url}/sync/status"))
            .bearer_auth(&token)
            .send()
            .await
        {
            Ok(r) => r,
            Err(err) => {
                return Ok(CloudSyncTestResult {
                    ok: false,
                    message: format!(
                        "Verbindung fehlgeschlagen: {}",
                        redact_token(&err.to_string(), &token)
                    ),
                    server_version: None,
                    has_replica: false,
                    last_synced_at: None,
                    latency_ms: started.elapsed().as_millis() as u64,
                });
            }
        };
        let latency_ms = started.elapsed().as_millis() as u64;
        let code = resp.status();

        if code.is_redirection() {
            return Ok(CloudSyncTestResult {
                ok: false,
                message: format!(
                    "Server hat eine Weiterleitung (HTTP {}) geliefert. Bitte die finale Basis-URL ohne Redirect eintragen.",
                    code.as_u16()
                ),
                server_version: None,
                has_replica: false,
                last_synced_at: None,
                latency_ms,
            });
        }
        if code == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(CloudSyncTestResult {
                ok: false,
                message: "Authentifizierung fehlgeschlagen (HTTP 401). Bitte BACKTEXT_SYNC_TOKEN prüfen (nicht das MCP-Token).".to_string(),
                server_version: None,
                has_replica: false,
                last_synced_at: None,
                latency_ms,
            });
        }
        let body = resp.text().await.unwrap_or_default();
        if !code.is_success() {
            let detail = extract_server_error(&body, &token);
            return Ok(CloudSyncTestResult {
                ok: false,
                message: if detail.is_empty() {
                    format!("Server antwortete mit HTTP {}.", code.as_u16())
                } else {
                    format!("Server antwortete mit HTTP {}: {detail}", code.as_u16())
                },
                server_version: None,
                has_replica: false,
                last_synced_at: None,
                latency_ms,
            });
        }

        let parsed: SyncStatusApiResponse = match serde_json::from_str(&body) {
            Ok(p) => p,
            Err(_) => {
                return Ok(CloudSyncTestResult {
                    ok: false,
                    message: "Unerwartete Antwort — ist unter dieser URL wirklich ein backtext-sync-server erreichbar?".to_string(),
                    server_version: None,
                    has_replica: false,
                    last_synced_at: None,
                    latency_ms,
                });
            }
        };

        let ver_label = parsed
            .version
            .as_deref()
            .map(|v| format!(" v{v}"))
            .unwrap_or_default();
        Ok(CloudSyncTestResult {
            ok: true,
            message: format!("Verbindung erfolgreich (backtext-sync-server{ver_label})."),
            server_version: parsed.version,
            has_replica: parsed.has_replica,
            last_synced_at: parsed.replica.and_then(|r| r.last_synced_at),
            latency_ms,
        })
    }

    pub async fn trigger_cloud_sync(
        &self,
        force: bool,
        require_enabled: bool,
    ) -> Result<CloudSyncRunResult> {
        let Some(_guard) = InFlightGuard::try_acquire(&self.cloud_sync_in_flight) else {
            let state = self.load_cloud_sync_state(None).await?;
            return Ok(CloudSyncRunResult {
                ok: true,
                skipped: true,
                unchanged: true,
                compressed_bytes: 0,
                raw_bytes: 0,
                counts: state.preview_counts.clone(),
                state,
            });
        };

        let settings = self.storage.get_cloud_sync_settings()?;
        if require_enabled && !settings.enabled {
            let state = self.load_cloud_sync_state(None).await?;
            return Ok(CloudSyncRunResult {
                ok: true,
                skipped: true,
                unchanged: true,
                compressed_bytes: 0,
                raw_bytes: 0,
                counts: state.preview_counts.clone(),
                state,
            });
        }

        let server_url =
            normalize_cloud_sync_server_url(&settings.server_url, settings.allow_insecure_http)
                .map_err(anyhow::Error::msg)?;
        let token = self
            .storage
            .secrets()
            .get_secret(secrets::KEY_CLOUD_SYNC_TOKEN)
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| {
                anyhow!("Kein SYNC-Token gespeichert. Bitte zuerst das Token hinterlegen und speichern.")
            })?;

        let mut status = self.storage.get_cloud_sync_status()?;
        let prev_hash = status.last_content_hash.clone();
        let prev_url = status.last_server_url.clone();
        let device_name = effective_device_name(&settings);
        let storage_for_export = self.storage.clone();
        let settings_for_export = settings.clone();
        let server_url_for_check = server_url.clone();

        let prepared = tokio::task::spawn_blocking(move || -> Result<PreparedSnapshot> {
            let snapshot = storage_for_export.export_cloud_sync_snapshot(
                &settings_for_export,
                env!("CARGO_PKG_VERSION"),
                &device_name,
            )?;
            let counts = snapshot.counts.clone();
            let content_hash = snapshot.content_hash.clone();
            if !force
                && prev_hash.as_deref() == Some(content_hash.as_str())
                && prev_url.as_deref() == Some(server_url_for_check.as_str())
            {
                return Ok(PreparedSnapshot::Skipped { counts });
            }
            let raw = serde_json::to_vec(&snapshot)?;
            let raw_bytes = raw.len() as u64;
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&raw)?;
            let compressed_body = encoder.finish()?;
            Ok(PreparedSnapshot::Ready {
                content_hash,
                counts,
                raw_bytes,
                compressed_body,
            })
        })
        .await
        .map_err(|e| anyhow!("Snapshot-Export fehlgeschlagen: {e}"))??;

        let (content_hash, counts, raw_bytes, compressed_body) = match prepared {
            PreparedSnapshot::Skipped { counts } => {
                let state = self.load_cloud_sync_state(Some(counts.clone())).await?;
                return Ok(CloudSyncRunResult {
                    ok: true,
                    skipped: true,
                    unchanged: true,
                    compressed_bytes: 0,
                    raw_bytes: 0,
                    counts,
                    state,
                });
            }
            PreparedSnapshot::Ready {
                content_hash,
                counts,
                raw_bytes,
                compressed_body,
            } => (content_hash, counts, raw_bytes, compressed_body),
        };

        let compressed_bytes = compressed_body.len() as u64;
        status.last_attempt_at = Some(Utc::now());

        let client = build_sync_http_client(SYNC_PUSH_TIMEOUT_SECS)?;
        let mut req = client
            .post(format!("{server_url}/sync/push"))
            .bearer_auth(&token)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_ENCODING, "gzip");
        if force {
            req = req.header("x-backtext-force-import", "1");
        }

        let resp = match req.body(compressed_body).send().await {
            Ok(r) => r,
            Err(err) => {
                let msg = format!(
                    "Upload fehlgeschlagen: {}",
                    redact_token(&err.to_string(), &token)
                );
                status.state = "error".to_string();
                status.last_error = Some(msg.clone());
                let _ = self.storage.save_cloud_sync_status(&status);
                bail!(msg);
            }
        };

        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !code.is_success() {
            let msg = if code.is_redirection() {
                format!(
                    "Server hat eine Weiterleitung (HTTP {}) geliefert. Bitte finale Basis-URL ohne Redirect prüfen.",
                    code.as_u16()
                )
            } else if code == reqwest::StatusCode::UNAUTHORIZED {
                "Authentifizierung fehlgeschlagen (HTTP 401). Bitte BACKTEXT_SYNC_TOKEN prüfen."
                    .to_string()
            } else if code == reqwest::StatusCode::PAYLOAD_TOO_LARGE {
                "Snapshot überschreitet das Server-Limit (HTTP 413). Bitte Historie (Tage) oder Transkripte/Kontext reduzieren."
                    .to_string()
            } else {
                let detail = extract_server_error(&body, &token);
                if detail.is_empty() {
                    format!("Sync-Server antwortete mit HTTP {}.", code.as_u16())
                } else {
                    format!(
                        "Sync-Server antwortete mit HTTP {}: {detail}",
                        code.as_u16()
                    )
                }
            };
            status.state = "error".to_string();
            status.last_error = Some(msg.clone());
            let _ = self.storage.save_cloud_sync_status(&status);
            bail!(msg);
        }

        let parsed: SyncPushApiResponse = serde_json::from_str(&body).unwrap_or_default();
        let now = Utc::now();
        status.state = "synced".to_string();
        status.last_synced_at = Some(now);
        status.last_attempt_at = Some(now);
        status.last_content_hash = Some(content_hash);
        status.last_server_url = Some(server_url);
        status.last_payload_bytes = compressed_bytes;
        status.last_counts = Some(counts.clone());
        status.last_error = None;
        self.storage.save_cloud_sync_status(&status)?;

        let state = self.load_cloud_sync_state(Some(counts.clone())).await?;
        Ok(CloudSyncRunResult {
            ok: true,
            skipped: false,
            unchanged: parsed.unchanged,
            compressed_bytes,
            raw_bytes,
            counts,
            state,
        })
    }

    pub async fn purge_cloud_sync_remote(&self) -> Result<CloudSyncStateResponse> {
        let Some(_guard) = InFlightGuard::try_acquire(&self.cloud_sync_in_flight) else {
            bail!("Ein Sync läuft gerade — bitte kurz warten und erneut versuchen.");
        };

        let mut settings = self.storage.get_cloud_sync_settings()?;
        let server_url =
            normalize_cloud_sync_server_url(&settings.server_url, settings.allow_insecure_http)
                .map_err(anyhow::Error::msg)?;
        let token = self
            .storage
            .secrets()
            .get_secret(secrets::KEY_CLOUD_SYNC_TOKEN)
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| anyhow!("Kein SYNC-Token gespeichert."))?;

        let client = build_sync_http_client(SYNC_PURGE_TIMEOUT_SECS)?;
        let resp = client
            .delete(format!("{server_url}/sync/data"))
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|err| {
                anyhow!(
                    "Löschen auf dem Server fehlgeschlagen: {}",
                    redact_token(&err.to_string(), &token)
                )
            })?;

        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !code.is_success() {
            if code.is_redirection() {
                bail!(
                    "Server hat eine Weiterleitung (HTTP {}) geliefert. Daten wurden nicht gelöscht.",
                    code.as_u16()
                );
            }
            let detail = extract_server_error(&body, &token);
            if detail.is_empty() {
                bail!("Server-Löschung fehlgeschlagen (HTTP {}).", code.as_u16());
            }
            bail!(
                "Server-Löschung fehlgeschlagen (HTTP {}): {detail}",
                code.as_u16()
            );
        }

        // Disable automatic sync so the background daemon does not immediately re-upload.
        settings.enabled = false;
        self.storage.save_cloud_sync_settings(&settings)?;

        let status = CloudSyncStatus {
            state: "disabled".to_string(),
            last_attempt_at: Some(Utc::now()),
            ..Default::default()
        };
        self.storage.save_cloud_sync_status(&status)?;

        self.load_cloud_sync_state(None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::{header as axum_header, StatusCode},
        routing::get,
        Router,
    };
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn save_settings_rejects_enabled_without_token_and_short_token() {
        let dir = std::env::temp_dir().join(format!("bt_cs_{}", uuid::Uuid::new_v4().simple()));
        let ctrl = AppController::open_at(dir.join("backtext.db")).unwrap();

        let enabled_no_token = CloudSyncSettings {
            enabled: true,
            server_url: "https://sync.example.com".into(),
            ..Default::default()
        };
        assert!(ctrl
            .save_cloud_sync_settings(enabled_no_token.clone(), None, false)
            .await
            .is_err());

        // Short token must also be rejected without mutating settings.
        assert!(ctrl
            .save_cloud_sync_settings(enabled_no_token.clone(), Some("short".into()), false)
            .await
            .is_err());
        assert!(!ctrl.storage.get_cloud_sync_settings().unwrap().enabled);

        // Valid token succeeds and is stored strictly in SecretVault.
        let tok = "sync_token_0123456789abcdef0123456789";
        let state = ctrl
            .save_cloud_sync_settings(enabled_no_token, Some(tok.into()), false)
            .await
            .unwrap();
        assert!(state.settings.enabled);
        assert!(state.has_sync_token);
        assert_eq!(state.status.state, "idle");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sync_http_client_does_not_follow_redirects() {
        let app = Router::new().route(
            "/sync/status",
            get(|| async {
                (
                    StatusCode::TEMPORARY_REDIRECT,
                    [(axum_header::LOCATION, "http://127.0.0.1:9/leak")],
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let dir = std::env::temp_dir().join(format!("bt_cs_r_{}", uuid::Uuid::new_v4().simple()));
        let ctrl = AppController::open_at(dir.join("backtext.db")).unwrap();
        let res = ctrl
            .test_cloud_sync_connection(
                Some(format!("http://{addr}")),
                Some(false),
                Some("sync_token_0123456789abcdef0123456789".into()),
            )
            .await
            .unwrap();
        assert!(!res.ok);
        assert!(res.message.contains("Weiterleitung"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
