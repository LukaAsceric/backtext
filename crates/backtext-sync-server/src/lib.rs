use anyhow::{bail, Result};
use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use backtext_core::{
    CloudSyncReplicaMeta, CloudSyncSnapshot, EventBus, CLOUD_SYNC_FORMAT_VERSION,
    MIN_CLOUD_SYNC_TOKEN_LEN,
};
use backtext_mcp::McpServer;
use backtext_storage::{cloud_sync::compute_cloud_sync_hash, StorageEngine};
use chrono::Utc;
use flate2::read::GzDecoder;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::Arc;
use tower_http::cors::{Any, CorsLayer};

/// Maximum compressed (or plain JSON) HTTP body accepted by `POST /sync/push`.
pub const MAX_SYNC_BODY_BYTES: usize = 16 * 1024 * 1024;
/// Maximum decompressed payload size accepted from gzip-encoded `POST /sync/push` requests.
pub const MAX_UNCOMPRESSED_SYNC_BYTES: usize = 64 * 1024 * 1024;
/// Maximum HTTP body accepted by `POST /mcp`.
pub const MAX_MCP_BODY_BYTES: usize = 1024 * 1024;
const MAX_MCP_SESSION_TRACKING: usize = 256;

#[derive(Debug, Clone)]
pub struct SyncServerConfig {
    pub sync_token: String,
    pub mcp_token: String,
    pub allowed_hosts: Vec<String>,
}

fn validate_token(label: &str, value: &str) -> Result<()> {
    if value.len() < MIN_CLOUD_SYNC_TOKEN_LEN {
        bail!(
            "{label} muss mindestens {MIN_CLOUD_SYNC_TOKEN_LEN} Zeichen lang sein (aktuell {}).",
            value.len()
        );
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("{label} darf keine Leer- oder Steuerzeichen enthalten.");
    }
    Ok(())
}

fn normalize_host_without_port(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_bracket) = trimmed.strip_prefix('[') {
        let (ip_part, rest) = after_bracket.split_once(']')?;
        if !rest.is_empty() && !rest.starts_with(':') {
            return None;
        }
        return Some(format!("[{ip_part}]"));
    }
    let bare = trimmed.split_once(':').map(|(h, _)| h).unwrap_or(&trimmed);
    if bare.is_empty() {
        None
    } else {
        Some(bare.to_string())
    }
}

impl SyncServerConfig {
    pub fn validate(&self) -> Result<()> {
        validate_token("BACKTEXT_SYNC_TOKEN", &self.sync_token)?;
        validate_token("BACKTEXT_MCP_TOKEN", &self.mcp_token)?;
        if constant_time_eq(&self.sync_token, &self.mcp_token) {
            bail!(
                "BACKTEXT_SYNC_TOKEN und BACKTEXT_MCP_TOKEN müssen unterschiedlich sein (strikte Rollentrennung zwischen Push und MCP)."
            );
        }
        for host in &self.allowed_hosts {
            if normalize_host_without_port(host).is_none() {
                bail!("Ungültiger Eintrag in BACKTEXT_SYNC_ALLOWED_HOSTS: '{host}'");
            }
        }
        Ok(())
    }

    fn normalized_allowed_hosts(&self) -> Vec<String> {
        self.allowed_hosts
            .iter()
            .filter_map(|h| normalize_host_without_port(h))
            .collect()
    }
}

#[derive(Default)]
struct McpSessionStore {
    active: VecDeque<String>,
    terminated: VecDeque<String>,
}

impl McpSessionStore {
    fn insert_active(&mut self, sid: String) {
        if self.active.iter().any(|existing| existing == &sid) {
            return;
        }
        while self.active.len() >= MAX_MCP_SESSION_TRACKING {
            self.active.pop_front();
        }
        self.active.push_back(sid);
    }

    fn is_terminated(&self, sid: &str) -> bool {
        self.terminated.iter().any(|existing| existing == sid)
    }

    fn record_terminated(&mut self, sid: String) {
        if !self.terminated.iter().any(|existing| existing == &sid) {
            while self.terminated.len() >= MAX_MCP_SESSION_TRACKING {
                self.terminated.pop_front();
            }
            self.terminated.push_back(sid);
        }
    }

    fn terminate(&mut self, sid: &str) -> bool {
        let Some(pos) = self.active.iter().position(|existing| existing == sid) else {
            return false;
        };
        self.active.remove(pos);
        self.record_terminated(sid.to_string());
        true
    }

    /// Invalidates all currently active sessions (called on `DELETE /sync/data` kill-switch)
    /// so connected clients receive `404` and must re-initialize.
    fn clear(&mut self) {
        while let Some(sid) = self.active.pop_front() {
            self.record_terminated(sid);
        }
    }
}

#[derive(Clone)]
struct SyncServerState {
    storage: StorageEngine,
    mcp: McpServer,
    sync_token: Arc<str>,
    mcp_token: Arc<str>,
    mcp_sessions: Arc<Mutex<McpSessionStore>>,
    sync_write_lock: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone, Copy)]
enum AuthScope {
    Sync,
    Mcp,
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let max_len = a_bytes.len().max(b_bytes.len());
    let mut diff: u8 = if a_bytes.len() == b_bytes.len() { 0 } else { 1 };
    for i in 0..max_len {
        let ab = a_bytes.get(i).copied().unwrap_or(0);
        let bb = b_bytes.get(i).copied().unwrap_or(0);
        diff |= ab ^ bb;
    }
    diff == 0 && !a_bytes.is_empty()
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let auth = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let mut parts = auth.splitn(2, ' ');
    let scheme = parts.next()?.trim();
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("Bearer") && !token.is_empty() {
        Some(token)
    } else {
        None
    }
}

async fn require_allowed_host_middleware(
    State(allowed_hosts): State<Arc<Vec<String>>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if allowed_hosts.is_empty() {
        return next.run(req).await;
    }
    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(normalize_host_without_port)
        .map(|h| allowed_hosts.iter().any(|allowed| allowed == &h))
        .unwrap_or(false);
    if !host_ok {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "Forbidden Host header" })),
        )
            .into_response();
    }
    next.run(req).await
}

async fn require_scoped_bearer_auth(
    State((state, scope)): State<(SyncServerState, AuthScope)>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let expected = match scope {
        AuthScope::Sync => state.sync_token.as_ref(),
        AuthScope::Mcp => state.mcp_token.as_ref(),
    };
    if let Some(provided) = extract_bearer_token(req.headers()) {
        if constant_time_eq(provided, expected) {
            return next.run(req).await;
        }
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        Json(json!({ "ok": false, "error": "Unauthorized: missing or invalid Bearer token" })),
    )
        .into_response()
}

/// Builds the Stage-1 `backtext-sync-server` Axum router.
///
/// Security invariants:
/// - `GET /health` is unauthenticated and reveals no user data.
/// - `/sync/*` accepts exclusively `BACKTEXT_SYNC_TOKEN`.
/// - `/mcp` accepts exclusively `BACKTEXT_MCP_TOKEN`.
/// - Desktop RPC (`/api/invoke/:cmd`) and live SSE (`/api/events`) are intentionally NOT exposed.
pub fn build_sync_router(storage: StorageEngine, config: SyncServerConfig) -> Result<Router> {
    config.validate()?;
    let allowed_hosts = Arc::new(config.normalized_allowed_hosts());
    let mcp = McpServer::new(storage.clone(), EventBus::default());
    let state = SyncServerState {
        storage,
        mcp,
        sync_token: Arc::from(config.sync_token.into_boxed_str()),
        mcp_token: Arc::from(config.mcp_token.into_boxed_str()),
        mcp_sessions: Arc::new(Mutex::new(McpSessionStore::default())),
        sync_write_lock: Arc::new(tokio::sync::Mutex::new(())),
    };

    let mcp_session_header = HeaderName::from_static("mcp-session-id");
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::CONTENT_ENCODING,
            header::AUTHORIZATION,
            HeaderName::from_static("x-mcp-client-name"),
            HeaderName::from_static("x-backtext-force-import"),
            mcp_session_header.clone(),
        ])
        .expose_headers([mcp_session_header]);

    let sync_routes = Router::new()
        .route("/sync/status", get(sync_status_handler))
        .route(
            "/sync/push",
            post(sync_push_handler).layer(DefaultBodyLimit::max(MAX_SYNC_BODY_BYTES)),
        )
        .route("/sync/data", delete(sync_delete_handler))
        .route_layer(middleware::from_fn_with_state(
            (state.clone(), AuthScope::Sync),
            require_scoped_bearer_auth,
        ));

    let mcp_routes = Router::new()
        .route(
            "/mcp",
            post(mcp_http_handler)
                .get(mcp_info_handler)
                .delete(mcp_delete_session_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_MCP_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            (state.clone(), AuthScope::Mcp),
            require_scoped_bearer_auth,
        ));

    Ok(Router::new()
        .route("/health", get(health_handler))
        .merge(sync_routes)
        .merge(mcp_routes)
        .layer(middleware::from_fn_with_state(
            allowed_hosts,
            require_allowed_host_middleware,
        ))
        .layer(cors)
        .with_state(state))
}

async fn health_handler(State(state): State<SyncServerState>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "backtext-sync-server",
        "version": env!("CARGO_PKG_VERSION"),
        "format_version": CLOUD_SYNC_FORMAT_VERSION,
        "db_encrypted": state.storage.is_encrypted(),
    }))
}

async fn sync_status_handler(State(state): State<SyncServerState>) -> Response {
    let storage = state.storage.clone();
    match tokio::task::spawn_blocking(move || storage.get_cloud_sync_replica_meta()).await {
        Ok(Ok(replica)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "service": "backtext-sync-server",
                "version": env!("CARGO_PKG_VERSION"),
                "format_version": CLOUD_SYNC_FORMAT_VERSION,
                "has_replica": replica.is_some(),
                "replica": replica,
                "db_encrypted": state.storage.is_encrypted(),
            })),
        )
            .into_response(),
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Replica metadata read failed: {err}") })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Worker join error: {err}") })),
        )
            .into_response(),
    }
}

enum PushOutcome {
    Unchanged(Box<CloudSyncReplicaMeta>),
    Imported(Box<CloudSyncReplicaMeta>),
    PayloadTooLarge,
    UnsupportedEncoding(String),
    BadRequest(String),
    Internal(String),
}

fn decode_sync_body(
    encoding: Option<&str>,
    body: &[u8],
) -> std::result::Result<Vec<u8>, PushOutcome> {
    let enc = encoding.map(|s| s.trim().to_ascii_lowercase());
    match enc.as_deref() {
        None | Some("") | Some("identity") => Ok(body.to_vec()),
        Some("gzip") => {
            let mut decoder = GzDecoder::new(body).take((MAX_UNCOMPRESSED_SYNC_BYTES + 1) as u64);
            let mut out = Vec::new();
            decoder
                .read_to_end(&mut out)
                .map_err(|e| PushOutcome::BadRequest(format!("Invalid gzip payload: {e}")))?;
            if out.len() > MAX_UNCOMPRESSED_SYNC_BYTES {
                return Err(PushOutcome::PayloadTooLarge);
            }
            Ok(out)
        }
        Some(other) => Err(PushOutcome::UnsupportedEncoding(other.to_string())),
    }
}

async fn sync_push_handler(
    State(state): State<SyncServerState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let encoding = match headers.get(header::CONTENT_ENCODING) {
        Some(val) => match val.to_str() {
            Ok(s) => Some(s.to_string()),
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "Invalid Content-Encoding header" })),
                )
                    .into_response();
            }
        },
        None => None,
    };

    let force_import = headers
        .get("x-backtext-force-import")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim() == "1")
        .unwrap_or(false);

    // Serialize concurrent snapshot pushes so two uploads cannot interleave.
    let _write_guard = state.sync_write_lock.lock().await;
    let storage = state.storage.clone();

    let outcome = tokio::task::spawn_blocking(move || {
        let raw_bytes = match decode_sync_body(encoding.as_deref(), &body) {
            Ok(b) => b,
            Err(err) => return err,
        };
        let snapshot: CloudSyncSnapshot = match serde_json::from_slice(&raw_bytes) {
            Ok(s) => s,
            Err(err) => {
                return PushOutcome::BadRequest(format!("Invalid snapshot JSON: {err}"));
            }
        };
        if snapshot.format_version != CLOUD_SYNC_FORMAT_VERSION {
            return PushOutcome::BadRequest(format!(
                "Unsupported format_version {} (expected {})",
                snapshot.format_version, CLOUD_SYNC_FORMAT_VERSION
            ));
        }

        // Always verify the canonical SHA-256 content_hash before honoring unchanged short-circuits.
        let wire_hash = match compute_cloud_sync_hash(
            snapshot.format_version,
            &snapshot.policy,
            &snapshot.payload,
        ) {
            Ok(h) => h,
            Err(err) => return PushOutcome::Internal(format!("Hash computation failed: {err}")),
        };
        if !snapshot.content_hash.eq_ignore_ascii_case(&wire_hash) {
            return PushOutcome::BadRequest(format!(
                "Snapshot content_hash mismatch (expected {wire_hash})"
            ));
        }

        if !force_import {
            if let Ok(Some(mut existing)) = storage.get_cloud_sync_replica_meta() {
                if existing.content_hash.eq_ignore_ascii_case(&wire_hash) {
                    existing.last_checked_at = Utc::now();
                    if let Err(err) = storage.set_cloud_sync_replica_meta(&existing) {
                        return PushOutcome::Internal(format!(
                            "Failed to update replica check timestamp: {err}"
                        ));
                    }
                    return PushOutcome::Unchanged(Box::new(existing));
                }
            }
        }

        match storage.import_cloud_sync_snapshot(&snapshot) {
            Ok(meta) => PushOutcome::Imported(Box::new(meta)),
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("format_version") || msg.contains("content_hash") {
                    PushOutcome::BadRequest(msg)
                } else {
                    PushOutcome::Internal(format!("Snapshot import failed: {msg}"))
                }
            }
        }
    })
    .await;

    match outcome {
        Ok(PushOutcome::Unchanged(replica)) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "unchanged": true, "replica": replica })),
        )
            .into_response(),
        Ok(PushOutcome::Imported(replica)) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "unchanged": false, "replica": replica })),
        )
            .into_response(),
        Ok(PushOutcome::PayloadTooLarge) => (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({
                "ok": false,
                "error": format!("Decompressed payload exceeds {MAX_UNCOMPRESSED_SYNC_BYTES} bytes limit")
            })),
        )
            .into_response(),
        Ok(PushOutcome::UnsupportedEncoding(enc)) => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({ "ok": false, "error": format!("Unsupported Content-Encoding: {enc}") })),
        )
            .into_response(),
        Ok(PushOutcome::BadRequest(msg)) => {
            (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": msg }))).into_response()
        }
        Ok(PushOutcome::Internal(msg)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": msg })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Worker join error: {err}") })),
        )
            .into_response(),
    }
}

async fn sync_delete_handler(State(state): State<SyncServerState>) -> Response {
    let _write_guard = state.sync_write_lock.lock().await;
    let storage = state.storage.clone();
    match tokio::task::spawn_blocking(move || storage.clear_cloud_sync_replica()).await {
        Ok(Ok(())) => {
            state.mcp_sessions.lock().clear();
            (StatusCode::OK, Json(json!({ "ok": true, "cleared": true }))).into_response()
        }
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Replica wipe failed: {err}") })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Worker join error: {err}") })),
        )
            .into_response(),
    }
}

async fn mcp_info_handler(State(state): State<SyncServerState>, headers: HeaderMap) -> Response {
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if accept.contains("text/event-stream") && !accept.contains("application/json") {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "POST, DELETE")],
            Json(json!({
                "ok": false,
                "error": "SSE stream not offered on GET /mcp; use POST /mcp (Streamable HTTP JSON-RPC)."
            })),
        )
            .into_response();
    }

    let storage = state.storage.clone();
    let meta = tokio::task::spawn_blocking(move || storage.get_cloud_sync_replica_meta())
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten();
    (
        StatusCode::OK,
        Json(json!({
            "name": "backtext",
            "mode": "replica",
            "protocol": "Model Context Protocol (Streamable HTTP)",
            "version": env!("CARGO_PKG_VERSION"),
            "tools_count": McpServer::tool_definitions().len(),
            "last_synced_at": meta.as_ref().map(|m| m.last_synced_at),
            "device_name": meta.as_ref().map(|m| m.device_name.clone()),
        })),
    )
        .into_response()
}

async fn mcp_http_handler(
    State(state): State<SyncServerState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let client_name = headers
        .get("x-mcp-client-name")
        .or_else(|| headers.get(header::USER_AGENT))
        .and_then(|h| h.to_str().ok())
        .unwrap_or("mcp-http-agent")
        .to_string();

    let incoming_sid = headers
        .get("mcp-session-id")
        .and_then(|h| h.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let is_initialize = payload.get("method").and_then(|m| m.as_str()) == Some("initialize");

    if !is_initialize {
        if let Some(ref sid) = incoming_sid {
            if state.mcp_sessions.lock().is_terminated(sid) {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": payload.get("id").cloned().unwrap_or(Value::Null),
                        "error": { "code": -32001, "message": "MCP session terminated" }
                    })),
                )
                    .into_response();
            }
        }
    }

    let resp_sid = if is_initialize {
        let sid = format!("bt_mcp_{}", uuid::Uuid::new_v4().simple());
        state.mcp_sessions.lock().insert_active(sid.clone());
        Some(sid)
    } else {
        incoming_sid
    };

    let mcp = state.mcp.clone();
    let rpc_res = tokio::task::spawn_blocking(move || {
        mcp.handle_jsonrpc(&payload, &client_name, "remote-streamable-http")
    })
    .await;

    let mut response = match rpc_res {
        Ok(Some(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("MCP worker error: {err}") })),
        )
            .into_response(),
    };

    if let Some(sid) = resp_sid {
        if let Ok(hdr_val) = HeaderValue::from_str(&sid) {
            response
                .headers_mut()
                .insert(HeaderName::from_static("mcp-session-id"), hdr_val);
        }
    }
    response
}

async fn mcp_delete_session_handler(
    State(state): State<SyncServerState>,
    headers: HeaderMap,
) -> Response {
    let Some(sid) = headers
        .get("mcp-session-id")
        .and_then(|h| h.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Missing MCP-Session-Id header" })),
        )
            .into_response();
    };

    if state.mcp_sessions.lock().terminate(sid) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "Unknown or already closed MCP session" })),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backtext_core::*;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;
    use tokio::net::TcpListener;

    const SYNC_TOK: &str = "sync_token_0123456789abcdef0123456789";
    const MCP_TOK: &str = "mcp_token_fedcba9876543210fedcba9876";

    async fn spawn_test_server(allowed_hosts: Vec<String>) -> (String, StorageEngine) {
        let replica = StorageEngine::open_in_memory_replica().unwrap();
        let cfg = SyncServerConfig {
            sync_token: SYNC_TOK.to_string(),
            mcp_token: MCP_TOK.to_string(),
            allowed_hosts,
        };
        let app = build_sync_router(replica.clone(), cfg).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), replica)
    }

    fn build_sample_snapshot(include_context: bool) -> CloudSyncSnapshot {
        let master = StorageEngine::open_in_memory().unwrap();
        let now = Utc::now();
        let meeting = Meeting {
            id: "mtg_remote_1".to_string(),
            title: "Apollo Architecture Sync".to_string(),
            calendar_event_id: None,
            detected_app: "Zoom".to_string(),
            project_tag: Some("apollo".to_string()),
            started_at: now - chrono::Duration::hours(2),
            ended_at: Some(now - chrono::Duration::hours(1)),
            status: MeetingStatus::Completed,
            template_id: "general".to_string(),
            prep_brief: None,
            calendar_description: None,
            raw_user_notes: "Decided on Helios routing".to_string(),
            executive_summary: "Helios routing approved for Q1".to_string(),
            enhanced_markdown: "# Apollo\nHelios routing approved.".to_string(),
            action_items: vec![],
            participants: vec![],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: Some(3_600_000),
        };
        master.save_meeting(&meeting).unwrap();
        let settings = CloudSyncSettings {
            enabled: true,
            include_meetings: true,
            include_context_snapshots: include_context,
            include_tasks: true,
            include_profile: true,
            ..Default::default()
        };
        master
            .export_cloud_sync_snapshot(&settings, "1.9.10", "Lukas MacBook")
            .unwrap()
    }

    fn gzip_bytes(input: &[u8]) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(input).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn config_validation_enforces_length_and_distinct_tokens() {
        let short = SyncServerConfig {
            sync_token: "too-short".into(),
            mcp_token: MCP_TOK.into(),
            allowed_hosts: vec![],
        };
        assert!(short.validate().is_err());

        let same = SyncServerConfig {
            sync_token: SYNC_TOK.into(),
            mcp_token: SYNC_TOK.into(),
            allowed_hosts: vec![],
        };
        assert!(same.validate().is_err());

        let space = SyncServerConfig {
            sync_token: format!("{SYNC_TOK} bad"),
            mcp_token: MCP_TOK.into(),
            allowed_hosts: vec![],
        };
        assert!(space.validate().is_err());

        let ok = SyncServerConfig {
            sync_token: SYNC_TOK.into(),
            mcp_token: MCP_TOK.into(),
            allowed_hosts: vec!["sync.example.com:443".into(), "[::1]:8787".into()],
        };
        assert!(ok.validate().is_ok());
        assert_eq!(
            ok.normalized_allowed_hosts(),
            vec!["sync.example.com".to_string(), "[::1]".to_string()]
        );
    }

    #[tokio::test]
    async fn sync_server_end_to_end_isolation_gzip_mcp_and_purge() {
        let (base, replica) = spawn_test_server(vec![]).await;
        let client = reqwest::Client::new();

        // 1. /health is unauthenticated; desktop RPC is absent (404).
        let health = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health.status(), 200);
        let h_json: Value = health.json().await.unwrap();
        assert_eq!(h_json["service"], "backtext-sync-server");

        let rpc_404 = client
            .post(format!("{base}/api/invoke/bootstrap"))
            .bearer_auth(SYNC_TOK)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(rpc_404.status(), 404);

        // 2. Strict token isolation between /sync/* and /mcp.
        assert_eq!(
            client
                .get(format!("{base}/sync/status"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            client
                .get(format!("{base}/sync/status"))
                .bearer_auth(MCP_TOK)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            client
                .get(format!("{base}/mcp"))
                .bearer_auth(SYNC_TOK)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );

        // 3. Plain JSON push + unchanged hash no-op + gzip push.
        let snap_no_ctx = build_sample_snapshot(false);
        let push1 = client
            .post(format!("{base}/sync/push"))
            .bearer_auth(SYNC_TOK)
            .json(&snap_no_ctx)
            .send()
            .await
            .unwrap();
        assert_eq!(push1.status(), 200);
        let p1_json: Value = push1.json().await.unwrap();
        assert_eq!(p1_json["unchanged"], false);

        // Tampered payload keeping the same content_hash must be rejected (cannot spoof unchanged).
        let mut spoofed = snap_no_ctx.clone();
        spoofed.payload.meetings[0].meeting.title = "Injected".to_string();
        assert_eq!(
            client
                .post(format!("{base}/sync/push"))
                .bearer_auth(SYNC_TOK)
                .json(&spoofed)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );

        // Identical snapshot returns unchanged: true.
        let push2 = client
            .post(format!("{base}/sync/push"))
            .bearer_auth(SYNC_TOK)
            .json(&snap_no_ctx)
            .send()
            .await
            .unwrap();
        assert_eq!(push2.status(), 200);
        assert_eq!(push2.json::<Value>().await.unwrap()["unchanged"], true);

        // Gzip push with include_context = true updates replica.
        let snap_ctx = build_sample_snapshot(true);
        let raw_ctx = serde_json::to_vec(&snap_ctx).unwrap();
        let gz_ctx = gzip_bytes(&raw_ctx);
        let push3 = client
            .post(format!("{base}/sync/push"))
            .bearer_auth(SYNC_TOK)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_ENCODING, "gzip")
            .body(gz_ctx)
            .send()
            .await
            .unwrap();
        assert_eq!(push3.status(), 200);
        assert_eq!(push3.json::<Value>().await.unwrap()["unchanged"], false);

        // Gzip bomb (> 64 MiB uncompressed zeros, tiny compressed) -> 413.
        let mut bomb_enc = GzEncoder::new(Vec::new(), Compression::best());
        let zeros = vec![b'0'; 1024 * 1024];
        for _ in 0..65 {
            bomb_enc.write_all(&zeros).unwrap();
        }
        let bomb_gz = bomb_enc.finish().unwrap();
        assert!(bomb_gz.len() < MAX_SYNC_BODY_BYTES);
        let bomb_resp = client
            .post(format!("{base}/sync/push"))
            .bearer_auth(SYNC_TOK)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_ENCODING, "gzip")
            .body(bomb_gz)
            .send()
            .await
            .unwrap();
        assert_eq!(bomb_resp.status(), 413);

        // 4. GET /mcp Streamable HTTP Accept negotiation (405 for SSE, 200 for */*).
        let sse_probe = client
            .get(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header(header::ACCEPT, "text/event-stream")
            .send()
            .await
            .unwrap();
        assert_eq!(sse_probe.status(), 405);
        assert_eq!(
            sse_probe.headers().get(header::ALLOW).unwrap(),
            "POST, DELETE"
        );

        let info_resp = client
            .get(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header(header::ACCEPT, "*/*")
            .send()
            .await
            .unwrap();
        assert_eq!(info_resp.status(), 200);
        let info_json: Value = info_resp.json().await.unwrap();
        assert_eq!(info_json["mode"], "replica");
        assert_eq!(info_json["device_name"], "Lukas MacBook");

        // 5. POST /mcp initialize, tools/list, list_meetings, search_memory, get_live_context, remember_agent_insight.
        let init = client
            .post(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header("x-mcp-client-name", "hermes-agent")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-06-18" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(init.status(), 200);
        let sid = init
            .headers()
            .get("mcp-session-id")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(sid.starts_with("bt_mcp_"));

        let tools: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header("mcp-session-id", &sid)
            .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 14);

        let meetings: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header("mcp-session-id", &sid)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "list_meetings", "arguments": {} }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(meetings["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Apollo Architecture Sync"));

        let search: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header("mcp-session-id", &sid)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "search_memory", "arguments": { "query": "Helios" } }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(search["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Helios"));

        let live: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header("mcp-session-id", &sid)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "get_live_context", "arguments": {} }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let live_txt = live["result"]["content"][0]["text"].as_str().unwrap();
        assert!(live_txt.contains("Remote-Replica-Hinweis"));
        assert!(live_txt.contains("Lukas MacBook"));

        let writeback: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .header("mcp-session-id", &sid)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "remember_agent_insight",
                    "arguments": { "title": "Note", "content": "Should be blocked" }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(writeback["result"]["isError"], true);

        // 6. DELETE /mcp terminates session -> 404 on subsequent call.
        assert_eq!(
            client
                .delete(format!("{base}/mcp"))
                .bearer_auth(MCP_TOK)
                .header("mcp-session-id", &sid)
                .send()
                .await
                .unwrap()
                .status(),
            204
        );
        assert_eq!(
            client
                .post(format!("{base}/mcp"))
                .bearer_auth(MCP_TOK)
                .header("mcp-session-id", &sid)
                .json(&json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" }))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );

        // Open a second session before kill-switch and ensure DELETE /sync/data invalidates it.
        let init2 = client
            .post(format!("{base}/mcp"))
            .bearer_auth(MCP_TOK)
            .json(&json!({ "jsonrpc": "2.0", "id": 8, "method": "initialize", "params": {} }))
            .send()
            .await
            .unwrap();
        let sid2 = init2
            .headers()
            .get("mcp-session-id")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        // 7. DELETE /sync/data wipes replica data, audit logs, and active sessions.
        let del = client
            .delete(format!("{base}/sync/data"))
            .bearer_auth(SYNC_TOK)
            .send()
            .await
            .unwrap();
        assert_eq!(del.status(), 200);
        assert!(replica.list_meetings().unwrap().is_empty());
        assert!(replica.list_mcp_audit_logs(10).unwrap().is_empty());
        assert!(replica.get_cloud_sync_replica_meta().unwrap().is_none());
        assert_eq!(
            client
                .post(format!("{base}/mcp"))
                .bearer_auth(MCP_TOK)
                .header("mcp-session-id", &sid2)
                .json(&json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list" }))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }

    #[tokio::test]
    async fn allowed_hosts_middleware_blocks_unlisted_host() {
        let (base, _) = spawn_test_server(vec!["sync.example.com".into()]).await;
        let client = reqwest::Client::new();
        let forbidden = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(forbidden.status(), 403);

        let allowed = client
            .get(format!("{base}/health"))
            .header(header::HOST, "sync.example.com:443")
            .send()
            .await
            .unwrap();
        assert_eq!(allowed.status(), 200);
    }
}
