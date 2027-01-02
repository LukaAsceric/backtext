//! Trash for meetings and contacts. A deleted item leaves its regular tables completely and is
//! kept as one JSON payload, so search, chat, MCP and sync can never see it.
use crate::search::{delete_memory_docs_in_conn, index_memory_document_precomputed_in_conn};
use crate::{parse_dt, StorageEngine};
use anyhow::{Context, Result};
use backtext_core::TrashItem;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::{Duration, Utc};
use rusqlite::{params, types::Value as SqlValue, types::ValueRef, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

pub const TRASH_RETENTION_DAYS: i64 = 30;

/// Every table that holds rows of one meeting, with the condition that selects them.
const MEETING_TABLES: &[(&str, &str)] = &[
    ("meetings", "id = ?1"),
    ("transcript_segments", "meeting_id = ?1"),
    ("screenshare_frames", "meeting_id = ?1"),
    ("meeting_participants", "meeting_id = ?1"),
    ("meeting_folder_links", "meeting_id = ?1"),
    ("meeting_note_revisions", "meeting_id = ?1"),
    ("speaker_merge_history", "meeting_id = ?1"),
    (
        "chat_messages",
        "meeting_id = ?1 OR thread_id = 'meeting:' || ?1",
    ),
    ("kv_settings", "key = 'cheat_sheet:' || ?1"),
];

fn read_rows(conn: &Connection, table: &str, filter: &str, id: &str) -> Result<Vec<Value>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table} WHERE {filter}"))?;
    let columns: Vec<String> = stmt.column_names().iter().map(|c| c.to_string()).collect();
    let mut rows = stmt.query(params![id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let mut obj = Map::new();
        for (i, column) in columns.iter().enumerate() {
            let value = match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(t) => json!(std::str::from_utf8(t)?),
                ValueRef::Blob(b) => json!({ "blob": B64.encode(b) }),
            };
            obj.insert(column.clone(), value);
        }
        out.push(Value::Object(obj));
    }
    Ok(out)
}

fn to_sql(value: &Value) -> Result<SqlValue> {
    Ok(match value {
        Value::Null => SqlValue::Null,
        Value::Number(n) => match n.as_i64() {
            Some(i) => SqlValue::Integer(i),
            None => SqlValue::Real(n.as_f64().context("Invalid number in trash payload")?),
        },
        Value::String(s) => SqlValue::Text(s.clone()),
        Value::Object(o) => SqlValue::Blob(
            B64.decode(
                o.get("blob")
                    .and_then(Value::as_str)
                    .context("Invalid blob")?,
            )?,
        ),
        _ => anyhow::bail!("Unexpected value in trash payload"),
    })
}

/// Columns are written by name, so payloads stay restorable after later `ADD COLUMN` migrations.
/// `table` and the column names come from our own schema, never from user input.
fn insert_rows(conn: &Connection, table: &str, rows: &[Value]) -> Result<()> {
    for row in rows {
        let obj = row.as_object().context("Invalid row in trash payload")?;
        let columns = obj.keys().cloned().collect::<Vec<_>>().join(", ");
        let marks = vec!["?"; obj.len()].join(", ");
        let values = obj.values().map(to_sql).collect::<Result<Vec<_>>>()?;
        conn.execute(
            &format!("INSERT OR REPLACE INTO {table} ({columns}) VALUES ({marks})"),
            rusqlite::params_from_iter(values),
        )?;
    }
    Ok(())
}

fn rows<'a>(payload: &'a Value, key: &str) -> &'a [Value] {
    payload[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn meeting_doc_ids(conn: &Connection, meeting_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT 'transcript:' || id FROM transcript_segments WHERE meeting_id = ?1
         UNION ALL SELECT 'screenshare:' || id FROM screenshare_frames WHERE meeting_id = ?1
         UNION ALL SELECT 'meeting:' || ?1",
    )?;
    let ids = stmt
        .query_map(params![meeting_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

pub(crate) fn delete_meeting_rows(conn: &Connection, meeting_id: &str) -> Result<bool> {
    delete_memory_docs_in_conn(conn, &meeting_doc_ids(conn, meeting_id)?)?;
    let mut deleted = false;
    for (table, filter) in MEETING_TABLES {
        let n = conn.execute(
            &format!("DELETE FROM {table} WHERE {filter}"),
            params![meeting_id],
        )?;
        deleted |= *table == "meetings" && n > 0;
    }
    Ok(deleted)
}

pub(crate) fn delete_person_rows(conn: &Connection, person_id: &str) -> Result<bool> {
    for table in ["meeting_participants", "transcript_segments"] {
        conn.execute(
            &format!("UPDATE {table} SET person_id = NULL WHERE person_id = ?1"),
            params![person_id],
        )?;
    }
    Ok(conn.execute("DELETE FROM persons WHERE id = ?1", params![person_id])? > 0)
}

fn insert_trash_item(
    conn: &Connection,
    kind: &str,
    item_id: &str,
    title: &str,
    payload: &Value,
) -> Result<TrashItem> {
    let item = TrashItem {
        id: uuid::Uuid::new_v4().to_string(),
        kind: kind.to_string(),
        item_id: item_id.to_string(),
        title: title.to_string(),
        deleted_at: Utc::now(),
        expires_at: Utc::now() + Duration::days(TRASH_RETENTION_DAYS),
    };
    conn.execute(
        "INSERT INTO trash_items (id, kind, item_id, title, payload_json, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            item.id,
            item.kind,
            item.item_id,
            item.title,
            payload.to_string(),
            item.deleted_at.to_rfc3339()
        ],
    )?;
    Ok(item)
}

fn restore_meeting(conn: &Connection, meeting_id: &str, payload: &Value) -> Result<()> {
    // The calendar sync may have created a fresh, empty entry for the same event meanwhile
    if let Some(event_id) = rows(payload, "meetings")
        .first()
        .and_then(|m| m["calendar_event_id"].as_str())
    {
        let placeholders: Vec<String> = conn
            .prepare(
                "SELECT id FROM meetings
                 WHERE calendar_event_id = ?1 AND id != ?2 AND status = 'scheduled'
                   AND raw_user_notes = ''",
            )?
            .query_map(params![event_id, meeting_id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in placeholders {
            delete_meeting_rows(conn, &id)?;
        }
    }
    for (table, _) in MEETING_TABLES {
        insert_rows(conn, table, rows(payload, table))?;
    }
    // Contacts and folders can have been deleted in the meantime
    for table in ["meeting_participants", "transcript_segments"] {
        conn.execute(
            &format!(
                "UPDATE {table} SET person_id = NULL WHERE meeting_id = ?1
                 AND person_id NOT IN (SELECT id FROM persons)"
            ),
            params![meeting_id],
        )?;
    }
    conn.execute(
        "DELETE FROM meeting_folder_links WHERE meeting_id = ?1
         AND folder_id NOT IN (SELECT id FROM meeting_folders)",
        params![meeting_id],
    )?;
    // Deleting a running recording stops it, so it comes back as a finished meeting
    conn.execute(
        "UPDATE meetings SET status = 'completed', ended_at = COALESCE(ended_at, ?2)
         WHERE id = ?1 AND status = 'live'",
        params![meeting_id, Utc::now().to_rfc3339()],
    )?;
    for doc in rows(payload, "memory_docs") {
        let text = |key: &str| doc[key].as_str().unwrap_or_default();
        let SqlValue::Blob(embedding) = to_sql(&doc["embedding_blob"])? else {
            anyhow::bail!("Invalid embedding in trash payload");
        };
        index_memory_document_precomputed_in_conn(
            conn,
            text("doc_id"),
            text("source_kind"),
            text("title"),
            text("body"),
            text("snippet"),
            parse_dt(text("timestamp")),
            doc["project_tag"].as_str(),
            text("metadata_json"),
            &embedding,
        )?;
    }
    Ok(())
}

fn restore_person(conn: &Connection, person_id: &str, payload: &Value) -> Result<()> {
    insert_rows(conn, "persons", rows(payload, "persons"))?;
    // Re-link only what nobody assigned to someone else in the meantime
    for link in rows(payload, "participants") {
        conn.execute(
            "UPDATE meeting_participants SET person_id = ?1
             WHERE meeting_id = ?2 AND speaker_label = ?3 AND person_id IS NULL",
            params![
                person_id,
                link["meeting_id"].as_str(),
                link["speaker_label"].as_str()
            ],
        )?;
    }
    for segment in rows(payload, "segments") {
        conn.execute(
            "UPDATE transcript_segments SET person_id = ?1 WHERE id = ?2 AND person_id IS NULL",
            params![person_id, segment["id"].as_str()],
        )?;
    }
    Ok(())
}

impl StorageEngine {
    /// Moves a meeting with everything that belongs to it into the trash.
    pub fn trash_meeting(&self, meeting_id: &str) -> Result<Option<TrashItem>> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let mut payload = Map::new();
        for (table, filter) in MEETING_TABLES {
            payload.insert(
                table.to_string(),
                Value::Array(read_rows(&tx, table, filter, meeting_id)?),
            );
        }
        let Some(title) = payload["meetings"][0]["title"].as_str().map(str::to_string) else {
            return Ok(None);
        };
        let mut docs = Vec::new();
        for doc_id in meeting_doc_ids(&tx, meeting_id)? {
            let Some(mut doc) = read_rows(&tx, "memory_vectors", "doc_id = ?1", &doc_id)?.pop()
            else {
                continue;
            };
            let body: Option<String> = match doc["fts_rowid"].as_i64() {
                Some(rowid) => tx
                    .query_row(
                        "SELECT body FROM memory_fts WHERE rowid = ?1",
                        params![rowid],
                        |r| r.get(0),
                    )
                    .optional()?,
                None => tx
                    .query_row(
                        "SELECT body FROM memory_fts WHERE doc_id = ?1",
                        params![doc_id],
                        |r| r.get(0),
                    )
                    .optional()?,
            };
            doc["body"] = json!(body.unwrap_or_default());
            docs.push(doc);
        }
        payload.insert("memory_docs".into(), Value::Array(docs));
        let item = insert_trash_item(&tx, "meeting", meeting_id, &title, &Value::Object(payload))?;
        delete_meeting_rows(&tx, meeting_id)?;
        tx.commit()?;
        Ok(Some(item))
    }

    /// Moves a contact including its voice profile into the trash.
    pub fn trash_person(&self, person_id: &str) -> Result<Option<TrashItem>> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let persons = read_rows(&tx, "persons", "id = ?1", person_id)?;
        let Some(name) = persons
            .first()
            .and_then(|p| p["full_name"].as_str())
            .map(str::to_string)
        else {
            return Ok(None);
        };
        let ids = |table: &str, columns: &str| {
            read_rows(
                &tx,
                &format!("(SELECT {columns}, person_id FROM {table})"),
                "person_id = ?1",
                person_id,
            )
        };
        let payload = json!({
            "persons": persons,
            "participants": ids("meeting_participants", "meeting_id, speaker_label")?,
            "segments": ids("transcript_segments", "id")?,
        });
        let item = insert_trash_item(&tx, "person", person_id, &name, &payload)?;
        delete_person_rows(&tx, person_id)?;
        tx.commit()?;
        Ok(Some(item))
    }

    pub fn list_trash(&self) -> Result<Vec<TrashItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, kind, item_id, title, deleted_at FROM trash_items ORDER BY deleted_at DESC",
        )?;
        let items = stmt
            .query_map([], |r| {
                let deleted_at = parse_dt(&r.get::<_, String>(4)?);
                Ok(TrashItem {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    item_id: r.get(2)?,
                    title: r.get(3)?,
                    deleted_at,
                    expires_at: deleted_at + Duration::days(TRASH_RETENTION_DAYS),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(items)
    }

    /// Puts an item back exactly as it was. Returns `false` when it is no longer in the trash.
    pub fn restore_trash_item(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let found: Option<(String, String, String)> = tx
            .query_row(
                "SELECT kind, item_id, payload_json FROM trash_items WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((kind, item_id, payload)) = found else {
            return Ok(false);
        };
        let payload: Value = serde_json::from_str(&payload)?;
        match kind.as_str() {
            "meeting" => restore_meeting(&tx, &item_id, &payload)?,
            "person" => restore_person(&tx, &item_id, &payload)?,
            other => anyhow::bail!("Unknown trash item kind {other}"),
        }
        tx.execute("DELETE FROM trash_items WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(true)
    }

    /// Deletes one item (`Some(id)`) or the whole trash for good. Returns what was removed.
    pub fn delete_trash(&self, id: Option<&str>) -> Result<Vec<TrashItem>> {
        let removed: Vec<TrashItem> = self
            .list_trash()?
            .into_iter()
            .filter(|item| id.is_none_or(|id| id == item.id))
            .collect();
        self.delete_trash_rows(&removed)?;
        Ok(removed)
    }

    /// Deletes items whose restore period is over. Returns what was removed.
    pub fn purge_expired_trash(&self) -> Result<Vec<TrashItem>> {
        let now = Utc::now();
        let expired: Vec<TrashItem> = self
            .list_trash()?
            .into_iter()
            .filter(|item| item.expires_at <= now)
            .collect();
        self.delete_trash_rows(&expired)?;
        Ok(expired)
    }

    fn delete_trash_rows(&self, items: &[TrashItem]) -> Result<()> {
        let conn = self.conn.lock();
        for item in items {
            conn.execute("DELETE FROM trash_items WHERE id = ?1", params![item.id])?;
        }
        Ok(())
    }
}
