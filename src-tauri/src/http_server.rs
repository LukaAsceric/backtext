use crate::controller::AppController;
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{
        header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
    },
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;
use tower_http::cors::{AllowOrigin, CorsLayer};

const MAX_RPC_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_MCP_BODY_BYTES: usize = 1024 * 1024;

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
    let bare = trimmed
        .split_once(':')
        .map(|(h, _)| h)
        .unwrap_or(&trimmed);
    matches!(bare, "127.0.0.1" | "localhost")
}

async fn require_loopback_host_middleware(
    req: Request<Body>,
    next: Next,
) -> Response {
    if let Some(host_val) = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()) {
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
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(allowed_origins))
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-mcp-client-name"),
        ]);

    let mcp_routes = Router::new()
        .route("/mcp", post(mcp_http_handler).get(mcp_info_handler))
        .layer(DefaultBodyLimit::max(MAX_MCP_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            controller.clone(),
            require_bearer_auth_middleware,
        ));

    let rpc_routes = Router::new()
        .route("/api/invoke/:cmd", post(rpc_invoke_handler))
        .layer(DefaultBodyLimit::max(MAX_RPC_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            controller.clone(),
            require_bearer_auth_middleware,
        ));

    Router::new()
        .route("/health", get(health_handler))
        .route("/api/events", get(sse_events_handler))
        .merge(mcp_routes)
        .merge(rpc_routes)
        .layer(middleware::from_fn(require_loopback_host_middleware))
        .layer(cors)
        .with_state(controller)
}

pub async fn spawn_local_http_and_mcp_server(controller: AppController, port: u16) -> anyhow::Result<()> {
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
        "tools_count": 10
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
    State(controller): State<AppController>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    let client_name = headers
        .get("x-mcp-client-name")
        .or_else(|| headers.get("user-agent"))
        .and_then(|h| h.to_str().ok())
        .unwrap_or("mcp-http-agent");

    match controller
        .mcp
        .handle_jsonrpc(&payload, client_name, "streamable-http")
    {
        Some(resp) => (StatusCode::OK, Json(resp)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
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

        let ok_mcp = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_mcp.status(), reqwest::StatusCode::OK);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
