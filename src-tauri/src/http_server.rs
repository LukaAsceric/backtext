use crate::controller::AppController;
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, FromRef, Path, Query, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use futures_util::stream::Stream;
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tower_http::cors::{AllowOrigin, CorsLayer};

const MAX_RPC_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_MCP_BODY_BYTES: usize = 1024 * 1024;
const MAX_MCP_SESSION_TRACKING: usize = 256;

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

    fn terminate(&mut self, sid: &str) -> bool {
        let Some(pos) = self.active.iter().position(|existing| existing == sid) else {
            return false;
        };
        self.active.remove(pos);
        if !self.terminated.iter().any(|existing| existing == sid) {
            while self.terminated.len() >= MAX_MCP_SESSION_TRACKING {
                self.terminated.pop_front();
            }
            self.terminated.push_back(sid.to_string());
        }
        true
    }
}

#[derive(Clone)]
struct HttpServerState {
    controller: AppController,
    mcp_sessions: Arc<Mutex<McpSessionStore>>,
}

impl FromRef<HttpServerState> for AppController {
    fn from_ref(state: &HttpServerState) -> Self {
        state.controller.clone()
    }
}

#[derive(Deserialize, Default)]
struct EventsQuery {
    token: Option<String>,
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

fn is_allowed_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return false;
    }
    // IPv6 bracket form `[::1]` or `[::1]:port`
    if let Some(after_bracket) = trimmed.strip_prefix('[') {
        if let Some((ip_part, rest)) = after_bracket.split_once(']') {
            return ip_part == "::1" && (rest.is_empty() || rest.starts_with(':'));
        }
        return false;
    }
    let bare = trimmed.split_once(':').map(|(h, _)| h).unwrap_or(&trimmed);
    matches!(bare, "127.0.0.1" | "localhost")
}

async fn require_loopback_host_middleware(req: Request<Body>, next: Next) -> Response {
    if let Some(host_val) = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
    {
        if !is_allowed_loopback_host(host_val) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": "Forbidden Host header" })),
            )
                .into_response();
        }
    }
    next.run(req).await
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

async fn require_bearer_auth_middleware(
    State(controller): State<AppController>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let expected = controller.http_auth_token();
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

pub fn build_http_router(controller: AppController) -> Router {
    let allowed_origins = [
        HeaderValue::from_static("http://localhost:5173"),
        HeaderValue::from_static("http://127.0.0.1:5173"),
        HeaderValue::from_static("tauri://localhost"),
        HeaderValue::from_static("http://tauri.localhost"),
        HeaderValue::from_static("https://tauri.localhost"),
    ];
    let mcp_session_header = HeaderName::from_static("mcp-session-id");
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(allowed_origins))
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-mcp-client-name"),
            mcp_session_header.clone(),
        ])
        .expose_headers([mcp_session_header]);

    let state = HttpServerState {
        controller: controller.clone(),
        mcp_sessions: Arc::new(Mutex::new(McpSessionStore::default())),
    };

    let mcp_routes = Router::new()
        .route(
            "/mcp",
            post(mcp_http_handler)
                .get(mcp_info_handler)
                .delete(mcp_delete_session_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_MCP_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            controller.clone(),
            require_bearer_auth_middleware,
        ));

    let rpc_routes = Router::new()
        .route("/api/invoke/:cmd", post(rpc_invoke_handler))
        .layer(DefaultBodyLimit::max(MAX_RPC_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            controller,
            require_bearer_auth_middleware,
        ));

    Router::new()
        .route("/health", get(health_handler))
        .route("/api/events", get(sse_events_handler))
        .merge(mcp_routes)
        .merge(rpc_routes)
        .layer(middleware::from_fn(require_loopback_host_middleware))
        .layer(cors)
        .with_state(state)
}

pub async fn spawn_local_http_and_mcp_server(
    controller: AppController,
    port: u16,
) -> anyhow::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let app = build_http_router(controller);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("backtext local MCP, SSE & API bridge listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health_handler(State(controller): State<AppController>) -> Json<Value> {
    let tel = controller.get_telemetry();
    Json(json!({
        "status": "ok",
        "service": "backtext-daemon",
        "version": env!("CARGO_PKG_VERSION"),
        "db_encrypted": tel.db_encrypted,
        "loop_running": tel.loop_running
    }))
}

async fn mcp_info_handler() -> Json<Value> {
    Json(json!({
        "name": "backtext",
        "protocol": "Model Context Protocol (Streamable HTTP)",
        "version": env!("CARGO_PKG_VERSION"),
        "tools_count": backtext_mcp::McpServer::tool_definitions().len()
    }))
}

async fn sse_events_handler(
    State(controller): State<AppController>,
    headers: HeaderMap,
    Query(query): Query<EventsQuery>,
) -> Response {
    let expected = controller.http_auth_token();
    let provided = extract_bearer_token(&headers)
        .map(str::to_string)
        .or(query.token);
    if !provided
        .as_deref()
        .map(|t| constant_time_eq(t, expected))
        .unwrap_or(false)
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "Unauthorized SSE connection" })),
        )
            .into_response();
    }

    let rx = controller.events.subscribe();
    let stream = async_stream_from_broadcast(rx);
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

fn async_stream_from_broadcast(
    rx: tokio::sync::broadcast::Receiver<backtext_core::BacktextEvent>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Ok(json_str) = serde_json::to_string(&ev) {
                        return Some((Ok(Event::default().data(json_str)), rx));
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
}

async fn mcp_http_handler(
    State(state): State<HttpServerState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let client_name = headers
        .get("x-mcp-client-name")
        .or_else(|| headers.get("user-agent"))
        .and_then(|h| h.to_str().ok())
        .unwrap_or("mcp-http-agent");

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

    let mut response =
        match state
            .controller
            .mcp
            .handle_jsonrpc(&payload, client_name, "streamable-http")
        {
            Some(resp) => (StatusCode::OK, Json(resp)).into_response(),
            None => StatusCode::ACCEPTED.into_response(),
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
    State(state): State<HttpServerState>,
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

async fn rpc_invoke_handler(
    State(controller): State<AppController>,
    Path(cmd): Path<String>,
    Json(args): Json<Value>,
) -> impl IntoResponse {
    match controller.dispatch_rpc(&cmd, args).await {
        Ok(data) => (StatusCode::OK, Json(json!({ "ok": true, "data": data }))),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn http_server_requires_bearer_token_and_loopback_host() {
        let dir = std::env::temp_dir().join(format!(
            "backtext_http_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ctrl = AppController::open_at(dir.join("backtext.db")).unwrap();
        let token = ctrl.http_auth_token().to_string();
        assert_eq!(token.len(), 64);

        let app = build_http_router(ctrl);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        let health = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health.status(), reqwest::StatusCode::OK);

        let unauth_rpc = client
            .post(format!("{base}/api/invoke/get_daemon_telemetry"))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_rpc.status(), reqwest::StatusCode::UNAUTHORIZED);

        let unauth_mcp = client
            .post(format!("{base}/mcp"))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_mcp.status(), reqwest::StatusCode::UNAUTHORIZED);

        let bad_host = client
            .post(format!("{base}/api/invoke/get_daemon_telemetry"))
            .header("Host", "evil.example.com")
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_host.status(), reqwest::StatusCode::FORBIDDEN);

        let ok_rpc = client
            .post(format!("{base}/api/invoke/get_daemon_telemetry"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_rpc.status(), reqwest::StatusCode::OK);

        // Stateless POST /mcp without MCP-Session-Id still succeeds
        let ok_mcp = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_mcp.status(), reqwest::StatusCode::OK);

        // Stateful initialize -> session reuse -> DELETE teardown -> 404 on terminated session
        let init_mcp = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "initialize",
                "params": { "protocolVersion": "2025-06-18" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(init_mcp.status(), reqwest::StatusCode::OK);
        let sid = init_mcp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .unwrap()
            .to_string();
        assert!(sid.starts_with("bt_mcp_"));

        let session_ping = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {token}"))
            .header("MCP-Session-Id", &sid)
            .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }))
            .send()
            .await
            .unwrap();
        assert_eq!(session_ping.status(), reqwest::StatusCode::OK);

        let del_resp = client
            .delete(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {token}"))
            .header("MCP-Session-Id", &sid)
            .send()
            .await
            .unwrap();
        assert_eq!(del_resp.status(), reqwest::StatusCode::NO_CONTENT);

        let reused_after_del = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {token}"))
            .header("MCP-Session-Id", &sid)
            .json(&json!({ "jsonrpc": "2.0", "id": 4, "method": "ping" }))
            .send()
            .await
            .unwrap();
        assert_eq!(reused_after_del.status(), reqwest::StatusCode::NOT_FOUND);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
