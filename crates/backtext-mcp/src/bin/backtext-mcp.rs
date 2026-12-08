use anyhow::Result;
use backtext_core::EventBus;
use backtext_mcp::McpServer;
use backtext_storage::StorageEngine;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;

const MAX_MCP_LINE_BYTES: usize = 4 * 1024 * 1024; // 4 MiB

fn parse_db_arg() -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    for window in args.windows(2) {
        if window[0] == "--db" {
            return PathBuf::from(&window[1]);
        }
    }
    if let Ok(env_db) = std::env::var("BACKTEXT_DB_PATH") {
        return PathBuf::from(env_db);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home)
        .join(".backtext-data")
        .join("backtext.db")
}

fn read_bounded_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> io::Result<Option<Result<String, ()>>> {
    let mut buf = Vec::new();
    let mut limited = reader.take((max_bytes + 1) as u64);
    let n = limited.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        // Drain remainder of oversized line up to '\n' or EOF
        if !buf.ends_with(b"\n") {
            let mut discard = Vec::new();
            let _ = reader.read_until(b'\n', &mut discard);
        }
        return Ok(Some(Err(())));
    }
    Ok(Some(Ok(String::from_utf8_lossy(&buf).into_owned())))
}

fn main() -> Result<()> {
    let db_path = parse_db_arg();
    let storage = StorageEngine::open(db_path)?;
    let mcp = McpServer::new(storage, EventBus::default());

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();

    while let Some(line_res) = read_bounded_line(&mut reader, MAX_MCP_LINE_BYTES)? {
        let Ok(line) = line_res else {
            let err_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": serde_json::Value::Null,
                "error": { "code": -32600, "message": "Request line exceeds 4 MiB limit" }
            });
            writeln!(stdout, "{}", serde_json::to_string(&err_resp)?)?;
            stdout.flush()?;
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req = match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let err_resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {err}") }
                });
                writeln!(stdout, "{}", serde_json::to_string(&err_resp)?)?;
                stdout.flush()?;
                continue;
            }
        };
        if let Some(resp) = mcp.handle_jsonrpc(&req, "mcp-stdio-client", "stdio") {
            let encoded = serde_json::to_string(&resp)?;
            writeln!(stdout, "{encoded}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
