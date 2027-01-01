use crate::search::delete_memory_docs_in_conn;
use crate::{normalize_domain_from_url, parse_dt, StorageEngine};
use anyhow::Result;
use backtext_core::*;
use chrono::{Duration, Utc};
use rusqlite::{params, OptionalExtension};

pub type SeenContextAppsAndDomains = (Vec<(String, String)>, Vec<String>);

impl StorageEngine {
    // -------------------------------------------------------------------------
    // Ambient Context Snapshots, Episodes & Clipboard
    // -------------------------------------------------------------------------

    pub fn insert_context_snapshot(&self, snap: &ContextSnapshot) -> Result<()> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT OR REPLACE INTO context_snapshots (
                    id, captured_at, app_bundle_id, app_name, window_title, browser_url,
                    dwell_ms, dhash_hex, extracted_text, extraction_method,
                    relevance_score, project_tag, redacted_secrets_count, episode_id
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    snap.id,
                    snap.captured_at.to_rfc3339(),
                    snap.app_bundle_id,
                    snap.app_name,
                    snap.window_title,
                    snap.browser_url,
                    snap.dwell_ms as i64,
                    snap.dhash_hex,
                    snap.extracted_text,
                    snap.extraction_method.as_str(),
                    snap.relevance_score,
                    snap.project_tag,
                    snap.redacted_secrets_count as i64,
                    snap.episode_id,
                ],
            )?;
        }
        let snippet: String = snap.extracted_text.chars().take(220).collect();
        self.index_memory_document(
            &format!("snapshot:{}", snap.id),
            "screen_context",
            &format!("{} — {}", snap.app_name, snap.window_title),
            &snap.extracted_text,
            &snippet,
            snap.captured_at,
            snap.project_tag.as_deref(),
            &serde_json::json!({
                "app": snap.app_name,
                "url": snap.browser_url,
                "method": snap.extraction_method.as_str(),
            }),
        )?;
        Ok(())
    }

    pub fn list_recent_snapshots(&self, limit: usize) -> Result<Vec<ContextSnapshot>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, captured_at, app_bundle_id, app_name, window_title, browser_url,
                    dwell_ms, dhash_hex, extracted_text, extraction_method,
                    relevance_score, project_tag, redacted_secrets_count, episode_id
             FROM context_snapshots ORDER BY captured_at DESC LIMIT ?1",
        )?;
        let items = stmt
            .query_map(params![limit as i64], |row| {
                Ok(ContextSnapshot {
                    id: row.get(0)?,
                    captured_at: parse_dt(&row.get::<_, String>(1)?),
                    app_bundle_id: row.get(2)?,
                    app_name: row.get(3)?,
                    window_title: row.get(4)?,
                    browser_url: row.get(5)?,
                    dwell_ms: row.get::<_, i64>(6)? as u64,
                    dhash_hex: row.get(7)?,
                    extracted_text: row.get(8)?,
                    extraction_method: ExtractionMethod::from_str(&row.get::<_, String>(9)?),
                    relevance_score: row.get(10)?,
                    project_tag: row.get(11)?,
                    redacted_secrets_count: row.get::<_, i64>(12)? as u32,
                    episode_id: row.get(13)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn upsert_context_episode(&self, ep: &ContextEpisode) -> Result<()> {
        let apps_json = serde_json::to_string(&ep.primary_apps)?;
        let urls_json = serde_json::to_string(&ep.urls)?;
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO context_episodes (
                    id, started_at, ended_at, title, summary,
                    primary_apps_json, urls_json, project_tag, importance_score, snapshot_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(id) DO UPDATE SET
                    ended_at = excluded.ended_at,
                    title = excluded.title,
                    summary = excluded.summary,
                    primary_apps_json = excluded.primary_apps_json,
                    urls_json = excluded.urls_json,
                    project_tag = excluded.project_tag,
                    importance_score = excluded.importance_score,
                    snapshot_count = excluded.snapshot_count",
                params![
                    ep.id,
                    ep.started_at.to_rfc3339(),
                    ep.ended_at.to_rfc3339(),
                    ep.title,
                    ep.summary,
                    apps_json,
                    urls_json,
                    ep.project_tag,
                    ep.importance_score,
                    ep.snapshot_count as i64,
                ],
            )?;
        }
        self.index_memory_document(
            &format!("episode:{}", ep.id),
            "episode",
            &ep.title,
            &format!(
                "{}\nApps: {}\nURLs: {}",
                ep.summary,
                ep.primary_apps.join(", "),
                ep.urls.join(" ")
            ),
            &ep.summary,
            ep.ended_at,
            ep.project_tag.as_deref(),
            &serde_json::json!({ "apps": ep.primary_apps, "urls": ep.urls }),
        )?;
        Ok(())
    }

    pub fn list_context_episodes(&self, limit: usize) -> Result<Vec<ContextEpisode>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, started_at, ended_at, title, summary,
                    primary_apps_json, urls_json, project_tag, importance_score, snapshot_count
             FROM context_episodes ORDER BY started_at DESC LIMIT ?1",
        )?;
        let items = stmt
            .query_map(params![limit as i64], |row| {
                let apps_str: String = row.get(5)?;
                let urls_str: String = row.get(6)?;
                Ok(ContextEpisode {
                    id: row.get(0)?,
                    started_at: parse_dt(&row.get::<_, String>(1)?),
                    ended_at: parse_dt(&row.get::<_, String>(2)?),
                    title: row.get(3)?,
                    summary: row.get(4)?,
                    primary_apps: serde_json::from_str(&apps_str).unwrap_or_default(),
                    urls: serde_json::from_str(&urls_str).unwrap_or_default(),
                    project_tag: row.get(7)?,
                    importance_score: row.get(8)?,
                    snapshot_count: row.get::<_, i64>(9)? as u32,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn insert_clipboard_item(&self, item: &ClipboardItem) -> Result<()> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT OR REPLACE INTO clipboard_items (
                    id, captured_at, source_app, content_kind, text_preview,
                    content_hash, relevance_score, project_tag
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    item.id,
                    item.captured_at.to_rfc3339(),
                    item.source_app,
                    item.content_kind,
                    item.text_preview,
                    item.content_hash,
                    item.relevance_score,
                    item.project_tag,
                ],
            )?;
        }
        self.index_memory_document(
            &format!("clipboard:{}", item.id),
            "clipboard",
            &format!("Clipboard ({})", item.source_app),
            &item.text_preview,
            &item.text_preview.chars().take(200).collect::<String>(),
            item.captured_at,
            item.project_tag.as_deref(),
            &serde_json::json!({ "source_app": item.source_app, "kind": item.content_kind }),
        )?;
        Ok(())
    }

    pub fn list_clipboard_items(&self, limit: usize) -> Result<Vec<ClipboardItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, captured_at, source_app, content_kind, text_preview, content_hash, relevance_score, project_tag
             FROM clipboard_items ORDER BY captured_at DESC LIMIT ?1",
        )?;
        let items = stmt
            .query_map(params![limit as i64], |row| {
                Ok(ClipboardItem {
                    id: row.get(0)?,
                    captured_at: parse_dt(&row.get::<_, String>(1)?),
                    source_app: row.get(2)?,
                    content_kind: row.get(3)?,
                    text_preview: row.get(4)?,
                    content_hash: row.get(5)?,
                    relevance_score: row.get(6)?,
                    project_tag: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Purges captured screen snapshots, episodes, clipboard history, and dictations from the last `minutes`.
    pub fn purge_recent_context(&self, minutes: i64) -> Result<usize> {
        let cutoff = (Utc::now() - Duration::minutes(minutes)).to_rfc3339();
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;

        let mut del_ids: Vec<String> = Vec::new();
        {
            let mut s1 = tx.prepare(
                "SELECT 'snapshot:' || id FROM context_snapshots WHERE captured_at >= ?1",
            )?;
            del_ids.extend(
                s1.query_map(params![cutoff], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );

            let mut s2 =
                tx.prepare("SELECT 'episode:' || id FROM context_episodes WHERE ended_at >= ?1")?;
            del_ids.extend(
                s2.query_map(params![cutoff], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );

            let mut s3 = tx.prepare(
                "SELECT 'clipboard:' || id FROM clipboard_items WHERE captured_at >= ?1",
            )?;
            del_ids.extend(
                s3.query_map(params![cutoff], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );
        }

        let c1 = tx.execute(
            "DELETE FROM context_snapshots WHERE captured_at >= ?1",
            params![cutoff],
        )?;
        let c2 = tx.execute(
            "DELETE FROM context_episodes WHERE ended_at >= ?1",
            params![cutoff],
        )?;
        let c3 = tx.execute(
            "DELETE FROM clipboard_items WHERE captured_at >= ?1",
            params![cutoff],
        )?;
        let c4 = tx.execute(
            "DELETE FROM dictation_history WHERE created_at >= ?1",
            params![cutoff],
        )?;
        let c5 = tx.execute(
            "DELETE FROM context_tasks
             WHERE status IN ('suggested', 'dismissed') AND created_at >= ?1",
            params![cutoff],
        )?;

        delete_memory_docs_in_conn(&tx, &del_ids)?;
        tx.commit()?;
        Ok(c1 + c2 + c3 + c4 + c5)
    }

    /// Enforces the user's configured `retention_days` policy on ambient context, dictations, and audit logs.
    pub fn purge_older_than_days(&self, retention_days: u32) -> Result<usize> {
        if retention_days == 0 {
            return Ok(0);
        }
        let cutoff = (Utc::now() - Duration::days(retention_days as i64)).to_rfc3339();
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;

        let mut del_ids: Vec<String> = Vec::new();
        {
            let mut s1 = tx.prepare(
                "SELECT 'snapshot:' || id FROM context_snapshots WHERE captured_at < ?1",
            )?;
            del_ids.extend(
                s1.query_map(params![cutoff], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );

            let mut s2 =
                tx.prepare("SELECT 'episode:' || id FROM context_episodes WHERE ended_at < ?1")?;
            del_ids.extend(
                s2.query_map(params![cutoff], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );

            let mut s3 = tx
                .prepare("SELECT 'clipboard:' || id FROM clipboard_items WHERE captured_at < ?1")?;
            del_ids.extend(
                s3.query_map(params![cutoff], |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok()),
            );
        }

        let c1 = tx.execute(
            "DELETE FROM context_snapshots WHERE captured_at < ?1",
            params![cutoff],
        )?;
        let c2 = tx.execute(
            "DELETE FROM context_episodes WHERE ended_at < ?1",
            params![cutoff],
        )?;
        let c3 = tx.execute(
            "DELETE FROM clipboard_items WHERE captured_at < ?1",
            params![cutoff],
        )?;
        let c4 = tx.execute(
            "DELETE FROM dictation_history WHERE created_at < ?1",
            params![cutoff],
        )?;
        let c5 = tx.execute(
            "DELETE FROM mcp_audit_logs WHERE created_at < ?1",
            params![cutoff],
        )?;
        let c6 = tx.execute(
            "DELETE FROM context_tasks
             WHERE status IN ('suggested', 'dismissed') AND created_at < ?1",
            params![cutoff],
        )?;

        delete_memory_docs_in_conn(&tx, &del_ids)?;
        tx.commit()?;
        Ok(c1 + c2 + c3 + c4 + c5 + c6)
    }

    /// Returns distinct `(app_name, app_bundle_id)` pairs and distinct normalized website domains
    /// previously observed in ambient context snapshots.
    pub fn list_seen_context_apps_and_domains(&self) -> Result<SeenContextAppsAndDomains> {
        let conn = self.conn.lock();
        let mut apps: Vec<(String, String)> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT app_name, app_bundle_id FROM context_snapshots
                 WHERE TRIM(app_name) != '' ORDER BY app_name ASC",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .filter_map(|r| r.ok());
            apps.extend(rows);
        }
        let mut domains: Vec<String> = Vec::new();
        let mut seen_dom: std::collections::HashSet<String> = std::collections::HashSet::new();
        {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT browser_url FROM context_snapshots
                 WHERE browser_url IS NOT NULL AND TRIM(browser_url) != ''",
            )?;
            let urls = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .filter_map(|r| r.ok());
            for raw in urls {
                if let Some(host) = normalize_domain_from_url(&raw) {
                    if seen_dom.insert(host.clone()) {
                        domains.push(host);
                    }
                }
            }
        }
        domains.sort();
        Ok((apps, domains))
    }

    pub fn update_snapshot_dwell(&self, snapshot_id: &str, added_ms: u64) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE context_snapshots SET dwell_ms = dwell_ms + ?2 WHERE id = ?1",
            params![snapshot_id, added_ms as i64],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Voice Typing Dictation History
    // -------------------------------------------------------------------------

    pub fn insert_dictation_entry(&self, entry: &DictationEntry) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO dictation_history (id, raw_text, cleaned_text, target_app, duration_ms, pasted, created_at, context_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                entry.id,
                entry.raw_text,
                entry.cleaned_text,
                entry.target_app,
                entry.duration_ms as i64,
                entry.pasted as i64,
                entry.created_at.to_rfc3339(),
                entry.context.as_ref().map(serde_json::to_string).transpose()?,
            ],
        )?;
        Ok(())
    }

    /// Stores how the post-paste correction watcher of a dictation ended.
    pub fn set_dictation_auto_learn_status(
        &self,
        id: &str,
        status: DictationAutoLearnStatus,
    ) -> Result<()> {
        let conn = self.conn.lock();
        let json: Option<String> = conn
            .query_row(
                "SELECT context_json FROM dictation_history WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let Some(mut info) =
            json.and_then(|j| serde_json::from_str::<DictationContextInfo>(&j).ok())
        else {
            return Ok(());
        };
        info.auto_learn = Some(status);
        conn.execute(
            "UPDATE dictation_history SET context_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&info)?],
        )?;
        Ok(())
    }

    pub fn list_dictation_history(&self, limit: usize) -> Result<Vec<DictationEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, raw_text, cleaned_text, target_app, duration_ms, pasted, created_at, context_json
             FROM dictation_history ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(DictationEntry {
                    id: row.get(0)?,
                    raw_text: row.get(1)?,
                    cleaned_text: row.get(2)?,
                    target_app: row.get(3)?,
                    duration_ms: row.get::<_, i64>(4)? as u64,
                    pasted: row.get::<_, i64>(5)? != 0,
                    created_at: parse_dt(&row.get::<_, String>(6)?),
                    context: row
                        .get::<_, Option<String>>(7)?
                        .and_then(|j| serde_json::from_str(&j).ok()),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn record_mcp_audit(&self, entry: &McpAuditEntry) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO mcp_audit_logs (
                id, client_name, transport, tool_name, query_summary,
                items_returned, duration_ms, allowed, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                entry.id,
                entry.client_name,
                entry.transport,
                entry.tool_name,
                entry.query_summary,
                entry.items_returned as i64,
                entry.duration_ms as i64,
                entry.allowed as i64,
                entry.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_mcp_audit_logs(&self, limit: usize) -> Result<Vec<McpAuditEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, client_name, transport, tool_name, query_summary,
                    items_returned, duration_ms, allowed, created_at
             FROM mcp_audit_logs ORDER BY created_at DESC, rowid DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(McpAuditEntry {
                    id: row.get(0)?,
                    client_name: row.get(1)?,
                    transport: row.get(2)?,
                    tool_name: row.get(3)?,
                    query_summary: row.get(4)?,
                    items_returned: row.get::<_, i64>(5)? as usize,
                    duration_ms: row.get::<_, i64>(6)? as u64,
                    allowed: row.get::<_, i64>(7)? != 0,
                    created_at: parse_dt(&row.get::<_, String>(8)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
