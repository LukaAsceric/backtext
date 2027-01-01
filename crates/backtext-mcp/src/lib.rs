use anyhow::Result;
use backtext_core::*;
use backtext_storage::StorageEngine;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpClientConfigSnippets {
    pub stdio_binary_path: String,
    pub streamable_http_url: String,
    pub claude_desktop_json: String,
    pub cursor_mcp_json: String,
    pub claude_code_cli: String,
    #[serde(default)]
    pub codex_cli_toml: String,
    #[serde(default)]
    pub antigravity_cli_json: String,
}

#[derive(Clone)]
pub struct McpServer {
    storage: StorageEngine,
    events: EventBus,
}

impl McpServer {
    pub fn new(storage: StorageEngine, events: EventBus) -> Self {
        Self { storage, events }
    }

    pub fn client_config_snippets(
        &self,
        binary_hint: Option<&str>,
    ) -> Result<McpClientConfigSnippets> {
        let policy = self.storage.get_mcp_policy()?;
        let token = self.storage.get_or_create_http_token().unwrap_or_default();
        let db_path = self.storage.db_path().display().to_string();
        let bin_path = binary_hint.map(|s| s.to_string()).unwrap_or_else(|| {
            "/Applications/backtext.app/Contents/MacOS/backtext-mcp".to_string()
        });
        let http_url = format!("http://127.0.0.1:{}/mcp", policy.http_port);

        let claude_desktop = json!({
            "mcpServers": {
                "backtext": {
                    "command": bin_path,
                    "args": ["--db", db_path]
                }
            }
        });
        let cursor = json!({
            "mcpServers": {
                "backtext": {
                    "url": http_url,
                    "headers": {
                        "Authorization": format!("Bearer {token}")
                    }
                }
            }
        });
        let antigravity = json!({
            "mcpServers": {
                "backtext": {
                    "serverUrl": http_url,
                    "headers": {
                        "Authorization": format!("Bearer {token}")
                    }
                }
            }
        });
        let codex_cli_toml = format!(
            "[mcp_servers.backtext]\nurl = \"{http_url}\"\nhttp_headers = {{ Authorization = \"Bearer {token}\" }}"
        );

        Ok(McpClientConfigSnippets {
            stdio_binary_path: bin_path.clone(),
            streamable_http_url: http_url.clone(),
            claude_desktop_json: serde_json::to_string_pretty(&claude_desktop)?,
            cursor_mcp_json: serde_json::to_string_pretty(&cursor)?,
            claude_code_cli: format!(
                "claude mcp add --transport http --header \"Authorization: Bearer {token}\" backtext {http_url}"
            ),
            codex_cli_toml,
            antigravity_cli_json: serde_json::to_string_pretty(&antigravity)?,
        })
    }

    /// Processes a single JSON-RPC 2.0 MCP message. Returns `None` for notifications.
    pub fn handle_jsonrpc(&self, req: &Value, client_name: &str, transport: &str) -> Option<Value> {
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = req.get("id").cloned();

        // JSON-RPC notifications have no `id`
        if id.is_none() || method.starts_with("notifications/") {
            return None;
        }
        let rpc_id = id.unwrap_or(Value::Null);

        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
        match self.dispatch_method(method, &params, client_name, transport) {
            Ok(result) => Some(json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": result
            })),
            Err((code, message)) => Some(json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "error": {
                    "code": code,
                    "message": message
                }
            })),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn audit_event(
        &self,
        client_name: &str,
        transport: &str,
        tool_name: &str,
        allowed: bool,
        items: usize,
        summary: String,
        elapsed: std::time::Duration,
    ) {
        let entry = McpAuditEntry {
            id: format!("aud_{}", uuid::Uuid::new_v4().simple()),
            client_name: client_name.to_string(),
            transport: transport.to_string(),
            tool_name: tool_name.to_string(),
            query_summary: summary,
            items_returned: items,
            duration_ms: elapsed.as_millis().max(1) as u64,
            allowed,
            created_at: Utc::now(),
        };
        let _ = self.storage.record_mcp_audit(&entry);
        self.events.publish(BacktextEvent::McpToolInvoked(entry));
    }

    fn dispatch_method(
        &self,
        method: &str,
        params: &Value,
        client_name: &str,
        transport: &str,
    ) -> std::result::Result<Value, (i32, String)> {
        let internal = |err: anyhow::Error| (-32603, err.to_string());
        match method {
            "initialize" => {
                let requested_version = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2025-06-18");
                Ok(json!({
                    "protocolVersion": requested_version,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false },
                        "prompts": { "listChanged": true }
                    },
                    "serverInfo": {
                        "name": "backtext",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "backtext provides ambient desktop work context, speaker-attributed meeting notes, deduplicated screen-sharing OCR, person/project dossiers, and user personalization."
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": Self::tool_definitions() })),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| (-32602, "Missing tool name".to_string()))?;
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                self.execute_tool(name, &args, client_name, transport)
                    .map_err(internal)
            }
            "resources/list" => Ok(json!({
                "resources": [
                    {
                        "uri": "backtext://context/now",
                        "name": "Live Ambient Workspace Context",
                        "description": "Active focus, recent work episodes, latest meeting, and clipboard snippets.",
                        "mimeType": "text/markdown"
                    },
                    {
                        "uri": "backtext://user/profile",
                        "name": "User Personalization & Glossary Dossier",
                        "description": "User role, style guidelines, active projects, custom vocabulary, and learned preferences.",
                        "mimeType": "text/markdown"
                    },
                    {
                        "uri": "backtext://meetings/recent",
                        "name": "Recent Meeting Summaries & Action Items",
                        "description": "Structured summaries and open commitments from recent calls.",
                        "mimeType": "text/markdown"
                    }
                ]
            })),
            "resources/read" => {
                let start = Instant::now();
                let policy = self.storage.get_mcp_policy().map_err(internal)?;
                let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                if !policy.enabled {
                    self.audit_event(
                        client_name,
                        transport,
                        "resources/read",
                        false,
                        0,
                        format!("Blocked resource '{uri}' (MCP disabled)"),
                        start.elapsed(),
                    );
                    return Err((
                        -32603,
                        "backtext MCP server is currently paused by user policy.".into(),
                    ));
                }
                let history_cutoff = if policy.max_history_days > 0 {
                    Some(Utc::now() - chrono::Duration::days(policy.max_history_days as i64))
                } else {
                    None
                };
                let text = match uri {
                    "backtext://context/now" => {
                        if !policy.allow_live_context {
                            self.audit_event(
                                client_name,
                                transport,
                                "resources/read",
                                false,
                                0,
                                "Blocked resource 'backtext://context/now' (allow_live_context=false)".into(),
                                start.elapsed(),
                            );
                            return Err((
                                -32603,
                                "Live screen context access is disabled in backtext MCP Governance.".into(),
                            ));
                        }
                        self.build_live_context_markdown(90).map_err(internal)?
                    }
                    "backtext://user/profile" => {
                        let profile = self.storage.get_user_profile().map_err(internal)?;
                        let vocab = self.storage.list_vocabulary().map_err(internal)?;
                        let learned = self.storage.list_learned_preferences().map_err(internal)?;
                        render_personalization_dossier(&profile, &vocab, &learned)
                    }
                    "backtext://meetings/recent" => {
                        let mtgs = self.storage.list_meetings().map_err(internal)?;
                        mtgs.iter()
                            .filter(|m| history_cutoff.map(|c| m.started_at >= c).unwrap_or(true))
                            .take(5)
                            .map(|m| {
                                format!(
                                    "## {} ({})\n{}\n",
                                    m.title,
                                    m.started_at.to_rfc3339(),
                                    m.executive_summary
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                    _ => {
                        return Err((-32602, format!("Unknown resource URI: {uri}")));
                    }
                };
                self.audit_event(
                    client_name,
                    transport,
                    "resources/read",
                    true,
                    1,
                    format!("uri='{uri}'"),
                    start.elapsed(),
                );
                Ok(json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "text/markdown",
                        "text": text
                    }]
                }))
            }
            "prompts/list" => {
                let recipes = self.storage.list_recipes().map_err(internal)?;
                let prompts: Vec<Value> = recipes
                    .into_iter()
                    .map(|r| {
                        let prompt_name = r.slug.trim_start_matches('/').to_string();
                        json!({
                            "name": prompt_name,
                            "description": format!("{} ({})", r.description_de, r.scope.as_str()),
                            "arguments": [
                                {
                                    "name": "meeting_id",
                                    "description": "Optional meeting ID when running a single-meeting recipe",
                                    "required": false
                                }
                            ]
                        })
                    })
                    .collect();
                Ok(json!({ "prompts": prompts }))
            }
            "prompts/get" => {
                let start = Instant::now();
                let policy = self.storage.get_mcp_policy().map_err(internal)?;
                let raw_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if !policy.enabled {
                    self.audit_event(
                        client_name,
                        transport,
                        "prompts/get",
                        false,
                        0,
                        format!("Blocked prompt '{raw_name}' (MCP disabled)"),
                        start.elapsed(),
                    );
                    return Err((
                        -32603,
                        "backtext MCP server is currently paused by user policy.".into(),
                    ));
                }
                let history_cutoff = if policy.max_history_days > 0 {
                    Some(Utc::now() - chrono::Duration::days(policy.max_history_days as i64))
                } else {
                    None
                };
                let slug = if raw_name.starts_with('/') {
                    raw_name.to_string()
                } else {
                    format!("/{raw_name}")
                };
                let recipes = self.storage.list_recipes().map_err(internal)?;
                let rec = recipes
                    .into_iter()
                    .find(|r| r.slug.eq_ignore_ascii_case(&slug))
                    .ok_or_else(|| (-32602, format!("Recipe prompt '{slug}' not found")))?;

                let meeting_id_opt = params
                    .pointer("/arguments/meeting_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                let mut text = rec.prompt_template;
                if let Some(ref mid) = meeting_id_opt {
                    let detail = self
                        .storage
                        .get_meeting_detail(mid)
                        .map_err(internal)?
                        .ok_or_else(|| (-32602, format!("Meeting '{mid}' not found")))?;
                    if history_cutoff
                        .map(|c| detail.meeting.started_at < c)
                        .unwrap_or(false)
                    {
                        self.audit_event(
                            client_name,
                            transport,
                            "prompts/get",
                            false,
                            0,
                            format!("Blocked prompt '{slug}' meeting_id='{mid}' outside max_history_days"),
                            start.elapsed(),
                        );
                        return Err((
                            -32603,
                            "Meeting falls outside MCP max_history_days policy window.".into(),
                        ));
                    }
                    let m = &detail.meeting;
                    let parts = m
                        .participants
                        .iter()
                        .map(|p| {
                            format!("{} ({})", p.display_name, p.identification_source.as_str())
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let actions = m
                        .action_items
                        .iter()
                        .map(|a| {
                            format!(
                                "- [{}] **{}**: {} ({})",
                                if a.completed { "x" } else { " " },
                                a.owner,
                                a.task,
                                a.due_hint.as_deref().unwrap_or("offen")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    text.push_str(&format!(
                        "\n\n---\n# Meeting-Kontext: {} (`{}`)\n- **Zeit:** {}\n- **App:** {}\n- **Teilnehmer:** {}\n\n## Executive Summary\n{}\n\n## Enhanced Notes\n{}\n\n## Eigene Notizen\n{}\n\n## Action Items\n{}",
                        m.title,
                        m.id,
                        m.started_at.format("%Y-%m-%d %H:%M UTC"),
                        m.detected_app,
                        parts,
                        m.executive_summary,
                        m.enhanced_markdown,
                        m.raw_user_notes,
                        actions
                    ));
                    if policy.allow_raw_transcripts && !detail.transcript.is_empty() {
                        let transcript_excerpt = detail
                            .transcript
                            .iter()
                            .take(120)
                            .map(|s| {
                                format!(
                                    "[{:02}:{:02} · {}] **{}**: {}",
                                    s.start_ms / 60_000,
                                    (s.start_ms % 60_000) / 1000,
                                    s.channel.as_str(),
                                    s.speaker_name,
                                    s.text
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        text.push_str(&format!("\n\n## Transkript-Auszug\n{transcript_excerpt}"));
                    }
                }

                if policy.allow_live_context {
                    let live_ctx = self.build_live_context_markdown(60).map_err(internal)?;
                    text.push_str(&format!("\n\n---\n{live_ctx}"));
                }

                let audit_summary = match meeting_id_opt {
                    Some(ref mid) => format!("slug='{slug}', meeting_id='{mid}'"),
                    None => format!("slug='{slug}'"),
                };
                self.audit_event(
                    client_name,
                    transport,
                    "prompts/get",
                    true,
                    1,
                    audit_summary,
                    start.elapsed(),
                );
                Ok(json!({
                    "description": rec.description_de,
                    "messages": [{
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": text
                        }
                    }]
                }))
            }
            _ => Err((-32601, format!("Unsupported MCP method: {method}"))),
        }
    }

    pub fn execute_tool(
        &self,
        tool_name: &str,
        args: &Value,
        client_name: &str,
        transport: &str,
    ) -> Result<Value> {
        let start = Instant::now();
        let policy = self.storage.get_mcp_policy()?;

        let record_audit = |allowed: bool, items: usize, summary: String| {
            let entry = McpAuditEntry {
                id: format!("aud_{}", uuid::Uuid::new_v4().simple()),
                client_name: client_name.to_string(),
                transport: transport.to_string(),
                tool_name: tool_name.to_string(),
                query_summary: summary,
                items_returned: items,
                duration_ms: start.elapsed().as_millis().max(1) as u64,
                allowed,
                created_at: Utc::now(),
            };
            let _ = self.storage.record_mcp_audit(&entry);
            self.events.publish(BacktextEvent::McpToolInvoked(entry));
        };

        if !policy.enabled {
            record_audit(false, 0, "MCP server disabled by user policy".into());
            return Ok(Self::tool_error(
                "backtext MCP server is currently paused by user policy.",
            ));
        }

        let history_cutoff = if policy.max_history_days > 0 {
            Some(Utc::now() - chrono::Duration::days(policy.max_history_days as i64))
        } else {
            None
        };
        let is_source_allowed = |kind: &str| match kind {
            "transcript" => policy.allow_raw_transcripts,
            "screenshare" => policy.allow_screenshare_ocr,
            "clipboard" => policy.allow_clipboard,
            "screen_context" | "episode" => policy.allow_live_context,
            _ => true,
        };

        match tool_name {
            "get_live_context" => {
                if !policy.allow_live_context {
                    record_audit(false, 0, "Blocked by allow_live_context=false".into());
                    return Ok(Self::tool_error(
                        "Live screen context access is disabled in backtext MCP Governance.",
                    ));
                }
                let lookback_mins = args
                    .get("lookback_minutes")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(90);
                let md = self.build_live_context_markdown(lookback_mins)?;
                record_audit(
                    true,
                    1,
                    format!("lookback_minutes={}", lookback_mins.clamp(1, 10_080)),
                );
                Ok(Self::tool_text(md))
            }
            "search_memory" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(8)
                    .clamp(1, 50) as usize;
                let source = args
                    .get("source_kind")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "all");
                if let Some(sk) = source {
                    if !is_source_allowed(sk) {
                        record_audit(
                            false,
                            0,
                            format!("Blocked search_memory for disallowed source_kind={sk}"),
                        );
                        return Ok(Self::tool_error(&format!(
                            "Source kind '{sk}' is restricted by backtext MCP Governance."
                        )));
                    }
                }
                let project = args.get("project").and_then(|v| v.as_str());
                let max_age = if policy.max_history_days > 0 {
                    Some(policy.max_history_days)
                } else {
                    None
                };
                let hits: Vec<MemorySearchHit> = self
                    .storage
                    .search_hybrid(query, limit, source, project, max_age)?
                    .into_iter()
                    .filter(|h| is_source_allowed(&h.source_kind))
                    .collect();
                let count = hits.len();
                let mut md = format!("# backtext Memory Search (`{query}` — {count} Treffer)\n\n");
                for h in &hits {
                    md.push_str(&format!(
                        "- **[{}] {}** (`doc_id`: `{}`, Score `{:.2}`, `{}`)\n  {}\n",
                        h.source_kind,
                        h.title,
                        h.id,
                        h.score,
                        h.timestamp.format("%Y-%m-%d %H:%M UTC"),
                        h.snippet
                    ));
                }
                if count > 0 {
                    md.push_str("\n> Volltext abrufen mit `get_memory_item(doc_id=\"...\")`.\n");
                }
                record_audit(true, count, format!("query='{query}'"));
                Ok(Self::tool_text(md))
            }
            "list_meetings" => {
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(10)
                    .clamp(1, 50) as usize;
                let meetings: Vec<Meeting> = self
                    .storage
                    .list_meetings()?
                    .into_iter()
                    .filter(|m| history_cutoff.map(|c| m.started_at >= c).unwrap_or(true))
                    .take(limit)
                    .collect();
                let count = meetings.len();
                let mut md = String::from("# Meetings in backtext\n\n");
                for m in &meetings {
                    let parts: Vec<String> = m
                        .participants
                        .iter()
                        .map(|p| p.display_name.clone())
                        .collect();
                    md.push_str(&format!(
                        "- **`{}` — {}** (`{}`, Status: `{}`)\n  - *Teilnehmer:* {}\n  - *Summary:* {}\n  - *Action Items:* {}\n",
                        m.id,
                        m.title,
                        m.started_at.format("%Y-%m-%d %H:%M UTC"),
                        m.status.as_str(),
                        parts.join(", "),
                        if m.executive_summary.is_empty() {
                            m.prep_brief.as_deref().unwrap_or("Geplant")
                        } else {
                            m.executive_summary.as_str()
                        },
                        m.action_items.len()
                    ));
                }
                record_audit(true, count, format!("limit={limit}"));
                Ok(Self::tool_text(md))
            }
            "get_meeting_context" => {
                let meeting_id = args
                    .get("meeting_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let Some(detail) = self.storage.get_meeting_detail(meeting_id)? else {
                    record_audit(true, 0, format!("meeting_id='{meeting_id}' (not found)"));
                    return Ok(Self::tool_error(&format!(
                        "Meeting '{meeting_id}' not found."
                    )));
                };
                if history_cutoff
                    .map(|c| detail.meeting.started_at < c)
                    .unwrap_or(false)
                {
                    record_audit(
                        false,
                        0,
                        format!("Blocked meeting_id='{meeting_id}' outside max_history_days"),
                    );
                    return Ok(Self::tool_error(
                        "Meeting falls outside MCP max_history_days policy window.",
                    ));
                }
                let m = &detail.meeting;
                let parts = m
                    .participants
                    .iter()
                    .map(|p| {
                        format!(
                            "{} ({}, {:.0}%)",
                            p.display_name,
                            p.identification_source.as_str(),
                            p.confidence * 100.0
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let actions = m
                    .action_items
                    .iter()
                    .map(|a| {
                        format!(
                            "- [{}] **{}**: {} ({})",
                            if a.completed { "x" } else { " " },
                            a.owner,
                            a.task,
                            a.due_hint.as_deref().unwrap_or("offen")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let md = format!(
                    "# {}\n- **App:** {}\n- **Teilnehmer:** {}\n\n## Executive Summary\n{}\n\n## Enhanced Notes\n{}\n\n## Eigene Notizen\n{}\n\n## Action Items\n{}",
                    m.title, m.detected_app, parts, m.executive_summary, m.enhanced_markdown, m.raw_user_notes, actions
                );
                record_audit(true, 1, format!("meeting_id='{meeting_id}'"));
                Ok(Self::tool_text(md))
            }
            "get_meeting_transcript" => {
                if !policy.allow_raw_transcripts {
                    record_audit(false, 0, "Blocked by allow_raw_transcripts=false".into());
                    return Ok(Self::tool_error(
                        "Raw transcript access is restricted by backtext MCP Governance.",
                    ));
                }
                let meeting_id = args
                    .get("meeting_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let speaker_filter = args.get("speaker").and_then(|v| v.as_str());
                let Some(detail) = self.storage.get_meeting_detail(meeting_id)? else {
                    record_audit(true, 0, format!("meeting_id='{meeting_id}' (not found)"));
                    return Ok(Self::tool_error(&format!(
                        "Meeting '{meeting_id}' not found."
                    )));
                };
                if history_cutoff
                    .map(|c| detail.meeting.started_at < c)
                    .unwrap_or(false)
                {
                    record_audit(
                        false,
                        0,
                        format!(
                            "Blocked transcript meeting_id='{meeting_id}' outside max_history_days"
                        ),
                    );
                    return Ok(Self::tool_error(
                        "Meeting falls outside MCP max_history_days policy window.",
                    ));
                }
                let segs: Vec<&TranscriptSegment> = detail
                    .transcript
                    .iter()
                    .filter(|s| {
                        speaker_filter
                            .map(|sf| s.speaker_name.to_lowercase().contains(&sf.to_lowercase()))
                            .unwrap_or(true)
                    })
                    .collect();
                let count = segs.len();
                let body = segs
                    .iter()
                    .map(|s| {
                        format!(
                            "[{:02}:{:02} · {}] **{}**: {}",
                            s.start_ms / 60_000,
                            (s.start_ms % 60_000) / 1000,
                            s.channel.as_str(),
                            s.speaker_name,
                            s.text
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                record_audit(true, count, format!("meeting_id='{meeting_id}'"));
                Ok(Self::tool_text(format!(
                    "# Volltranskript — {}\n\n{}",
                    detail.meeting.title, body
                )))
            }
            "get_meeting_screenshots" => {
                if !policy.allow_screenshare_ocr {
                    record_audit(false, 0, "Blocked by allow_screenshare_ocr=false".into());
                    return Ok(Self::tool_error(
                        "Screen-share OCR access is disabled by policy.",
                    ));
                }
                let meeting_id = args
                    .get("meeting_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let Some(detail) = self.storage.get_meeting_detail(meeting_id)? else {
                    record_audit(true, 0, format!("meeting_id='{meeting_id}' (not found)"));
                    return Ok(Self::tool_error(&format!(
                        "Meeting '{meeting_id}' not found."
                    )));
                };
                if history_cutoff
                    .map(|c| detail.meeting.started_at < c)
                    .unwrap_or(false)
                {
                    record_audit(false, 0, format!("Blocked screenshots meeting_id='{meeting_id}' outside max_history_days"));
                    return Ok(Self::tool_error(
                        "Meeting falls outside MCP max_history_days policy window.",
                    ));
                }
                let count = detail.screenshares.len();
                let body = detail
                    .screenshares
                    .iter()
                    .map(|f| {
                        format!(
                            "### {:02}:{:02} — {} (Präsentiert von: {}, dHash `{}`)\n{}",
                            f.captured_at_ms / 60_000,
                            (f.captured_at_ms % 60_000) / 1000,
                            f.slide_title,
                            f.presenter_name.as_deref().unwrap_or("Unbekannt"),
                            f.dhash_hex,
                            f.ocr_text
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                record_audit(true, count, format!("meeting_id='{meeting_id}'"));
                Ok(Self::tool_text(format!(
                    "# Screen-Sharing-Folien & OCR — {}\n\n{}",
                    detail.meeting.title, body
                )))
            }
            "get_person_dossier" => {
                let name_q = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let persons = self.storage.list_persons()?;
                let matched: Vec<&Person> = persons
                    .iter()
                    .filter(|p| p.full_name.to_lowercase().contains(&name_q.to_lowercase()))
                    .collect();
                let count = matched.len();
                let mut md = format!("# Personen-Dossier (`{name_q}`)\n\n");
                for p in matched {
                    md.push_str(&format!(
                        "## {} ({})\n- **E-Mail:** {}\n- **Rolle & Kontext:** {}\n- **Voiceprint-Status:** {} Stimmproben ({:.0}% Konfidenz)\n- **Offene Zusagen:**\n{}\n\n",
                        p.full_name,
                        p.company.as_deref().unwrap_or("Extern"),
                        p.email.as_deref().unwrap_or("—"),
                        p.role_notes,
                        p.voiceprint_samples,
                        p.voiceprint_confidence * 100.0,
                        p.open_commitments
                            .iter()
                            .map(|c| format!("  - {c}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ));
                }
                record_audit(true, count, format!("name='{name_q}'"));
                Ok(Self::tool_text(md))
            }
            "get_project_context" => {
                let project = args
                    .get("project")
                    .and_then(|v| v.as_str())
                    .unwrap_or("backtext");
                let max_age = if policy.max_history_days > 0 {
                    Some(policy.max_history_days)
                } else {
                    None
                };
                let hits: Vec<MemorySearchHit> = self
                    .storage
                    .search_hybrid(project, 12, None, Some(project), max_age)?
                    .into_iter()
                    .filter(|h| is_source_allowed(&h.source_kind))
                    .collect();
                let count = hits.len();
                let body = hits
                    .iter()
                    .map(|h| format!("- **[{}] {}**: {}", h.source_kind, h.title, h.snippet))
                    .collect::<Vec<_>>()
                    .join("\n");
                record_audit(true, count, format!("project='{project}'"));
                Ok(Self::tool_text(format!(
                    "# Projekt-Dossier: `{project}`\n\n{body}"
                )))
            }
            "get_user_profile" => {
                let profile = self.storage.get_user_profile()?;
                let vocab = self.storage.list_vocabulary()?;
                let learned = self.storage.list_learned_preferences()?;
                let md = render_personalization_dossier(&profile, &vocab, &learned);
                record_audit(true, 1, "Personalization profile requested".into());
                Ok(Self::tool_text(md))
            }
            "remember_agent_insight" => {
                if !policy.allow_agent_writeback {
                    record_audit(false, 0, "Blocked by allow_agent_writeback=false".into());
                    return Ok(Self::tool_error(
                        "Agent write-back is disabled in backtext settings.",
                    ));
                }
                let raw_title = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Agent Insight")
                    .trim();
                let raw_content = args
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if raw_content.is_empty() {
                    record_audit(
                        false,
                        0,
                        "Rejected empty remember_agent_insight content".into(),
                    );
                    return Ok(Self::tool_error("Parameter 'content' must not be empty."));
                }
                let bounded_title: String = raw_title.chars().take(200).collect();
                let bounded_content: String = raw_content.chars().take(16_384).collect();
                let (clean_title, _) = backtext_context::scrub_secrets_and_pii(&bounded_title);
                let (clean_content, _) = backtext_context::scrub_secrets_and_pii(&bounded_content);
                let project = args.get("project").and_then(|v| v.as_str());
                let ep = ContextEpisode {
                    id: format!("ep_agent_{}", uuid::Uuid::new_v4().simple()),
                    started_at: Utc::now(),
                    ended_at: Utc::now(),
                    title: format!("[Agent Note] {clean_title}"),
                    summary: clean_content,
                    primary_apps: vec![client_name.to_string()],
                    urls: vec![],
                    project_tag: project.map(|s| s.to_string()),
                    importance_score: 0.90,
                    snapshot_count: 1,
                };
                self.storage.upsert_context_episode(&ep)?;
                self.events
                    .publish(BacktextEvent::ContextEpisodeUpdated(ep.clone()));
                record_audit(true, 1, format!("Saved insight '{clean_title}'"));
                Ok(Self::tool_text(format!(
                    "Saved insight `{}` (`{}`) to backtext memory.",
                    ep.title, ep.id
                )))
            }
            "get_memory_item" => {
                let doc_id = args
                    .get("doc_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if doc_id.is_empty() {
                    record_audit(false, 0, "Rejected empty get_memory_item doc_id".into());
                    return Ok(Self::tool_error("Parameter 'doc_id' must not be empty."));
                }
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(12_000)
                    .clamp(200, 50_000) as usize;
                let Some(doc) = self.storage.get_memory_document(doc_id)? else {
                    record_audit(true, 0, format!("doc_id='{doc_id}' (not found)"));
                    return Ok(Self::tool_error(&format!(
                        "Memory document '{doc_id}' not found."
                    )));
                };
                if !is_source_allowed(&doc.source_kind) {
                    record_audit(
                        false,
                        0,
                        format!(
                            "Blocked get_memory_item doc_id='{doc_id}' (source_kind={})",
                            doc.source_kind
                        ),
                    );
                    return Ok(Self::tool_error(&format!(
                        "Source kind '{}' is restricted by backtext MCP Governance.",
                        doc.source_kind
                    )));
                }
                if history_cutoff.map(|c| doc.timestamp < c).unwrap_or(false) {
                    record_audit(
                        false,
                        0,
                        format!(
                            "Blocked get_memory_item doc_id='{doc_id}' outside max_history_days"
                        ),
                    );
                    return Ok(Self::tool_error(
                        "Memory item falls outside MCP max_history_days policy window.",
                    ));
                }
                let total_chars = doc.body.chars().count();
                let body_display: String = if total_chars > max_chars {
                    let prefix: String = doc.body.chars().take(max_chars).collect();
                    format!("{prefix}\n\n[… gekürzt auf {max_chars} von {total_chars} Zeichen]")
                } else {
                    doc.body.clone()
                };
                let project_line = doc
                    .project_tag
                    .as_deref()
                    .filter(|p| !p.trim().is_empty())
                    .map(|p| format!("- **Projekt:** `{p}`\n"))
                    .unwrap_or_default();
                let md = format!(
                    "# {}\n- **doc_id:** `{}`\n- **Quelle:** `{}`\n- **Zeitstempel:** `{}`\n{}\n## Volltext\n{}",
                    doc.title,
                    doc.doc_id,
                    doc.source_kind,
                    doc.timestamp.format("%Y-%m-%d %H:%M UTC"),
                    project_line,
                    body_display
                );
                record_audit(true, 1, format!("doc_id='{doc_id}'"));
                Ok(Self::tool_text(md))
            }
            "list_recent_snapshots" => {
                if !policy.allow_live_context {
                    record_audit(
                        false,
                        0,
                        "Blocked list_recent_snapshots (allow_live_context=false)".into(),
                    );
                    return Ok(Self::tool_error(
                        "Live screen context access is disabled in backtext MCP Governance.",
                    ));
                }
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(10)
                    .clamp(1, 50) as usize;
                let lookback_mins = args
                    .get("lookback_minutes")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(180)
                    .clamp(1, 10_080);
                let app_filter = args
                    .get("app_name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_lowercase());
                let lookback_cutoff = Utc::now() - chrono::Duration::minutes(lookback_mins);
                let effective_cutoff = match history_cutoff {
                    Some(hc) if hc > lookback_cutoff => hc,
                    _ => lookback_cutoff,
                };
                let fetch_cap = limit.saturating_mul(4).max(40);
                let snapshots: Vec<ContextSnapshot> = self
                    .storage
                    .list_recent_snapshots(fetch_cap)?
                    .into_iter()
                    .filter(|s| s.captured_at >= effective_cutoff)
                    .filter(|s| {
                        app_filter
                            .as_ref()
                            .map(|f| s.app_name.to_lowercase().contains(f))
                            .unwrap_or(true)
                    })
                    .take(limit)
                    .collect();
                let count = snapshots.len();
                let mut md = format!("# Jüngste Kontext-Snapshots ({count} Einträge)\n\n");
                for s in &snapshots {
                    let excerpt: String = s.extracted_text.trim().chars().take(600).collect();
                    let url_part = s
                        .browser_url
                        .as_deref()
                        .filter(|u| !u.trim().is_empty())
                        .map(|u| format!("\n  - *URL:* {u}"))
                        .unwrap_or_default();
                    md.push_str(&format!(
                        "- **[{}]** `{}` (`{}`, `{}`, {} s, `{}`){}\n  {}\n",
                        s.app_name,
                        s.window_title,
                        s.captured_at.format("%Y-%m-%d %H:%M UTC"),
                        s.id,
                        s.dwell_ms / 1000,
                        s.extraction_method.as_str(),
                        url_part,
                        excerpt
                    ));
                }
                record_audit(
                    true,
                    count,
                    format!("limit={limit}, lookback_minutes={lookback_mins}"),
                );
                Ok(Self::tool_text(md))
            }
            "list_dictations" => {
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(15)
                    .clamp(1, 50) as usize;
                let entries: Vec<DictationEntry> = self
                    .storage
                    .list_dictation_history(limit.saturating_mul(2))?
                    .into_iter()
                    .filter(|d| history_cutoff.map(|c| d.created_at >= c).unwrap_or(true))
                    .take(limit)
                    .collect();
                let count = entries.len();
                let mut md = format!("# Letzte Diktate ({count} Einträge)\n\n");
                for d in &entries {
                    let cleaned = d.cleaned_text.trim();
                    let raw = d.raw_text.trim();
                    let text_block = if !raw.is_empty() && raw != cleaned {
                        format!("*Bereinigt:* {cleaned}\n  - *Rohtext:* {raw}")
                    } else {
                        format!("*Text:* {cleaned}")
                    };
                    md.push_str(&format!(
                        "- **`{}` · {}** (`{} ms`, {})\n  - {}\n",
                        d.created_at.format("%Y-%m-%d %H:%M UTC"),
                        d.target_app,
                        d.duration_ms,
                        if d.pasted {
                            "eingefügt"
                        } else {
                            "nur Verlauf"
                        },
                        text_block
                    ));
                    if let Some(ctx) = &d.context {
                        md.push_str(&format!(
                            "  - *Smart Context:* {:?} · {:?} · Stil {:?}{}\n",
                            ctx.status,
                            ctx.app_category,
                            ctx.style,
                            ctx.auto_learn
                                .map(|s| format!(" · Auto-Lernen {s:?}"))
                                .unwrap_or_default()
                        ));
                    }
                }
                record_audit(true, count, format!("limit={limit}"));
                Ok(Self::tool_text(md))
            }
            "list_action_items" => {
                let status = args
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("open")
                    .trim()
                    .to_lowercase();
                let owner_filter = args
                    .get("owner")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_lowercase());
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(30)
                    .clamp(1, 100) as usize;
                let include_suggested = args
                    .get("include_suggested")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let meetings = self.storage.list_meetings()?;
                let mut rows: Vec<String> = Vec::new();
                'outer: for m in meetings
                    .into_iter()
                    .filter(|m| history_cutoff.map(|c| m.started_at >= c).unwrap_or(true))
                {
                    for a in m.action_items {
                        let status_match = match status.as_str() {
                            "completed" => a.completed,
                            "all" => true,
                            _ => !a.completed,
                        };
                        if !status_match {
                            continue;
                        }
                        if let Some(ref own) = owner_filter {
                            if !a.owner.to_lowercase().contains(own) {
                                continue;
                            }
                        }
                        rows.push(format!(
                            "- [{}] **{}**: {} *(Frist: {} · Meeting: `{}` — {})*",
                            if a.completed { "x" } else { " " },
                            a.owner,
                            a.task,
                            a.due_hint.as_deref().unwrap_or("offen"),
                            m.id,
                            m.title
                        ));
                        if rows.len() >= limit {
                            break 'outer;
                        }
                    }
                }

                let replica_allows_tasks = self
                    .storage
                    .get_cloud_sync_replica_meta()
                    .ok()
                    .flatten()
                    .map(|m| m.policy.include_tasks)
                    .unwrap_or(false);
                if rows.len() < limit && (policy.allow_live_context || replica_allows_tasks) {
                    if let Ok(ctx_tasks) = self.storage.list_context_tasks(None, limit) {
                        for ct in ctx_tasks.into_iter().filter(|t| {
                            (replica_allows_tasks && t.status == "accepted")
                                || history_cutoff.map(|c| t.created_at >= c).unwrap_or(true)
                        }) {
                            let status_match = match status.as_str() {
                                "completed" => ct.status == "completed",
                                "all" => {
                                    ct.status == "accepted"
                                        || ct.status == "completed"
                                        || (include_suggested && ct.status == "suggested")
                                }
                                _ => {
                                    ct.status == "accepted"
                                        || (include_suggested && ct.status == "suggested")
                                }
                            };
                            if !status_match {
                                continue;
                            }
                            if let Some(ref own) = owner_filter {
                                if !ct.owner.to_lowercase().contains(own) {
                                    continue;
                                }
                            }
                            let suggestion_badge = if ct.status == "suggested" {
                                " `[Vorschlag]`"
                            } else {
                                ""
                            };
                            let conf_pct = (ct.confidence * 100.0).round() as u32;
                            rows.push(format!(
                                "- [{}] **{}**: {}{} *(Frist: {} · [Kontext · {} · {}%])* — „{}“",
                                if ct.status == "completed" { "x" } else { " " },
                                ct.owner,
                                ct.task,
                                suggestion_badge,
                                ct.due_hint.as_deref().unwrap_or("offen"),
                                ct.source_app,
                                conf_pct,
                                ct.evidence_quote
                            ));
                            if rows.len() >= limit {
                                break;
                            }
                        }
                    }
                }

                let count = rows.len();
                let md = format!(
                    "# Action Items (Filter: `{status}` — {count} Treffer)\n\n{}",
                    rows.join("\n")
                );
                record_audit(
                    true,
                    count,
                    format!(
                        "status='{status}', include_suggested={include_suggested}, limit={limit}"
                    ),
                );
                Ok(Self::tool_text(md))
            }
            _ => {
                record_audit(false, 0, format!("Unknown tool '{tool_name}'"));
                Ok(Self::tool_error(&format!("Unknown tool: {tool_name}")))
            }
        }
    }

    pub fn build_live_context_markdown(&self, lookback_mins: i64) -> Result<String> {
        let profile = self.storage.get_user_profile()?;
        let policy = self.storage.get_mcp_policy()?;
        let clamped_mins = lookback_mins.clamp(1, 10_080);
        let lookback_cutoff = Utc::now() - chrono::Duration::minutes(clamped_mins);
        let history_cutoff = if policy.max_history_days > 0 {
            Some(Utc::now() - chrono::Duration::days(policy.max_history_days as i64))
        } else {
            None
        };
        let effective_cutoff = match history_cutoff {
            Some(hc) if hc > lookback_cutoff => hc,
            _ => lookback_cutoff,
        };

        let mut seen_windows: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        let snapshots: Vec<ContextSnapshot> = self
            .storage
            .list_recent_snapshots(24)?
            .into_iter()
            .filter(|s| s.captured_at >= effective_cutoff)
            .filter(|s| {
                seen_windows.insert((
                    s.app_name.trim().to_lowercase(),
                    s.window_title.trim().to_lowercase(),
                ))
            })
            .take(5)
            .collect();
        let episodes: Vec<ContextEpisode> = self
            .storage
            .list_context_episodes(16)?
            .into_iter()
            .filter(|e| e.ended_at >= effective_cutoff)
            .take(4)
            .collect();
        let meetings = self.storage.list_meetings()?;

        let mut md = format!(
            "# backtext Live Context (Nutzer: {}, Rolle: {})\n\n",
            profile.display_name, profile.role
        );

        if let Ok(Some(meta)) = self.storage.get_cloud_sync_replica_meta() {
            let age_secs = (Utc::now() - meta.last_synced_at).num_seconds().max(0);
            let age_label = if age_secs < 60 {
                format!("vor {age_secs} Sek.")
            } else if age_secs < 3_600 {
                format!("vor {} Min.", age_secs / 60)
            } else if age_secs < 86_400 {
                format!("vor {} Std.", age_secs / 3_600)
            } else {
                format!("vor {} Tagen", age_secs / 86_400)
            };
            md.push_str(&format!(
                "> **Remote-Replica-Hinweis:** Letzter Sync am `{}` ({age_label}, Gerät: `{}`). Daten entsprechen dem letzten Push und können älter sein, falls das Quellgerät offline ist.\n\n",
                meta.last_synced_at.format("%Y-%m-%d %H:%M UTC"),
                meta.device_name,
            ));
        }

        if let Some(front) = snapshots.first() {
            let front_text: String = front.extracted_text.trim().chars().take(2500).collect();
            md.push_str(&format!(
                "## Aktiver Fokus (Frontmost App)\n- **App & Fenster:** {} — `{}`\n",
                front.app_name, front.window_title
            ));
            if let Some(ref url) = front.browser_url {
                md.push_str(&format!("- **Aktive URL:** {url}\n"));
            }
            md.push_str(&format!("- **Sichtbarer Kontext:** {}\n\n", front_text));
        }

        if snapshots.len() > 1 {
            md.push_str("## Vorherige aktive Fenster\n");
            for snap in snapshots.iter().skip(1) {
                let excerpt: String = snap.extracted_text.trim().chars().take(900).collect();
                let url_suffix = snap
                    .browser_url
                    .as_deref()
                    .filter(|u| !u.trim().is_empty())
                    .map(|u| format!(" · {u}"))
                    .unwrap_or_default();
                md.push_str(&format!(
                    "- **{}** — `{}` ({}{}): {}\n",
                    snap.app_name,
                    snap.window_title,
                    snap.captured_at.format("%H:%M UTC"),
                    url_suffix,
                    excerpt
                ));
            }
            md.push('\n');
        }

        if !episodes.is_empty() {
            md.push_str("## Jüngste Arbeits-Episoden\n");
            for ep in &episodes {
                md.push_str(&format!(
                    "- **{}** ({}): {}\n",
                    ep.title,
                    ep.primary_apps.join(", "),
                    ep.summary
                ));
            }
            md.push('\n');
        }

        if policy.allow_clipboard {
            let clips: Vec<ClipboardItem> = self
                .storage
                .list_clipboard_items(12)?
                .into_iter()
                .filter(|c| c.captured_at >= effective_cutoff)
                .take(3)
                .collect();
            if !clips.is_empty() {
                md.push_str("## Relevante Zwischenablage (gefiltert)\n");
                for c in &clips {
                    md.push_str(&format!(
                        "- `[{} · {}]` {}\n",
                        c.source_app, c.content_kind, c.text_preview
                    ));
                }
                md.push('\n');
            }
        }

        if let Some(latest_mtg) = meetings.iter().find(|m| {
            (m.status == MeetingStatus::Completed || m.status == MeetingStatus::Live)
                && history_cutoff.map(|c| m.started_at >= c).unwrap_or(true)
        }) {
            md.push_str(&format!(
                "## Letztes / Aktives Meeting: {}\n- **Zusammenfassung:** {}\n",
                latest_mtg.title, latest_mtg.executive_summary
            ));
        }

        Ok(md)
    }

    fn tool_text(text: String) -> Value {
        json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        })
    }

    fn tool_error(msg: &str) -> Value {
        json!({
            "content": [{ "type": "text", "text": msg }],
            "isError": true
        })
    }

    pub fn tool_definitions() -> Vec<Value> {
        let readonly_ann = json!({
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        });
        let write_ann = json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false
        });
        vec![
            json!({
                "name": "get_live_context",
                "description": "Returns what the user is actively working on right now: frontmost window plus previous distinct active windows, compacted recent work episodes, filtered clipboard snippets, and latest meeting summary.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "lookback_minutes": { "type": "integer", "description": "Lookback horizon in minutes (default: 90)" }
                    }
                }
            }),
            json!({
                "name": "search_memory",
                "description": "Hybrid BM25 full-text + semantic vector search across meetings, transcripts, screen-sharing OCR, work episodes, and clipboard. Returns snippets and doc_id handles for full retrieval via get_memory_item.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Natural language or keyword query" },
                        "source_kind": { "type": "string", "description": "Optional filter: all | meeting | transcript | screenshare | episode | screen_context | clipboard" },
                        "project": { "type": "string", "description": "Optional project tag filter" },
                        "limit": { "type": "integer", "description": "Max results (default: 8)" }
                    },
                    "required": ["query"]
                }
            }),
            json!({
                "name": "get_memory_item",
                "description": "Retrieves the full untruncated text body and metadata of a memory document returned by search_memory (by doc_id), enforcing backtext privacy governance.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "doc_id": { "type": "string", "description": "Document ID (doc_id) returned by search_memory" },
                        "max_chars": { "type": "integer", "description": "Optional max character cap (default: 12000, max: 50000)" }
                    },
                    "required": ["doc_id"]
                }
            }),
            json!({
                "name": "list_recent_snapshots",
                "description": "Lists recent ambient window/tab context snapshots (app, window title, URL, extracted AX/OCR text) with optional app_name filter.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "description": "Max snapshots to return (default: 10)" },
                        "lookback_minutes": { "type": "integer", "description": "Lookback window in minutes (default: 180)" },
                        "app_name": { "type": "string", "description": "Optional case-insensitive app name filter" }
                    }
                }
            }),
            json!({
                "name": "list_dictations",
                "description": "Lists recent voice dictations captured with backtext (target app, cleaned text, and raw transcript when polished).",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "description": "Max dictations to list (default: 15)" }
                    }
                }
            }),
            json!({
                "name": "list_action_items",
                "description": "Lists action items extracted from meetings and approved context tasks, filterable by completion status (open/completed/all) and owner.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "status": { "type": "string", "description": "Filter: open (default) | completed | all" },
                        "owner": { "type": "string", "description": "Optional case-insensitive owner filter" },
                        "include_suggested": { "type": "boolean", "description": "Also include unconfirmed high-confidence context task suggestions (default: false)" },
                        "limit": { "type": "integer", "description": "Max action items to return (default: 30)" }
                    }
                }
            }),
            json!({
                "name": "list_meetings",
                "description": "Lists recent and upcoming meetings with attendees, executive summary, and action item count.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "description": "Max meetings to list (default: 10)" }
                    }
                }
            }),
            json!({
                "name": "get_meeting_context",
                "description": "Retrieves structured Granola-style enhanced notes, user notes, identified participants, and action items for a meeting.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "meeting_id": { "type": "string", "description": "Meeting ID (e.g. from list_meetings)" }
                    },
                    "required": ["meeting_id"]
                }
            }),
            json!({
                "name": "get_meeting_transcript",
                "description": "Retrieves the speaker-attributed transcript of a meeting (optional speaker filter).",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "meeting_id": { "type": "string" },
                        "speaker": { "type": "string", "description": "Optional speaker name filter" }
                    },
                    "required": ["meeting_id"]
                }
            }),
            json!({
                "name": "get_meeting_screenshots",
                "description": "Retrieves deduplicated screen-sharing slide titles and Apple Vision OCR text captured during a meeting.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "meeting_id": { "type": "string" }
                    },
                    "required": ["meeting_id"]
                }
            }),
            json!({
                "name": "get_person_dossier",
                "description": "Returns known context about a person: role, company, voiceprint status, and open commitments.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Person name or partial name" }
                    },
                    "required": ["name"]
                }
            }),
            json!({
                "name": "get_project_context",
                "description": "Bundles meetings, screen episodes, URLs, and notes associated with a project.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "Project name" }
                    },
                    "required": ["project"]
                }
            }),
            json!({
                "name": "get_user_profile",
                "description": "Returns the user's role, preferred output language, writing style, custom vocabulary glossary, and learned working preferences.",
                "annotations": readonly_ann.clone(),
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            }),
            json!({
                "name": "remember_agent_insight",
                "description": "Writes an agent summary, finding, or follow-up back into backtext memory so future agents and meetings have it.",
                "annotations": write_ann,
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "content": { "type": "string" },
                        "project": { "type": "string" }
                    },
                    "required": ["title", "content"]
                }
            }),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_jsonrpc_handshake_tools_and_audit_log_work_end_to_end() {
        let store = StorageEngine::open_in_memory().unwrap();
        let bus = EventBus::default();
        let mcp = McpServer::new(store.clone(), bus);

        let init_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": "2025-06-18" }
                }),
                "claude-desktop",
                "stdio",
            )
            .unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "backtext");

        let list_resp = mcp
            .handle_jsonrpc(
                &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
                "claude-desktop",
                "stdio",
            )
            .unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 14);
        for t in tools {
            let name = t["name"].as_str().unwrap();
            let expected_ro = name != "remember_agent_insight";
            assert_eq!(t["annotations"]["readOnlyHint"], json!(expected_ro));
        }

        let live_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "get_live_context",
                        "arguments": { "lookback_minutes": 60 }
                    }
                }),
                "cursor-agent",
                "http",
            )
            .unwrap();
        let text = live_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("backtext Live Context"));

        // Verify governance enforcement when transcripts are disabled
        let mut pol = store.get_mcp_policy().unwrap();
        pol.allow_raw_transcripts = false;
        store.save_mcp_policy(&pol).unwrap();

        let blocked_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "get_meeting_transcript",
                        "arguments": { "meeting_id": "mtg_arch_sync" }
                    }
                }),
                "cursor-agent",
                "http",
            )
            .unwrap();
        assert_eq!(blocked_resp["result"]["isError"], true);

        let audits = store.list_mcp_audit_logs(10).unwrap();
        assert_eq!(audits.len(), 2);
        assert!(!audits[0].allowed);
        assert!(audits[1].allowed);
    }

    #[test]
    fn mcp_enforces_governance_on_resources_prompts_search_lookback_and_secrets() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mcp = McpServer::new(store.clone(), EventBus::default());

        // Add an old snapshot & multiple recent distinct windows to verify lookback + multi-window focus
        let old_ts = Utc::now() - chrono::Duration::hours(5);
        let prev_ts = Utc::now() - chrono::Duration::minutes(12);
        let fresh_ts = Utc::now() - chrono::Duration::minutes(5);
        store
            .insert_context_snapshot(&ContextSnapshot {
                id: "snap_very_old".into(),
                captured_at: old_ts,
                app_bundle_id: "com.apple.Terminal".into(),
                app_name: "Terminal".into(),
                window_title: "OldTerminalSecretWindow".into(),
                browser_url: None,
                dwell_ms: 4000,
                dhash_hex: "1234567890abcdef".into(),
                extracted_text: "Very old snapshot text".into(),
                extraction_method: ExtractionMethod::Accessibility,
                relevance_score: 0.9,
                project_tag: None,
                redacted_secrets_count: 0,
                episode_id: None,
            })
            .unwrap();
        store
            .insert_context_snapshot(&ContextSnapshot {
                id: "snap_prev_work".into(),
                captured_at: prev_ts,
                app_bundle_id: "org.mozilla.firefox".into(),
                app_name: "Firefox".into(),
                window_title: "Architecture RFC #42".into(),
                browser_url: Some("https://example.com/rfc-42".into()),
                dwell_ms: 12000,
                dhash_hex: "aaaabbbbccccdddd".into(),
                extracted_text: "Spec details about deployment pipeline".into(),
                extraction_method: ExtractionMethod::VisionOcr,
                relevance_score: 0.95,
                project_tag: Some("backtext".into()),
                redacted_secrets_count: 0,
                episode_id: None,
            })
            .unwrap();
        store
            .insert_context_snapshot(&ContextSnapshot {
                id: "snap_fresh_mcp".into(),
                captured_at: fresh_ts,
                app_bundle_id: "com.apple.Terminal".into(),
                app_name: "Terminal".into(),
                window_title: "FreshTerminalWindow".into(),
                browser_url: None,
                dwell_ms: 4000,
                dhash_hex: "fedcba0987654321".into(),
                extracted_text: "Fresh snapshot context line".into(),
                extraction_method: ExtractionMethod::Accessibility,
                relevance_score: 0.9,
                project_tag: None,
                redacted_secrets_count: 0,
                episode_id: None,
            })
            .unwrap();

        let live_md = mcp.build_live_context_markdown(30).unwrap();
        assert!(live_md.contains("FreshTerminalWindow"));
        assert!(live_md.contains("Vorherige aktive Fenster"));
        assert!(live_md.contains("Architecture RFC #42"));
        assert!(!live_md.contains("OldTerminalSecretWindow"));

        // remember_agent_insight scrubs secrets
        let insight_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": {
                        "name": "remember_agent_insight",
                        "arguments": {
                            "title": "Deploy note",
                            "content": "Used token sk-ant-api03-secretvalue1234567890abcd for test"
                        }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        assert_eq!(insight_resp["result"]["isError"], false);
        let eps = store.list_context_episodes(5).unwrap();
        let saved = eps
            .iter()
            .find(|e| e.title.contains("Deploy note"))
            .unwrap();
        assert!(!saved.summary.contains("sk-ant-api03"));

        // Index full memory document -> search_memory returns doc_id -> get_memory_item returns full untruncated body
        let long_body = concat!(
            "Vollständiges Architektur-Memorandum über die Canary Rollout Pipeline für macOS Releases.\n\n",
            "In Phase 1 prüfen automatisierte Gatekeeper-Skripte Signatur, Notarisierung und Mikrofon-Entitlements auf dedizierten Runnern. ",
            "Danach folgt ein gestufter Ring-Rollout über interne Alpha-Tester, bevor signierte Delta-Artefakte für allgemeine Updates freigegeben werden. ",
            "Besonderes Augenmerk liegt auf konsistenter Telemetrie, sofortigem Rollback bei Startabbrüchen und sauberer Trennung von Sensor-Helfern und Hauptprozess.\n",
            "Ende des Dokuments."
        );
        store
            .index_memory_document(
                "doc_full_test_1",
                "meeting",
                "Canary Rollout Pipeline Memo",
                long_body,
                "Kurzes Snippet",
                Utc::now(),
                Some("backtext"),
                &json!({}),
            )
            .unwrap();

        let search_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 101,
                    "method": "tools/call",
                    "params": {
                        "name": "search_memory",
                        "arguments": { "query": "Canary Rollout Pipeline" }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        let search_md = search_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(
            search_md.contains("doc_full_test_1"),
            "search_md was:\n{search_md}"
        );
        assert!(
            search_md.contains("get_memory_item"),
            "search_md was:\n{search_md}"
        );

        let item_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 102,
                    "method": "tools/call",
                    "params": {
                        "name": "get_memory_item",
                        "arguments": { "doc_id": "doc_full_test_1" }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        assert_eq!(item_resp["result"]["isError"], false);
        let item_md = item_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(item_md.contains("Ende des Dokuments."));

        // prompts/get honors arguments.meeting_id and embeds seeded meeting context
        let first_meeting_id = store.list_meetings().unwrap().first().unwrap().id.clone();
        let first_recipe_slug = store
            .list_recipes()
            .unwrap()
            .first()
            .unwrap()
            .slug
            .trim_start_matches('/')
            .to_string();
        let prompt_with_mtg = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 103,
                    "method": "prompts/get",
                    "params": {
                        "name": first_recipe_slug,
                        "arguments": { "meeting_id": first_meeting_id }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        let prompt_text = prompt_with_mtg["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(prompt_text.contains("Meeting-Kontext:"));

        // list_recent_snapshots, list_dictations, and list_action_items return formatted Markdown
        let snaps_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 104,
                    "method": "tools/call",
                    "params": {
                        "name": "list_recent_snapshots",
                        "arguments": { "app_name": "Firefox", "limit": 5 }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        assert!(snaps_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Architecture RFC #42"));

        store
            .insert_dictation_entry(&DictationEntry {
                id: "dict_mcp_test_1".into(),
                raw_text: "äh hallo welt".into(),
                cleaned_text: "Hallo Welt.".into(),
                target_app: "Notes".into(),
                duration_ms: 1400,
                pasted: true,
                created_at: Utc::now(),
                context: None,
            })
            .unwrap();
        let dict_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 105,
                    "method": "tools/call",
                    "params": {
                        "name": "list_dictations",
                        "arguments": { "limit": 5 }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        let dict_md = dict_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(dict_md.contains("Hallo Welt."));
        assert!(dict_md.contains("äh hallo welt"));

        let actions_resp = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 106,
                    "method": "tools/call",
                    "params": {
                        "name": "list_action_items",
                        "arguments": { "status": "open", "limit": 10 }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        assert_eq!(actions_resp["result"]["isError"], false);

        // Disable live context & transcripts and confirm search_memory, get_memory_item & resources/read enforce policy
        let mut pol = store.get_mcp_policy().unwrap();
        pol.allow_live_context = false;
        pol.allow_raw_transcripts = false;
        store.save_mcp_policy(&pol).unwrap();

        store
            .index_memory_document(
                "doc_blocked_tr",
                "transcript",
                "Private Transcript",
                "Secret transcript text",
                "Secret snippet",
                Utc::now(),
                None,
                &json!({}),
            )
            .unwrap();
        let blocked_item = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 107,
                    "method": "tools/call",
                    "params": {
                        "name": "get_memory_item",
                        "arguments": { "doc_id": "doc_blocked_tr" }
                    }
                }),
                "test-agent",
                "http",
            )
            .unwrap();
        assert_eq!(blocked_item["result"]["isError"], true);

        let res_blocked = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "resources/read",
                    "params": { "uri": "backtext://context/now" }
                }),
                "test-agent",
                "http",
            )
            .unwrap();
        assert!(res_blocked.get("error").is_some());

        let search_blocked = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 12,
                    "method": "tools/call",
                    "params": {
                        "name": "search_memory",
                        "arguments": { "query": "ScreenCaptureKit", "source_kind": "transcript" }
                    }
                }),
                "test-agent",
                "http",
            )
            .unwrap();
        assert_eq!(search_blocked["result"]["isError"], true);

        // Disable MCP globally and ensure prompts/get is also rejected and audited
        pol.enabled = false;
        store.save_mcp_policy(&pol).unwrap();
        let prompt_blocked = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 13,
                    "method": "prompts/get",
                    "params": { "name": "follow-up-email" }
                }),
                "test-agent",
                "http",
            )
            .unwrap();
        assert!(prompt_blocked.get("error").is_some());

        // Unknown method yields -32601
        let unknown_method = mcp
            .handle_jsonrpc(
                &json!({ "jsonrpc": "2.0", "id": 14, "method": "nonexistent/method" }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        assert_eq!(unknown_method["error"]["code"], -32601);

        // Client config snippets include Bearer Authorization token plus Codex TOML & Antigravity JSON
        let snippets = mcp.client_config_snippets(None).unwrap();
        assert!(snippets.cursor_mcp_json.contains("Authorization"));
        assert!(snippets.cursor_mcp_json.contains("Bearer "));
        assert!(snippets.claude_code_cli.contains("Authorization: Bearer "));
        assert!(snippets.codex_cli_toml.contains("[mcp_servers.backtext]"));
        assert!(snippets.codex_cli_toml.contains("Bearer "));
        assert!(snippets.antigravity_cli_json.contains("\"serverUrl\""));
        assert!(snippets.antigravity_cli_json.contains("Bearer "));

        // Reset policy and verify list_action_items exposes context tasks respectfully
        pol.enabled = true;
        pol.allow_live_context = true;
        store.save_mcp_policy(&pol).unwrap();

        let accepted_task = ContextTask {
            id: "ctx_mcp_acc".into(),
            task: "Q4 Budget an Finanzen schicken".into(),
            owner: "Luka".into(),
            requester: Some("Mia".into()),
            due_hint: Some("Freitag".into()),
            project_tag: None,
            status: "accepted".into(),
            confidence: 0.94,
            direction: "direct_request_to_me".into(),
            extraction_mode: "hybrid_llm".into(),
            rationale: "Direkte Bitte".into(),
            evidence_quote: "kannst du das Q4 Budget an Finanzen schicken".into(),
            source_kind: "email".into(),
            source_app: "Mail".into(),
            source_window_title: "Q4 Budget".into(),
            source_url: None,
            source_snapshot_id: None,
            source_episode_id: None,
            fingerprint_hash: "fp_mcp_acc".into(),
            notified_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            expires_at: None,
            completed_at: None,
            completion_source: None,
            completion_evidence: None,
            completion_app: None,
            has_screenshot: false,
        };
        let suggested_task = ContextTask {
            id: "ctx_mcp_sug".into(),
            task: "API Token Rotation prüfen".into(),
            status: "suggested".into(),
            fingerprint_hash: "fp_mcp_sug".into(),
            evidence_quote: "kannst du die API Token Rotation prüfen".into(),
            expires_at: Some(Utc::now() + chrono::Duration::days(7)),
            ..accepted_task.clone()
        };
        store
            .upsert_context_task(&accepted_task, &vec![0.1_f32; 256])
            .unwrap();
        store
            .upsert_context_task(&suggested_task, &vec![0.2_f32; 256])
            .unwrap();

        let actions_default = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 15,
                    "method": "tools/call",
                    "params": {
                        "name": "list_action_items",
                        "arguments": { "status": "open" }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        let txt_default = actions_default["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(txt_default.contains("Q4 Budget an Finanzen schicken"));
        assert!(!txt_default.contains("API Token Rotation prüfen"));

        let actions_with_sug = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 16,
                    "method": "tools/call",
                    "params": {
                        "name": "list_action_items",
                        "arguments": { "status": "open", "include_suggested": true }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        let txt_with_sug = actions_with_sug["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(txt_with_sug.contains("API Token Rotation prüfen"));
        assert!(txt_with_sug.contains("[Vorschlag]"));

        pol.allow_live_context = false;
        store.save_mcp_policy(&pol).unwrap();
        let actions_no_ctx = mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 17,
                    "method": "tools/call",
                    "params": {
                        "name": "list_action_items",
                        "arguments": { "status": "open", "include_suggested": true }
                    }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        let txt_no_ctx = actions_no_ctx["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(!txt_no_ctx.contains("Q4 Budget an Finanzen schicken"));
        assert!(!txt_no_ctx.contains("API Token Rotation prüfen"));
    }

    #[test]
    fn replica_metadata_adds_staleness_banner_and_allows_synced_tasks() {
        let local_store = StorageEngine::open_in_memory().unwrap();
        let local_mcp = McpServer::new(local_store.clone(), EventBus::default());
        let local_live = local_mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "get_live_context", "arguments": {} }
                }),
                "test-agent",
                "stdio",
            )
            .unwrap();
        let local_txt = local_live["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!local_txt.contains("Remote-Replica-Hinweis"));

        let now = Utc::now();
        local_store
            .set_cloud_sync_replica_meta(&CloudSyncReplicaMeta {
                last_synced_at: now - chrono::Duration::minutes(12),
                last_checked_at: now,
                device_name: "Studio Mac".to_string(),
                app_version: "1.9.10".to_string(),
                content_hash: "a".repeat(64),
                counts: CloudSyncCounts::default(),
                policy: CloudSyncPolicyProjection {
                    include_tasks: true,
                    include_context_snapshots: true,
                    ..Default::default()
                },
            })
            .unwrap();
        let replica_live = local_mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "get_live_context", "arguments": {} }
                }),
                "hermes-agent",
                "remote-streamable-http",
            )
            .unwrap();
        let replica_txt = replica_live["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(replica_txt.contains("Remote-Replica-Hinweis"));
        assert!(replica_txt.contains("Studio Mac"));
        assert!(replica_txt.contains("vor 12 Min."));

        // With live context disabled on a replica but include_tasks enabled, accepted tasks stay visible.
        let replica = StorageEngine::open_in_memory_replica().unwrap();
        let mut pol = replica.get_mcp_policy().unwrap();
        pol.allow_live_context = false;
        replica.save_mcp_policy(&pol).unwrap();
        replica
            .set_cloud_sync_replica_meta(&CloudSyncReplicaMeta {
                last_synced_at: now,
                last_checked_at: now,
                device_name: "Studio Mac".to_string(),
                app_version: "1.9.10".to_string(),
                content_hash: "b".repeat(64),
                counts: CloudSyncCounts::default(),
                policy: CloudSyncPolicyProjection {
                    include_tasks: true,
                    include_context_snapshots: false,
                    max_history_days: 30,
                    ..Default::default()
                },
            })
            .unwrap();
        replica
            .upsert_context_task(
                &ContextTask {
                    id: "ct_rep_1".into(),
                    task: "Angebot an Kunde senden".into(),
                    owner: "Me".into(),
                    requester: Some("Kunde".into()),
                    due_hint: None,
                    project_tag: None,
                    status: "accepted".into(),
                    confidence: 0.95,
                    direction: "inbound_request".into(),
                    extraction_mode: "offline_rule".into(),
                    rationale: "test".into(),
                    evidence_quote: "Bitte Angebot senden".into(),
                    source_kind: "email".into(),
                    source_app: "Mail".into(),
                    source_window_title: "Inbox".into(),
                    source_url: None,
                    source_snapshot_id: None,
                    source_episode_id: None,
                    fingerprint_hash: "fp_rep_1".into(),
                    notified_at: None,
                    created_at: now - chrono::Duration::days(120),
                    updated_at: now,
                    expires_at: None,
                    completed_at: None,
                    completion_source: None,
                    completion_evidence: None,
                    completion_app: None,
                    has_screenshot: false,
                },
                &[],
            )
            .unwrap();
        let replica_mcp = McpServer::new(replica, EventBus::default());
        let tasks_resp = replica_mcp
            .handle_jsonrpc(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": { "name": "list_action_items", "arguments": { "status": "open" } }
                }),
                "hermes-agent",
                "remote-streamable-http",
            )
            .unwrap();
        assert!(tasks_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Angebot an Kunde senden"));
    }
}
