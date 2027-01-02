use crate::search::{
    decode_f32_vec, delete_memory_docs_in_conn, encode_f32_vec, index_memory_document_in_conn,
};
use crate::{parse_dt, StorageEngine};
use anyhow::{bail, Result};
use backtext_core::*;
use chrono::{Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};

fn row_to_context_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<ContextTask> {
    Ok(ContextTask {
        id: row.get(0)?,
        task: row.get(1)?,
        owner: row.get(2)?,
        requester: row.get(3)?,
        due_hint: row.get(4)?,
        project_tag: row.get(5)?,
        status: row.get(6)?,
        confidence: row.get(7)?,
        direction: row.get(8)?,
        extraction_mode: row.get(9)?,
        rationale: row.get(10)?,
        evidence_quote: row.get(11)?,
        source_kind: row.get(12)?,
        source_app: row.get(13)?,
        source_window_title: row.get(14)?,
        source_url: row.get(15)?,
        source_snapshot_id: row.get(16)?,
        source_episode_id: row.get(17)?,
        fingerprint_hash: row.get(18)?,
        notified_at: row.get::<_, Option<String>>(19)?.map(|s| parse_dt(&s)),
        created_at: parse_dt(&row.get::<_, String>(20)?),
        updated_at: parse_dt(&row.get::<_, String>(21)?),
        expires_at: row.get::<_, Option<String>>(22)?.map(|s| parse_dt(&s)),
        completed_at: row.get::<_, Option<String>>(23)?.map(|s| parse_dt(&s)),
        completion_source: row.get(24)?,
        completion_evidence: row.get(25)?,
        completion_app: row.get(26)?,
        has_screenshot: row.get::<_, i64>(27).unwrap_or(0) != 0,
    })
}

const CONTEXT_TASK_COLUMNS: &str =
    "id, task, owner, requester, due_hint, project_tag, status, confidence,
    direction, extraction_mode, rationale, evidence_quote, source_kind, source_app,
    source_window_title, source_url, source_snapshot_id, source_episode_id,
    fingerprint_hash, notified_at, created_at, updated_at, expires_at,
    completed_at, completion_source, completion_evidence, completion_app,
    (screenshot_data_url IS NOT NULL AND screenshot_data_url != '') AS has_screenshot";

/// User-editable fields of a context task; provenance and completion data stay untouched.
pub struct ContextTaskEdit {
    pub task: String,
    pub due_hint: Option<String>,
    pub owner: String,
    pub project_tag: Option<String>,
}

/// Writes an accepted task into the memory index, replacing its previous entry.
fn index_context_task_in_conn(conn: &Connection, task: &ContextTask) {
    let body = format!(
        "Aufgabe: {}\nZuständig: {}\nQuelle: {} ({})\nEvidenz: {}",
        task.task, task.owner, task.source_app, task.source_window_title, task.evidence_quote
    );
    let _ = index_memory_document_in_conn(
        conn,
        &format!("context_task:{}", task.id),
        "context_task",
        &format!("Aufgabe · {}", task.source_app),
        &body,
        &task.task,
        task.updated_at,
        task.project_tag.as_deref(),
        &serde_json::json!({
            "task_id": task.id,
            "source_kind": task.source_kind,
            "source_app": task.source_app,
            "confidence": task.confidence,
        }),
    );
}

impl StorageEngine {
    pub fn upsert_context_task(&self, task: &ContextTask, embedding: &[f32]) -> Result<()> {
        let mut normalized_emb = embedding.to_vec();
        if normalized_emb.len() != EMBEDDING_DIM {
            normalized_emb = embed_text_local_256(&task.task);
        } else {
            l2_normalize(&mut normalized_emb);
        }
        let emb_blob = encode_f32_vec(&normalized_emb);
        let notified_str = task.notified_at.map(|dt| dt.to_rfc3339());
        let created_str = task.created_at.to_rfc3339();
        let updated_str = task.updated_at.to_rfc3339();
        let expires_str = task.expires_at.map(|dt| dt.to_rfc3339());
        let completed_str = task.completed_at.map(|dt| dt.to_rfc3339());

        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO context_tasks (
                id, task, owner, requester, due_hint, project_tag, status, confidence,
                direction, extraction_mode, rationale, evidence_quote, source_kind, source_app,
                source_window_title, source_url, source_snapshot_id, source_episode_id,
                fingerprint_hash, embedding_blob, notified_at, created_at, updated_at, expires_at,
                completed_at, completion_source, completion_evidence, completion_app
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18,
                ?19, ?20, ?21, ?22, ?23, ?24,
                ?25, ?26, ?27, ?28
             )
             ON CONFLICT(id) DO UPDATE SET
                task = excluded.task,
                owner = excluded.owner,
                requester = excluded.requester,
                due_hint = excluded.due_hint,
                project_tag = excluded.project_tag,
                status = excluded.status,
                confidence = excluded.confidence,
                direction = excluded.direction,
                extraction_mode = excluded.extraction_mode,
                rationale = excluded.rationale,
                evidence_quote = excluded.evidence_quote,
                source_kind = excluded.source_kind,
                source_app = excluded.source_app,
                source_window_title = excluded.source_window_title,
                source_url = excluded.source_url,
                source_snapshot_id = excluded.source_snapshot_id,
                source_episode_id = excluded.source_episode_id,
                fingerprint_hash = excluded.fingerprint_hash,
                embedding_blob = excluded.embedding_blob,
                notified_at = COALESCE(excluded.notified_at, context_tasks.notified_at),
                updated_at = excluded.updated_at,
                expires_at = excluded.expires_at,
                completed_at = excluded.completed_at,
                completion_source = excluded.completion_source,
                completion_evidence = excluded.completion_evidence,
                completion_app = excluded.completion_app",
            params![
                task.id,
                task.task,
                task.owner,
                task.requester,
                task.due_hint,
                task.project_tag,
                task.status,
                task.confidence,
                task.direction,
                task.extraction_mode,
                task.rationale,
                task.evidence_quote,
                task.source_kind,
                task.source_app,
                task.source_window_title,
                task.source_url,
                task.source_snapshot_id,
                task.source_episode_id,
                task.fingerprint_hash,
                emb_blob,
                notified_str,
                created_str,
                updated_str,
                expires_str,
                completed_str,
                task.completion_source,
                task.completion_evidence,
                task.completion_app,
            ],
        )?;

        if task.status == "accepted" {
            index_context_task_in_conn(&conn, task);
        } else if task.status == "dismissed" {
            let _ = delete_memory_docs_in_conn(&conn, &[format!("context_task:{}", task.id)]);
        }
        Ok(())
    }

    pub fn list_context_tasks(
        &self,
        status_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ContextTask>> {
        let now_str = Utc::now().to_rfc3339();
        let limit_i = limit.clamp(1, 200) as i64;
        let conn = self.conn.lock();

        if let Some(status) = status_filter
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
        {
            let sql = format!(
                "SELECT {CONTEXT_TASK_COLUMNS}
                 FROM context_tasks
                 WHERE status = ?1
                   AND NOT (status = 'suggested' AND expires_at IS NOT NULL AND expires_at < ?2)
                 ORDER BY created_at DESC
                 LIMIT ?3"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![status, now_str, limit_i], row_to_context_task)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        } else {
            let sql = format!(
                "SELECT {CONTEXT_TASK_COLUMNS}
                 FROM context_tasks
                 WHERE status != 'dismissed'
                   AND NOT (status = 'suggested' AND expires_at IS NOT NULL AND expires_at < ?1)
                 ORDER BY CASE status
                    WHEN 'suggested' THEN 0
                    WHEN 'accepted' THEN 1
                    ELSE 2
                 END ASC,
                 created_at DESC
                 LIMIT ?2"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![now_str, limit_i], row_to_context_task)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        }
    }

    /// The task list of the app: every accepted task, and the newest `limit` suggestions and
    /// completed tasks each.
    pub fn list_context_tasks_overview(&self, limit: usize) -> Result<Vec<ContextTask>> {
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        let sql = format!(
            "SELECT {CONTEXT_TASK_COLUMNS}
             FROM context_tasks
             WHERE status = 'accepted'
                OR id IN (
                    SELECT id FROM context_tasks
                    WHERE status = 'suggested' AND (expires_at IS NULL OR expires_at >= ?1)
                    ORDER BY created_at DESC LIMIT ?2)
                OR id IN (
                    SELECT id FROM context_tasks
                    WHERE status = 'completed'
                    ORDER BY COALESCE(completed_at, updated_at) DESC LIMIT ?2)
             ORDER BY CASE status
                WHEN 'suggested' THEN 0
                WHEN 'accepted' THEN 1
                ELSE 2
             END ASC,
             created_at DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![now_str, limit as i64], row_to_context_task)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn list_unnotified_context_tasks(
        &self,
        min_confidence: f32,
        limit: usize,
    ) -> Result<Vec<ContextTask>> {
        let now_str = Utc::now().to_rfc3339();
        let limit_i = limit.clamp(1, 50) as i64;
        let conn = self.conn.lock();
        let sql = format!(
            "SELECT {CONTEXT_TASK_COLUMNS}
             FROM context_tasks
             WHERE status IN ('suggested', 'accepted')
               AND notified_at IS NULL
               AND confidence >= ?1
               AND NOT (status = 'suggested' AND expires_at IS NOT NULL AND expires_at < ?2)
             ORDER BY confidence DESC, created_at DESC
             LIMIT ?3"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                params![min_confidence, now_str, limit_i],
                row_to_context_task,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn mark_context_tasks_notified(&self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("UPDATE context_tasks SET notified_at = ?2 WHERE id = ?1")?;
        for id in ids {
            let _ = stmt.execute(params![id, now_str]);
        }
        Ok(())
    }

    pub fn update_context_task_status(
        &self,
        task_id: &str,
        status: &str,
    ) -> Result<Option<ContextTask>> {
        let normalized = status.trim().to_lowercase();
        if !matches!(
            normalized.as_str(),
            "suggested" | "accepted" | "completed" | "dismissed"
        ) {
            bail!("Ungültiger Aufgaben-Status: {status}");
        }
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let new_expires = if normalized == "suggested" {
            Some((now + Duration::days(7)).to_rfc3339())
        } else {
            None
        };

        let conn = self.conn.lock();
        let changed = match normalized.as_str() {
            "completed" => conn.execute(
                "UPDATE context_tasks
                 SET status = ?2,
                     updated_at = ?3,
                     expires_at = ?4,
                     completed_at = COALESCE(completed_at, ?3),
                     completion_source = COALESCE(completion_source, 'manual')
                 WHERE id = ?1",
                params![task_id, normalized, now_str, new_expires],
            )?,
            "accepted" | "suggested" => conn.execute(
                "UPDATE context_tasks
                 SET status = ?2,
                     updated_at = ?3,
                     expires_at = ?4,
                     completed_at = NULL,
                     completion_source = NULL,
                     completion_evidence = NULL,
                     completion_app = NULL
                 WHERE id = ?1",
                params![task_id, normalized, now_str, new_expires],
            )?,
            _ => conn.execute(
                "UPDATE context_tasks
                 SET status = ?2, updated_at = ?3, expires_at = ?4
                 WHERE id = ?1",
                params![task_id, normalized, now_str, new_expires],
            )?,
        };
        if changed == 0 {
            return Ok(None);
        }

        let sql = format!("SELECT {CONTEXT_TASK_COLUMNS} FROM context_tasks WHERE id = ?1");
        let task_opt = conn
            .prepare(&sql)?
            .query_row(params![task_id], row_to_context_task)
            .optional()?;

        if let Some(ref task) = task_opt {
            if task.status == "accepted" {
                index_context_task_in_conn(&conn, task);
            } else if task.status == "dismissed" || task.status == "completed" {
                let _ = delete_memory_docs_in_conn(&conn, &[format!("context_task:{}", task.id)]);
            }
        }
        Ok(task_opt)
    }

    pub fn get_context_task(&self, task_id: &str) -> Result<Option<ContextTask>> {
        let conn = self.conn.lock();
        let sql = format!("SELECT {CONTEXT_TASK_COLUMNS} FROM context_tasks WHERE id = ?1");
        let task = conn
            .prepare(&sql)?
            .query_row(params![task_id], row_to_context_task)
            .optional()?;
        Ok(task)
    }

    /// Applies a user edit. Returns `None` if no task has this id.
    pub fn edit_context_task(
        &self,
        task_id: &str,
        edit: &ContextTaskEdit,
    ) -> Result<Option<ContextTask>> {
        let emb_blob = encode_f32_vec(&embed_text_local_256(&edit.task));
        let conn = self.conn.lock();
        let changed = conn.execute(
            "UPDATE context_tasks
             SET task = ?2, due_hint = ?3, owner = ?4, project_tag = ?5,
                 embedding_blob = ?6, updated_at = ?7
             WHERE id = ?1",
            params![
                task_id,
                edit.task,
                edit.due_hint,
                edit.owner,
                edit.project_tag,
                emb_blob,
                Utc::now().to_rfc3339(),
            ],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        let sql = format!("SELECT {CONTEXT_TASK_COLUMNS} FROM context_tasks WHERE id = ?1");
        let task = conn
            .prepare(&sql)?
            .query_row(params![task_id], row_to_context_task)?;
        if task.status == "accepted" {
            index_context_task_in_conn(&conn, &task);
        }
        Ok(Some(task))
    }

    /// Automatically marks an open (`accepted`) context task as completed with verbatim provenance.
    pub fn auto_complete_context_task(
        &self,
        task_id: &str,
        evidence_quote: &str,
        source_app: &str,
    ) -> Result<Option<ContextTask>> {
        let now_str = Utc::now().to_rfc3339();
        let evidence: String = evidence_quote.trim().chars().take(400).collect();
        let app: String = source_app.trim().chars().take(120).collect();
        let conn = self.conn.lock();
        let changed = conn.execute(
            "UPDATE context_tasks
             SET status = 'completed',
                 updated_at = ?2,
                 expires_at = NULL,
                 completed_at = ?2,
                 completion_source = 'context_auto',
                 completion_evidence = ?3,
                 completion_app = ?4
             WHERE id = ?1 AND status = 'accepted'",
            params![task_id, now_str, evidence, app],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        let sql = format!("SELECT {CONTEXT_TASK_COLUMNS} FROM context_tasks WHERE id = ?1");
        let task_opt = conn
            .prepare(&sql)?
            .query_row(params![task_id], row_to_context_task)
            .optional()?;
        if task_opt.is_some() {
            let _ = delete_memory_docs_in_conn(&conn, &[format!("context_task:{task_id}")]);
        }
        Ok(task_opt)
    }

    pub fn delete_context_task(&self, task_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let deleted = conn.execute("DELETE FROM context_tasks WHERE id = ?1", params![task_id])?;
        if deleted > 0 {
            let _ = delete_memory_docs_in_conn(&conn, &[format!("context_task:{task_id}")]);
        }
        Ok(deleted > 0)
    }

    /// Stores a privacy-scrubbed screenshot data URL on an existing context task.
    /// Rejects non-raster data URIs so only safe local raster images are persisted.
    pub fn set_context_task_screenshot(&self, task_id: &str, image_data_url: &str) -> Result<bool> {
        let trimmed = image_data_url.trim();
        let allowed = trimmed.starts_with("data:image/jpeg;base64,")
            || trimmed.starts_with("data:image/png;base64,")
            || trimmed.starts_with("data:image/webp;base64,");
        if !allowed || trimmed.len() > 4 * 1024 * 1024 {
            return Ok(false);
        }
        let conn = self.conn.lock();
        let updated = conn.execute(
            "UPDATE context_tasks SET screenshot_data_url = ?1 WHERE id = ?2",
            params![trimmed, task_id],
        )?;
        Ok(updated > 0)
    }

    /// Lazily fetches the stored screenshot data URL for a single context task.
    pub fn get_context_task_screenshot(&self, task_id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock();
        let data_url = conn
            .prepare_cached("SELECT screenshot_data_url FROM context_tasks WHERE id = ?1")?
            .query_row(params![task_id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
            .filter(|s| !s.trim().is_empty());
        Ok(data_url)
    }

    /// Checks whether a newly derived task duplicates an existing context task or matches a
    /// recently dismissed suggestion (last 14 days), returning `(matched_id, matched_status, similarity)`.
    pub fn find_duplicate_or_dismissed_context_task(
        &self,
        fingerprint_hash: &str,
        embedding: &[f32],
        active_sim_threshold: f32,
        dismissed_sim_threshold: f32,
    ) -> Result<Option<(String, String, f32)>> {
        let dismissed_cutoff = (Utc::now() - Duration::days(14)).to_rfc3339();
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();

        let exact: Option<(String, String)> = conn
            .prepare_cached(
                "SELECT id, status FROM context_tasks
                 WHERE fingerprint_hash = ?1
                   AND NOT (status = 'dismissed' AND updated_at < ?2)
                   AND NOT (status = 'suggested' AND expires_at IS NOT NULL AND expires_at < ?3)
                 LIMIT 1",
            )?
            .query_row(params![fingerprint_hash, dismissed_cutoff, now_str], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        if let Some((id, status)) = exact {
            return Ok(Some((id, status, 1.0)));
        }

        let mut stmt = conn.prepare(
            "SELECT id, status, embedding_blob FROM context_tasks
             WHERE NOT (status = 'dismissed' AND updated_at < ?1)
               AND NOT (status = 'suggested' AND expires_at IS NOT NULL AND expires_at < ?2)
             ORDER BY updated_at DESC
             LIMIT 150",
        )?;
        let rows = stmt.query_map(params![dismissed_cutoff, now_str], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        for row in rows {
            let (id, status, blob) = row?;
            let existing_vec = decode_f32_vec(&blob);
            let sim = cosine_similarity(embedding, &existing_vec);
            let threshold = if status == "dismissed" {
                dismissed_sim_threshold
            } else {
                active_sim_threshold
            };
            if sim >= threshold {
                return Ok(Some((id, status, sim)));
            }
        }
        Ok(None)
    }

    pub fn purge_expired_context_tasks(&self) -> Result<usize> {
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        let count = conn.execute(
            "DELETE FROM context_tasks
             WHERE status = 'suggested' AND expires_at IS NOT NULL AND expires_at < ?1",
            params![now_str],
        )?;
        Ok(count)
    }
}
