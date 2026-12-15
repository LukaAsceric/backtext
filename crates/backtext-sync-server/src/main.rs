use anyhow::{anyhow, Context, Result};
use backtext_storage::StorageEngine;
use backtext_sync_server::{build_sync_router, SyncServerConfig};
use std::net::SocketAddr;
use std::path::PathBuf;

fn read_secret_env(var: &str, file_var: &str) -> Result<String> {
    if let Ok(path) = std::env::var(file_var) {
        let trimmed_path = path.trim();
        if !trimmed_path.is_empty() {
            let content = std::fs::read_to_string(trimmed_path)
                .with_context(|| format!("Konnte {file_var} ('{trimmed_path}') nicht lesen"))?;
            return Ok(content.trim().to_string());
        }
    }
    std::env::var(var)
        .map(|v| v.trim().to_string())
        .map_err(|_| anyhow!("Umgebungsvariable {var} (oder {file_var}) fehlt."))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "backtext_sync_server=info,backtext_mcp=info".into()),
        )
        .init();

    let bind_raw = std::env::var("BACKTEXT_SYNC_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let bind_addr: SocketAddr = bind_raw
        .trim()
        .parse()
        .with_context(|| format!("Ungültige BACKTEXT_SYNC_BIND-Adresse: '{bind_raw}'"))?;

    let data_dir =
        PathBuf::from(std::env::var("BACKTEXT_SYNC_DATA_DIR").unwrap_or_else(|_| "./data".into()));
    let sync_token = read_secret_env("BACKTEXT_SYNC_TOKEN", "BACKTEXT_SYNC_TOKEN_FILE")?;
    let mcp_token = read_secret_env("BACKTEXT_MCP_TOKEN", "BACKTEXT_MCP_TOKEN_FILE")?;
    let allowed_hosts: Vec<String> = std::env::var("BACKTEXT_SYNC_ALLOWED_HOSTS")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let config = SyncServerConfig {
        sync_token,
        mcp_token,
        allowed_hosts,
    };
    config.validate()?;

    std::fs::create_dir_all(&data_dir).with_context(|| {
        format!(
            "Datenverzeichnis '{}' konnte nicht erstellt werden",
            data_dir.display()
        )
    })?;
    let db_path = data_dir.join("replica.db");
    let storage = StorageEngine::open_replica(&db_path)?;
    let encrypted = storage.is_encrypted();

    let app = build_sync_router(storage, config)?;
    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    tracing::info!(
        "backtext-sync-server v{} listening on http://{} (replica: {}, sqlcipher: {})",
        env!("CARGO_PKG_VERSION"),
        bind_addr,
        db_path.display(),
        encrypted
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    tracing::info!("backtext-sync-server stopped cleanly");
    Ok(())
}
