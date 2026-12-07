pub mod granola_import;
pub mod secrets;
pub mod seed;

use anyhow::{Context, Result};
use backtext_core::*;
use chrono::{DateTime, Duration, Utc};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use secrets::SecretVault;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SCHEMA_SQL: &str = include_str!("../migrations/0001_initial_schema.sql");
const SQLITE_PLAINTEXT_HEADER: &[u8; 16] = b"SQLite format 3\0";

#[derive(Clone)]
pub struct StorageEngine {
    db_path: PathBuf,
    conn: Arc<Mutex<Connection>>,
    secrets: SecretVault,
    db_encrypted: bool,
}

fn encode_f32_vec(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for val in vec {
        bytes.extend_from_slice(&val.to_le_bytes());
    }
    bytes
}

fn decode_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|err| {
            eprintln!("backtext-storage: invalid timestamp '{s}': {err}");
            DateTime::<Utc>::UNIX_EPOCH
        })
}

fn sanitize_fts_query(raw: &str) -> String {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|t| t.len() >= 2 && t.chars().any(|c| c.is_alphanumeric()))
        .take(12)
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();
    tokens.join(" OR ")
}

fn append_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Extracts a clean lowercase hostname (without scheme, path, port, wildcards, or `www.`) from a URL or domain pattern.
pub fn normalize_domain_from_url(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(idx) = s.find("://") {
        s = s[idx + 3..].to_string();
    }
    if let Some(idx) = s.find(['/', '?', '#']) {
        s.truncate(idx);
    }
    if let Some(idx) = s.find(':') {
        s.truncate(idx);
    }
    let cleaned = s.trim_matches(|c: char| c == '*' || c == '.' || c.is_whitespace());
    let cleaned = cleaned.strip_prefix("www.").unwrap_or(cleaned);
    if cleaned.len() < 3 || !cleaned.contains('.') || cleaned.contains(' ') {
        return None;
    }
    Some(cleaned.to_string())
}

fn file_is_plaintext_sqlite(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 16];
    matches!(f.read_exact(&mut header), Ok(())) && &header == SQLITE_PLAINTEXT_HEADER
}

fn migrate_plaintext_to_sqlcipher(db_path: &Path, key_hex: &str) -> Result<()> {
    let migrating_path = append_path_suffix(db_path, ".enc.migrating");
    let _ = std::fs::remove_file(&migrating_path);

    let export_res = (|| -> Result<()> {
        let plain_conn = Connection::open(db_path)?;
        let _ = plain_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let attach_sql = format!(
            "ATTACH DATABASE '{}' AS encrypted KEY \"x'{key_hex}'\";
             SELECT sqlcipher_export('encrypted');
             DETACH DATABASE encrypted;",
            migrating_path.display().to_string().replace('\'', "''")
        );
        plain_conn.execute_batch(&attach_sql)?;
        drop(plain_conn);

        // Verify the newly encrypted export opens cleanly with the master key before replacing db_path
        let verify_conn = Connection::open(&migrating_path)?;
        verify_conn.execute_batch(&format!("PRAGMA key = \"x'{key_hex}'\";"))?;
        let _: i64 = verify_conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
        Ok(())
    })();

    if let Err(err) = export_res {
        let _ = std::fs::remove_file(&migrating_path);
        return Err(err);
    }

    // Replace plaintext DB first; clean up leftover WAL/SHM only after rename succeeds
    std::fs::rename(&migrating_path, db_path)?;
    let _ = std::fs::remove_file(append_path_suffix(db_path, "-wal"));
    let _ = std::fs::remove_file(append_path_suffix(db_path, "-shm"));
    Ok(())
}

/// One-time fast backfill that maps legacy `memory_fts` rows (where `doc_id` is UNINDEXED)
/// to their B-tree-indexed `rowid` in `memory_vectors.fts_rowid` in a single scan & transaction.
fn backfill_memory_fts_rowids(conn: &Connection) -> Result<()> {
    let needs_backfill: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_vectors WHERE fts_rowid IS NULL LIMIT 1)",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        != 0;
    if !needs_backfill {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    {
        let mut sel = tx.prepare("SELECT rowid, doc_id FROM memory_fts")?;
        let pairs: Vec<(i64, String)> = sel
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(|r| r.ok())
            .collect();
        let mut upd = tx.prepare_cached("UPDATE memory_vectors SET fts_rowid = ?1 WHERE doc_id = ?2")?;
        for (rowid, doc_id) in pairs {
            let _ = upd.execute(params![rowid, doc_id]);
        }
    }
    tx.commit()?;
    Ok(())
}

fn exec_idempotent_alter(conn: &Connection, sql: &str) -> Result<()> {
    match conn.execute(sql, []) {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::SqliteFailure(_, Some(ref msg)))
            if msg.to_ascii_lowercase().contains("duplicate column name") =>
        {
            Ok(())
        }
        Err(err) => Err(err.into()),
    }
}

fn apply_schema_migrations(conn: &Connection) -> Result<()> {
    for sql in [
        "ALTER TABLE user_profile ADD COLUMN meeting_content_width TEXT NOT NULL DEFAULT 'standard'",
        "ALTER TABLE meeting_participants ADD COLUMN voiceprint_blob BLOB",
        "ALTER TABLE user_profile ADD COLUMN self_voiceprint_model TEXT NOT NULL DEFAULT 'dsp_v1'",
        "ALTER TABLE persons ADD COLUMN voiceprint_model TEXT NOT NULL DEFAULT 'dsp_v1'",
        "ALTER TABLE meeting_participants ADD COLUMN voiceprint_model TEXT NOT NULL DEFAULT 'dsp_v1'",
        "ALTER TABLE memory_vectors ADD COLUMN fts_rowid INTEGER",
    ] {
        exec_idempotent_alter(conn, sql)?;
    }

    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_chat_meeting ON chat_messages(meeting_id);
         CREATE INDEX IF NOT EXISTS idx_meetings_started ON meetings(started_at DESC);
         CREATE INDEX IF NOT EXISTS idx_meetings_status ON meetings(status, started_at DESC);
         CREATE INDEX IF NOT EXISTS idx_meetings_calendar ON meetings(calendar_event_id);
         CREATE INDEX IF NOT EXISTS idx_participants_person ON meeting_participants(person_id);
         CREATE INDEX IF NOT EXISTS idx_transcript_speaker ON transcript_segments(meeting_id, speaker_label);
         CREATE INDEX IF NOT EXISTS idx_persons_name ON persons(full_name COLLATE NOCASE);
         CREATE INDEX IF NOT EXISTS idx_memory_vectors_source_ts ON memory_vectors(source_kind, timestamp DESC);
         CREATE INDEX IF NOT EXISTS idx_memory_vectors_project_ts ON memory_vectors(project_tag, timestamp DESC);
         CREATE INDEX IF NOT EXISTS idx_clipboard_hash ON clipboard_items(content_hash);",
    )?;
    backfill_memory_fts_rowids(conn)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn index_memory_document_precomputed_in_conn(
    conn: &Connection,
    doc_id: &str,
    source_kind: &str,
    title: &str,
    body: &str,
    snippet: &str,
    timestamp: DateTime<Utc>,
    project_tag: Option<&str>,
    meta_str: &str,
    emb_blob: &[u8],
) -> Result<()> {
    let ts_str = timestamp.to_rfc3339();
    let proj = project_tag.unwrap_or("");

    // O(log N) lookup by primary key `doc_id` instead of scanning UNINDEXED FTS5 `doc_id`!
    let existing: Option<Option<i64>> = conn
        .prepare_cached("SELECT fts_rowid FROM memory_vectors WHERE doc_id = ?1")?
        .query_row(params![doc_id], |r| r.get::<_, Option<i64>>(0))
        .optional()?;

    match existing {
        Some(Some(old_rowid)) => {
            conn.prepare_cached("DELETE FROM memory_fts WHERE rowid = ?1")?
                .execute(params![old_rowid])?;
        }
        Some(None) => {
            // Legacy row created before fts_rowid tracking
            conn.prepare_cached("DELETE FROM memory_fts WHERE doc_id = ?1")?
                .execute(params![doc_id])?;
        }
        None => {
            // Brand new document — zero FTS5 delete needed!
        }
    }

    conn.prepare_cached(
        "INSERT INTO memory_fts (doc_id, source_kind, title, body, project_tag)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![doc_id, source_kind, title, body, proj])?;
    let new_fts_rowid = conn.last_insert_rowid();

    conn.prepare_cached(
        "INSERT INTO memory_vectors (doc_id, source_kind, title, snippet, timestamp, project_tag, metadata_json, embedding_blob, fts_rowid)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(doc_id) DO UPDATE SET
            source_kind = excluded.source_kind,
            title = excluded.title,
            snippet = excluded.snippet,
            timestamp = excluded.timestamp,
            project_tag = excluded.project_tag,
            metadata_json = excluded.metadata_json,
            embedding_blob = excluded.embedding_blob,
            fts_rowid = excluded.fts_rowid",
    )?
    .execute(params![
        doc_id,
        source_kind,
        title,
        snippet,
        ts_str,
        project_tag,
        meta_str,
        emb_blob,
        new_fts_rowid
    ])?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn index_memory_document_in_conn(
    conn: &Connection,
    doc_id: &str,
    source_kind: &str,
    title: &str,
    body: &str,
    snippet: &str,
    timestamp: DateTime<Utc>,
    project_tag: Option<&str>,
    metadata: &serde_json::Value,
) -> Result<()> {
    let combined = format!("{title}\n{body}");
    let embedding = embed_text_local_256(&combined);
    let emb_blob = encode_f32_vec(&embedding);
    let meta_str = serde_json::to_string(metadata)?;
    index_memory_document_precomputed_in_conn(
        conn,
        doc_id,
        source_kind,
        title,
        body,
        snippet,
        timestamp,
        project_tag,
        &meta_str,
        &emb_blob,
    )
}

struct PrecomputedTranscriptDoc {
    doc_id: String,
    title: String,
    snippet: String,
    meta_str: String,
    emb_blob: Vec<u8>,
}

fn prepare_transcript_index_batch(
    segments: &[TranscriptSegment],
) -> Result<Vec<Option<PrecomputedTranscriptDoc>>> {
    let mut out = Vec::with_capacity(segments.len());
    for seg in segments {
        if seg.text.trim().is_empty() {
            out.push(None);
            continue;
        }
        let title = format!("{} (Meeting-Zitat)", seg.speaker_name);
        let snippet = format!("{}: {}", seg.speaker_name, seg.text);
        let combined = format!("{title}\n{}", seg.text);
        let embedding = embed_text_local_256(&combined);
        let emb_blob = encode_f32_vec(&embedding);
        let meta_str = serde_json::to_string(&serde_json::json!({
            "meeting_id": seg.meeting_id,
            "speaker": seg.speaker_name,
            "start_ms": seg.start_ms,
        }))?;
        out.push(Some(PrecomputedTranscriptDoc {
            doc_id: format!("transcript:{}", seg.id),
            title,
            snippet,
            meta_str,
            emb_blob,
        }));
    }
    Ok(out)
}

fn write_precomputed_segments_in_tx(
    tx: &Connection,
    segments: &[TranscriptSegment],
    precomputed: &[Option<PrecomputedTranscriptDoc>],
    now: DateTime<Utc>,
) -> Result<()> {
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO transcript_segments (
                id, meeting_id, speaker_label, speaker_name, person_id,
                channel, start_ms, end_ms, text, confidence
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        for seg in segments {
            stmt.execute(params![
                seg.id,
                seg.meeting_id,
                seg.speaker_label,
                seg.speaker_name,
                seg.person_id,
                seg.channel.as_str(),
                seg.start_ms as i64,
                seg.end_ms as i64,
                seg.text,
                seg.confidence,
            ])?;
        }
    }

    for (seg, doc_opt) in segments.iter().zip(precomputed.iter()) {
        if let Some(doc) = doc_opt {
            index_memory_document_precomputed_in_conn(
                tx,
                &doc.doc_id,
                "transcript",
                &doc.title,
                &seg.text,
                &doc.snippet,
                now,
                None,
                &doc.meta_str,
                &doc.emb_blob,
            )?;
        }
    }
    Ok(())
}

/// Deletes a batch of `doc_id`s from `memory_fts` and `memory_vectors` in O(K log N)
/// using the cached `fts_rowid` instead of K full-table FTS5 scans.
fn delete_memory_docs_in_conn(conn: &Connection, doc_ids: &[String]) -> Result<()> {
    if doc_ids.is_empty() {
        return Ok(());
    }
    let mut legacy_missing: Vec<&str> = Vec::new();
    {
        let mut sel_rid = conn.prepare_cached("SELECT fts_rowid FROM memory_vectors WHERE doc_id = ?1")?;
        let mut del_fts_rid = conn.prepare_cached("DELETE FROM memory_fts WHERE rowid = ?1")?;
        let mut del_vec = conn.prepare_cached("DELETE FROM memory_vectors WHERE doc_id = ?1")?;

        for doc_id in doc_ids {
            let rid_opt: Option<Option<i64>> = sel_rid
                .query_row(params![doc_id], |r| r.get::<_, Option<i64>>(0))
                .optional()?;
            match rid_opt {
                Some(Some(rid)) => {
                    let _ = del_fts_rid.execute(params![rid]);
                    let _ = del_vec.execute(params![doc_id]);
                }
                Some(None) => {
                    legacy_missing.push(doc_id.as_str());
                    let _ = del_vec.execute(params![doc_id]);
                }
                None => {}
            }
        }
    }

    // Fallback for any rare legacy rows without fts_rowid: single chunked IN(...) delete
    for chunk in legacy_missing.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("DELETE FROM memory_fts WHERE doc_id IN ({placeholders})");
        let params_refs: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let _ = conn.execute(&sql, params_refs.as_slice());
    }
    Ok(())
}

fn compute_meeting_duration_ms(
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    max_transcript_end_ms: Option<i64>,
) -> Option<u64> {
    if let Some(end) = ended_at {
        let diff = (end - started_at).num_milliseconds();
        if diff > 0 {
            return Some(diff as u64);
        }
    }
    max_transcript_end_ms
        .filter(|&ms| ms > 0)
        .map(|ms| ms as u64)
}

impl StorageEngine {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let db_path = path.as_ref().to_path_buf();
        let vault_dir = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        std::fs::create_dir_all(&vault_dir)
            .with_context(|| format!("Failed to create storage directory {:?}", vault_dir))?;

        let secrets = SecretVault::open(&vault_dir);
        let key_hex = secrets.get_or_create_db_master_key_hex()?;

        // Auto-migrate legacy unencrypted v0.1.0 SQLite DB in place to AES-256 SQLCipher
        if db_path.exists() && file_is_plaintext_sqlite(&db_path) {
            migrate_plaintext_to_sqlcipher(&db_path, &key_hex)
                .with_context(|| format!("Failed to migrate plaintext database {:?} to SQLCipher", db_path))?;
        }

        let conn = Connection::open(&db_path)
            .with_context(|| format!("Failed to open SQLite database at {:?}", db_path))?;

        conn.execute_batch(&format!("PRAGMA key = \"x'{key_hex}'\";"))
            .with_context(|| "Failed to apply SQLCipher PRAGMA key")?;

        let cipher_version: String = conn
            .query_row("PRAGMA cipher_version;", [], |r| r.get::<_, String>(0))
            .with_context(|| "SQLCipher cipher_version check failed (refusing unencrypted fallback)")?;
        if cipher_version.is_empty() {
            anyhow::bail!("SQLCipher is not active on opened connection (refusing unencrypted fallback)");
        }
        // Fail closed if the database cannot be decrypted with the resolved master key
        let _: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master;", [], |r| r.get(0))
            .with_context(|| format!("Failed to decrypt SQLCipher database {:?}", db_path))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             PRAGMA secure_delete = ON;",
        )?;
        conn.execute_batch(SCHEMA_SQL)?;
        apply_schema_migrations(&conn)?;

        let engine = Self {
            db_path,
            conn: Arc::new(Mutex::new(conn)),
            secrets,
            db_encrypted: true,
        };
        engine.ensure_defaults_seeded()?;
        Ok(engine)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        conn.execute_batch(SCHEMA_SQL)?;
        apply_schema_migrations(&conn)?;
        let engine = Self {
            db_path: PathBuf::from(":memory:"),
            conn: Arc::new(Mutex::new(conn)),
            secrets: SecretVault::open_ephemeral(),
            db_encrypted: false,
        };
        engine.ensure_defaults_seeded()?;
        Ok(engine)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn is_encrypted(&self) -> bool {
        self.db_encrypted
    }

    pub fn secrets(&self) -> &SecretVault {
        &self.secrets
    }

    /// Returns the persistent local HTTP/MCP bearer token from the secret vault, generating one
    /// on first access and mirroring it to `<db_dir>/http.token` with mode `0600` for file DBs.
    pub fn get_or_create_http_token(&self) -> Result<String> {
        let token = match self.secrets.get_secret(secrets::KEY_HTTP_API_TOKEN) {
            Some(existing) if !existing.trim().is_empty() => existing,
            _ => {
                let mut raw = [0u8; 32];
                rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut raw);
                let generated = hex::encode(raw);
                self.secrets
                    .set_secret(secrets::KEY_HTTP_API_TOKEN, &generated)?;
                generated
            }
        };

        if self.db_path != Path::new(":memory:") {
            let parent = self
                .db_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let token_path = parent.join("http.token");
            let already_matches = std::fs::read_to_string(&token_path)
                .ok()
                .map(|s| s.trim() == token)
                .unwrap_or(false);
            if !already_matches {
                secrets::write_atomic_0600(&token_path, format!("{token}\n").as_bytes())?;
            }
        }
        Ok(token)
    }

    fn ensure_defaults_seeded(&self) -> Result<()> {
        // Always ensure every built-in meeting template exists (even when upgrading an existing DB!)
        for tpl in seed::builtin_meeting_templates() {
            if self.get_meeting_template(&tpl.id)?.is_none() {
                self.upsert_meeting_template(&tpl)?;
            }
        }
        // Upgrade unmodified v0.5.0 'general' template to the compact v0.6.0 prompt
        let legacy_general = "Gliedere die Notizen klar in:\n### Kernergebnisse & Entscheidungen\n### Besprochene Themen\n### Offene Fragen & Risiken\n### Action Items";
        if let Some(existing_general) = self.get_meeting_template("general")? {
            if existing_general.sections_prompt.trim() == legacy_general {
                if let Some(fresh) = seed::builtin_meeting_templates()
                    .into_iter()
                    .find(|t| t.id == "general")
                {
                    self.upsert_meeting_template(&fresh)?;
                }
            }
        }

        let has_profile: bool = {
            let conn = self.conn.lock();
            conn.query_row("SELECT COUNT(*) FROM user_profile", [], |r| r.get::<_, i64>(0))? > 0
        };
        if has_profile {
            return Ok(());
        }

        self.save_user_profile(&UserProfile::default())?;
        for rule in seed::builtin_privacy_rules() {
            self.upsert_privacy_rule(&rule)?;
        }
        for rec in seed::builtin_recipes() {
            self.upsert_recipe(&rec)?;
        }
        for voc in seed::builtin_vocabulary() {
            self.upsert_vocabulary(&voc)?;
        }
        for pref in seed::builtin_learned_preferences() {
            self.upsert_learned_preference(&pref)?;
        }
        for fld in seed::builtin_meeting_folders() {
            self.upsert_meeting_folder(&fld)?;
        }

        // Seed realistic initial data so UI & MCP tools work richly out of the box
        let demo = seed::initial_demo_dataset();
        for (person, vp) in demo.persons {
            self.upsert_person(&person)?;
            self.save_person_voiceprint(&person.id, &vp, person.voiceprint_samples, person.voiceprint_confidence)?;
        }
        for (meeting, segments, frames) in demo.meetings {
            self.save_meeting(&meeting)?;
            if !meeting.enhanced_markdown.trim().is_empty() {
                if meeting.id == "mtg_arch_sync" {
                    let v1_md = "### Erstentwurf (Automatische Zusammenfassung)\n- **Zero-Video-Prinzip [00:12]:** Primär `AXUIElement`, Vision OCR nur als Fallback bei Canvas-Apps und PDFs.\n- **Screen-Sharing [01:19]:** Folienwechsel per `dHash` erkennen.\n- **Datenschutz [00:55]:** Passwortmanager und private Browserfenster automatisch ausschließen.";
                    let _ = self.record_meeting_note_revision_at(
                        &meeting.id,
                        v1_md,
                        "Erste Offline-Synthese der Architektur-Abstimmung.",
                        &meeting.template_id,
                        "local_hybrid_synthesizer",
                        "enhance",
                        Some("Erstzusammenfassung nach Aufnahme"),
                        meeting.ended_at.unwrap_or(meeting.started_at),
                    );
                    let _ = self.record_meeting_note_revision_at(
                        &meeting.id,
                        &meeting.enhanced_markdown,
                        &meeting.executive_summary,
                        &meeting.template_id,
                        "anthropic:claude-sonnet-4-20250514",
                        "enhance",
                        Some("Template: Architektur & Technik"),
                        meeting.ended_at.unwrap_or(meeting.started_at) + Duration::minutes(4),
                    );
                } else {
                    let _ = self.record_meeting_note_revision_at(
                        &meeting.id,
                        &meeting.enhanced_markdown,
                        &meeting.executive_summary,
                        &meeting.template_id,
                        "anthropic:claude-sonnet-4-20250514",
                        "enhance",
                        None,
                        meeting.ended_at.unwrap_or(meeting.started_at),
                    );
                }
            }
            for seg in segments {
                self.insert_transcript_segment(&seg)?;
            }
            for frame in frames {
                self.insert_screenshare_frame(&frame)?;
            }
        }
        for ep in demo.episodes {
            self.upsert_context_episode(&ep)?;
        }
        for snap in demo.snapshots {
            self.insert_context_snapshot(&snap)?;
        }
        for clip in demo.clipboard {
            self.insert_clipboard_item(&clip)?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Indexing Helper (Hybrid FTS5 + 256-dim Vector Index)
    // -------------------------------------------------------------------------

    pub fn index_memory_document(
        &self,
        doc_id: &str,
        source_kind: &str,
        title: &str,
        body: &str,
        snippet: &str,
        timestamp: DateTime<Utc>,
        project_tag: Option<&str>,
        metadata: &serde_json::Value,
    ) -> Result<()> {
        let combined = format!("{title}\n{body}");
        let embedding = embed_text_local_256(&combined);
        let emb_blob = encode_f32_vec(&embedding);
        let meta_str = serde_json::to_string(metadata)?;
        let conn = self.conn.lock();
        index_memory_document_precomputed_in_conn(
            &conn,
            doc_id,
            source_kind,
            title,
            body,
            snippet,
            timestamp,
            project_tag,
            &meta_str,
            &emb_blob,
        )
    }

    pub fn search_hybrid(
        &self,
        query: &str,
        limit: usize,
        source_filter: Option<&str>,
        project_filter: Option<&str>,
        max_age_days: Option<u32>,
    ) -> Result<Vec<MemorySearchHit>> {
        use rusqlite::types::Value as SqlValue;

        let limit = limit.clamp(1, 50);
        let cutoff_iso = max_age_days
            .map(|days| (Utc::now() - Duration::days(days as i64)).to_rfc3339());
        let query_vec = embed_text_local_256(query);
        let fts_query = sanitize_fts_query(query);

        let sf_clean = source_filter.map(str::trim).filter(|s| !s.is_empty() && *s != "all");
        let pf_clean = project_filter.map(str::trim).filter(|s| !s.is_empty());

        let mut filter_clauses: Vec<String> = Vec::new();
        let mut filter_vals: Vec<SqlValue> = Vec::new();
        if let Some(sf) = sf_clean {
            filter_vals.push(SqlValue::Text(sf.to_string()));
            filter_clauses.push(format!("v.source_kind = ?{}", filter_vals.len()));
        }
        if let Some(pf) = pf_clean {
            filter_vals.push(SqlValue::Text(pf.to_lowercase()));
            filter_clauses.push(format!("LOWER(COALESCE(v.project_tag, '')) = ?{}", filter_vals.len()));
        }
        if let Some(ref cutoff) = cutoff_iso {
            filter_vals.push(SqlValue::Text(cutoff.clone()));
            filter_clauses.push(format!("v.timestamp >= ?{}", filter_vals.len()));
        }
        let extra_where = if filter_clauses.is_empty() {
            String::new()
        } else {
            format!(" AND {}", filter_clauses.join(" AND "))
        };

        struct Candidate {
            hit: MemorySearchHit,
            vec_sim: f32,
        }

        let conn = self.conn.lock();
        let mut rrf_scores: HashMap<String, f32> = HashMap::new();
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut candidates: Vec<Candidate> = Vec::new();

        // 1. FTS5 BM25 Rank joined directly against memory_vectors with SQL filters
        if !fts_query.is_empty() {
            let fts_param_idx = filter_vals.len() + 1;
            let fts_sql = format!(
                "SELECT v.doc_id, v.source_kind, v.title, v.snippet, v.timestamp, v.project_tag, v.metadata_json, v.embedding_blob
                 FROM memory_fts
                 JOIN memory_vectors v ON v.doc_id = memory_fts.doc_id
                 WHERE memory_fts MATCH ?{fts_param_idx}{extra_where}
                 ORDER BY bm25(memory_fts) ASC
                 LIMIT 60"
            );
            let mut all_params = filter_vals.clone();
            all_params.push(SqlValue::Text(fts_query));
            let param_refs: Vec<&dyn rusqlite::ToSql> =
                all_params.iter().map(|v| v as &dyn rusqlite::ToSql).collect();

            let mut stmt = conn.prepare(&fts_sql)?;
            let fts_rows = stmt.query_map(param_refs.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Vec<u8>>(7)?,
                ))
            })?;

            for (rank_idx, row) in fts_rows.enumerate() {
                let (doc_id, source_kind, title, snippet, ts_str, project_tag, meta_str, blob) = row?;
                let score = 1.0 / (40.0 + (rank_idx as f32));
                *rrf_scores.entry(doc_id.clone()).or_insert(0.0) += score * 1.35;
                if seen_ids.insert(doc_id.clone()) {
                    let doc_vec = decode_f32_vec(&blob);
                    let sim = cosine_similarity(&query_vec, &doc_vec).max(0.0);
                    let metadata: serde_json::Value =
                        serde_json::from_str(&meta_str).unwrap_or(serde_json::json!({}));
                    candidates.push(Candidate {
                        hit: MemorySearchHit {
                            id: doc_id,
                            source_kind,
                            title,
                            snippet,
                            timestamp: parse_dt(&ts_str),
                            score: 0.0,
                            project_tag,
                            metadata,
                        },
                        vec_sim: sim,
                    });
                }
            }
        }

        // 2. Semantic Vector Cosine Similarity + Recency Pool (filtered in SQL)
        let recency_where = if filter_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", filter_clauses.join(" AND "))
        };
        let vec_sql = format!(
            "SELECT v.doc_id, v.source_kind, v.title, v.snippet, v.timestamp, v.project_tag, v.metadata_json, v.embedding_blob
             FROM memory_vectors v
             {recency_where}
             ORDER BY v.timestamp DESC
             LIMIT 500"
        );
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            filter_vals.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
        let mut stmt = conn.prepare(&vec_sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Vec<u8>>(7)?,
            ))
        })?;

        for row in rows {
            let (doc_id, source_kind, title, snippet, ts_str, project_tag, meta_str, blob) = row?;
            if !seen_ids.insert(doc_id.clone()) {
                continue;
            }
            let doc_vec = decode_f32_vec(&blob);
            let sim = cosine_similarity(&query_vec, &doc_vec).max(0.0);
            let metadata: serde_json::Value =
                serde_json::from_str(&meta_str).unwrap_or(serde_json::json!({}));

            candidates.push(Candidate {
                hit: MemorySearchHit {
                    id: doc_id,
                    source_kind,
                    title,
                    snippet,
                    timestamp: parse_dt(&ts_str),
                    score: 0.0,
                    project_tag,
                    metadata,
                },
                vec_sim: sim,
            });
        }

        // Rank by vector similarity to assign RRF score
        candidates.sort_by(|a, b| {
            b.vec_sim
                .partial_cmp(&a.vec_sim)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for (rank_idx, cand) in candidates.iter().enumerate() {
            if cand.vec_sim > 0.05 || query.trim().is_empty() {
                let rrf = 1.0 / (45.0 + (rank_idx as f32));
                *rrf_scores.entry(cand.hit.id.clone()).or_insert(0.0) += rrf + (cand.vec_sim * 0.25);
            }
        }

        let mut results: Vec<MemorySearchHit> = candidates
            .into_iter()
            .filter_map(|mut c| {
                let combined = rrf_scores.get(&c.hit.id).copied().unwrap_or(0.0);
                if combined > 0.0 || query.trim().is_empty() {
                    c.hit.score = (combined * 12.0).clamp(0.05, 0.99);
                    Some(c.hit)
                } else {
                    None
                }
            })
            .collect();

        results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(limit);
        Ok(results)
    }

    // -------------------------------------------------------------------------
    // User Profile, Vocabulary & Adaptive Personalization
    // -------------------------------------------------------------------------

    pub fn get_user_profile(&self) -> Result<UserProfile> {
        let conn = self.conn.lock();
        let opt = conn
            .query_row(
                "SELECT id, display_name, email, role, organization, ui_language,
                        preferred_output_language, writing_style, tone_instructions,
                        active_projects_json, self_voiceprint_blob, self_voiceprint_model,
                        auto_record_meetings, consent_reminder_enabled, retention_days,
                        meeting_content_width, updated_at
                 FROM user_profile LIMIT 1",
                [],
                |row| {
                    let projects_str: String = row.get(9)?;
                    let vp_blob: Option<Vec<u8>> = row.get(10)?;
                    let vp = vp_blob.map(|b| decode_f32_vec(&b));
                    let vp_model_raw: String = row
                        .get::<_, Option<String>>(11)?
                        .unwrap_or_else(default_voiceprint_model);
                    let vp_model = normalize_voiceprint_model(&vp_model_raw).to_string();
                    let width_raw: String = row
                        .get::<_, Option<String>>(15)?
                        .unwrap_or_else(|| "standard".to_string());
                    let width = match width_raw.as_str() {
                        "wide" | "full" => width_raw,
                        _ => "standard".to_string(),
                    };
                    Ok(UserProfile {
                        id: row.get(0)?,
                        display_name: row.get(1)?,
                        email: row.get(2)?,
                        role: row.get(3)?,
                        organization: row.get(4)?,
                        ui_language: Language::from_code(&row.get::<_, String>(5)?),
                        preferred_output_language: Language::from_code(&row.get::<_, String>(6)?),
                        writing_style: row.get(7)?,
                        tone_instructions: row.get(8)?,
                        active_projects: serde_json::from_str(&projects_str).unwrap_or_default(),
                        has_self_voiceprint: vp.as_ref().map(|v| !v.is_empty()).unwrap_or(false),
                        self_voiceprint_model: vp_model,
                        self_voiceprint: vp,
                        auto_record_meetings: row.get::<_, i64>(12)? != 0,
                        consent_reminder_enabled: row.get::<_, i64>(13)? != 0,
                        retention_days: row.get::<_, u32>(14)?,
                        meeting_content_width: width,
                        updated_at: parse_dt(&row.get::<_, String>(16)?),
                    })
                },
            )
            .optional()?;
        Ok(opt.unwrap_or_default())
    }

    pub fn save_user_profile(&self, profile: &UserProfile) -> Result<()> {
        let projects_json = serde_json::to_string(&profile.active_projects)?;
        let vp_blob = profile.self_voiceprint.as_ref().map(|v| encode_f32_vec(v));
        let vp_model = normalize_voiceprint_model(&profile.self_voiceprint_model);
        let width = match profile.meeting_content_width.as_str() {
            "wide" | "full" => profile.meeting_content_width.as_str(),
            _ => "standard",
        };
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO user_profile (
                id, display_name, email, role, organization, ui_language,
                preferred_output_language, writing_style, tone_instructions,
                active_projects_json, self_voiceprint_blob, self_voiceprint_model,
                auto_record_meetings, consent_reminder_enabled, retention_days,
                meeting_content_width, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
                display_name = excluded.display_name,
                email = excluded.email,
                role = excluded.role,
                organization = excluded.organization,
                ui_language = excluded.ui_language,
                preferred_output_language = excluded.preferred_output_language,
                writing_style = excluded.writing_style,
                tone_instructions = excluded.tone_instructions,
                active_projects_json = excluded.active_projects_json,
                self_voiceprint_blob = COALESCE(excluded.self_voiceprint_blob, user_profile.self_voiceprint_blob),
                self_voiceprint_model = CASE
                    WHEN excluded.self_voiceprint_blob IS NOT NULL THEN excluded.self_voiceprint_model
                    ELSE user_profile.self_voiceprint_model
                END,
                auto_record_meetings = excluded.auto_record_meetings,
                consent_reminder_enabled = excluded.consent_reminder_enabled,
                retention_days = excluded.retention_days,
                meeting_content_width = excluded.meeting_content_width,
                updated_at = excluded.updated_at",
            params![
                profile.id,
                profile.display_name,
                profile.email,
                profile.role,
                profile.organization,
                profile.ui_language.as_code(),
                profile.preferred_output_language.as_code(),
                profile.writing_style,
                profile.tone_instructions,
                projects_json,
                vp_blob,
                vp_model,
                profile.auto_record_meetings as i64,
                profile.consent_reminder_enabled as i64,
                profile.retention_days,
                width,
                now_str,
            ],
        )?;
        Ok(())
    }

    pub fn enroll_self_voiceprint(&self, _sample_phrase: &str) -> Result<UserProfile> {
        anyhow::bail!(
            "Biometric voiceprint enrollment requires real microphone audio (use calibrate_real_voiceprint / save_self_voiceprint_embedding_with_model)"
        )
    }

    pub fn list_vocabulary(&self) -> Result<Vec<VocabularyEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, term, phonetic_hint, category, project_tag, created_at
             FROM custom_vocabulary ORDER BY term ASC",
        )?;
        let items = stmt
            .query_map([], |row| {
                Ok(VocabularyEntry {
                    id: row.get(0)?,
                    term: row.get(1)?,
                    phonetic_hint: row.get(2)?,
                    category: row.get(3)?,
                    project_tag: row.get(4)?,
                    created_at: parse_dt(&row.get::<_, String>(5)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn upsert_vocabulary(&self, entry: &VocabularyEntry) -> Result<()> {
        let conn = self.conn.lock();
        let updated = conn.execute(
            "UPDATE custom_vocabulary
             SET term = ?2, phonetic_hint = ?3, category = ?4, project_tag = ?5
             WHERE id = ?1",
            params![
                entry.id,
                entry.term,
                entry.phonetic_hint,
                entry.category,
                entry.project_tag,
            ],
        )?;
        if updated == 0 {
            conn.execute(
                "INSERT INTO custom_vocabulary (id, term, phonetic_hint, category, project_tag, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(term) DO UPDATE SET
                    phonetic_hint = excluded.phonetic_hint,
                    category = excluded.category,
                    project_tag = excluded.project_tag",
                params![
                    entry.id,
                    entry.term,
                    entry.phonetic_hint,
                    entry.category,
                    entry.project_tag,
                    entry.created_at.to_rfc3339()
                ],
            )?;
        }
        Ok(())
    }

    pub fn delete_vocabulary(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM custom_vocabulary WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_learned_preferences(&self) -> Result<Vec<LearnedPreference>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, category, fact_text, confidence, source_ref, is_active, created_at
             FROM learned_preferences ORDER BY created_at DESC",
        )?;
        let items = stmt
            .query_map([], |row| {
                Ok(LearnedPreference {
                    id: row.get(0)?,
                    category: row.get(1)?,
                    fact_text: row.get(2)?,
                    confidence: row.get(3)?,
                    source_ref: row.get(4)?,
                    is_active: row.get::<_, i64>(5)? != 0,
                    created_at: parse_dt(&row.get::<_, String>(6)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn upsert_learned_preference(&self, pref: &LearnedPreference) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO learned_preferences (id, category, fact_text, confidence, source_ref, is_active, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                category = excluded.category,
                fact_text = excluded.fact_text,
                confidence = excluded.confidence,
                is_active = excluded.is_active",
            params![
                pref.id,
                pref.category,
                pref.fact_text,
                pref.confidence,
                pref.source_ref,
                pref.is_active as i64,
                pref.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn toggle_learned_preference(&self, id: &str, is_active: bool) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE learned_preferences SET is_active = ?2 WHERE id = ?1",
            params![id, is_active as i64],
        )?;
        Ok(())
    }

    pub fn delete_learned_preference(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let affected = conn.execute(
            "DELETE FROM learned_preferences WHERE id = ?1",
            params![id],
        )?;
        Ok(affected > 0)
    }

    // -------------------------------------------------------------------------
    // People & Speaker Voiceprints
    // -------------------------------------------------------------------------

    pub fn list_persons(&self) -> Result<Vec<Person>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT p.id, p.full_name, p.email, p.company, p.role_notes,
                    p.voiceprint_samples, p.voiceprint_confidence, p.voiceprint_model,
                    p.open_commitments_json, p.last_seen_at,
                    COALESCE(mp.mtg_cnt, 0) as mtg_cnt
             FROM persons p
             LEFT JOIN (
                 SELECT person_id, COUNT(DISTINCT meeting_id) AS mtg_cnt
                 FROM meeting_participants
                 WHERE person_id IS NOT NULL
                 GROUP BY person_id
             ) mp ON mp.person_id = p.id
             ORDER BY COALESCE(p.last_seen_at, '') DESC, p.full_name ASC",
        )?;
        let items = stmt
            .query_map([], |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let db_cnt: u32 = row.get(10)?;
                Ok(Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: db_cnt,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn get_person_by_id(&self, person_id: &str) -> Result<Option<Person>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT p.id, p.full_name, p.email, p.company, p.role_notes,
                    p.voiceprint_samples, p.voiceprint_confidence, p.voiceprint_model,
                    p.open_commitments_json, p.last_seen_at,
                    (SELECT COUNT(DISTINCT mp.meeting_id) FROM meeting_participants mp WHERE mp.person_id = p.id) as mtg_cnt
             FROM persons p
             WHERE p.id = ?1",
            params![person_id],
            |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let db_cnt: u32 = row.get(10)?;
                Ok(Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: db_cnt,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    fn find_person_by_name_or_email(
        &self,
        name: &str,
        email: Option<&str>,
    ) -> Result<Option<Person>> {
        let conn = self.conn.lock();
        let clean_name = name.trim();
        let clean_email = email.map(str::trim).filter(|e| !e.is_empty());
        conn.query_row(
            "SELECT p.id, p.full_name, p.email, p.company, p.role_notes,
                    p.voiceprint_samples, p.voiceprint_confidence, p.voiceprint_model,
                    p.open_commitments_json, p.last_seen_at,
                    (SELECT COUNT(DISTINCT mp.meeting_id) FROM meeting_participants mp WHERE mp.person_id = p.id) as mtg_cnt
             FROM persons p
             WHERE LOWER(p.full_name) = LOWER(?1)
                OR (?2 IS NOT NULL AND p.email IS NOT NULL AND LOWER(p.email) = LOWER(?2))
             LIMIT 1",
            params![clean_name, clean_email],
            |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let db_cnt: u32 = row.get(10)?;
                Ok(Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: db_cnt,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_person(&self, person: &Person) -> Result<()> {
        let commits_json = serde_json::to_string(&person.open_commitments)?;
        let last_seen = person.last_seen_at.map(|dt| dt.to_rfc3339());
        let model = normalize_voiceprint_model(&person.voiceprint_model);
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO persons (id, full_name, email, company, role_notes, voiceprint_model, voiceprint_samples, voiceprint_confidence, open_commitments_json, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                full_name = excluded.full_name,
                email = COALESCE(excluded.email, persons.email),
                company = COALESCE(excluded.company, persons.company),
                role_notes = excluded.role_notes,
                open_commitments_json = excluded.open_commitments_json,
                last_seen_at = COALESCE(excluded.last_seen_at, persons.last_seen_at)",
            params![
                person.id,
                person.full_name,
                person.email,
                person.company,
                person.role_notes,
                model,
                person.voiceprint_samples,
                person.voiceprint_confidence,
                commits_json,
                last_seen,
            ],
        )?;
        Ok(())
    }

    pub fn save_person_voiceprint(
        &self,
        person_id: &str,
        embedding: &[f32],
        samples: u32,
        confidence: f32,
    ) -> Result<()> {
        self.save_person_voiceprint_with_model(
            person_id,
            embedding,
            VOICEPRINT_MODEL_DSP,
            samples,
            confidence,
        )
    }

    pub fn save_person_voiceprint_with_model(
        &self,
        person_id: &str,
        embedding: &[f32],
        model: &str,
        samples: u32,
        confidence: f32,
    ) -> Result<()> {
        let mut normalized = embedding.to_vec();
        l2_normalize(&mut normalized);
        let blob = encode_f32_vec(&normalized);
        let model = normalize_voiceprint_model(model);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE persons SET voiceprint_blob = ?2, voiceprint_model = ?3, voiceprint_samples = ?4, voiceprint_confidence = ?5 WHERE id = ?1",
            params![person_id, blob, model, samples, confidence],
        )?;
        Ok(())
    }

    pub fn list_person_voiceprints(&self) -> Result<Vec<(Person, Vec<f32>)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, full_name, email, company, role_notes, voiceprint_samples, voiceprint_confidence, voiceprint_model, open_commitments_json, last_seen_at, voiceprint_blob
             FROM persons WHERE voiceprint_blob IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let model_raw: String = row
                    .get::<_, Option<String>>(7)?
                    .unwrap_or_else(default_voiceprint_model);
                let commits_json: String = row.get(8)?;
                let last_str: Option<String> = row.get(9)?;
                let blob: Vec<u8> = row.get(10)?;
                let person = Person {
                    id: row.get(0)?,
                    full_name: row.get(1)?,
                    email: row.get(2)?,
                    company: row.get(3)?,
                    role_notes: row.get(4)?,
                    voiceprint_samples: row.get(5)?,
                    voiceprint_confidence: row.get(6)?,
                    voiceprint_model: normalize_voiceprint_model(&model_raw).to_string(),
                    meeting_count: 1,
                    open_commitments: serde_json::from_str(&commits_json).unwrap_or_default(),
                    last_seen_at: last_str.map(|s| parse_dt(&s)),
                };
                Ok((person, decode_f32_vec(&blob)))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn save_meeting_participant_voiceprint(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        embedding: &[f32],
    ) -> Result<()> {
        self.save_meeting_participant_voiceprint_with_model(
            meeting_id,
            speaker_label,
            embedding,
            VOICEPRINT_MODEL_DSP,
        )
    }

    pub fn save_meeting_participant_voiceprint_with_model(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        embedding: &[f32],
        model: &str,
    ) -> Result<()> {
        let norm_sq: f32 = embedding.iter().map(|x| x * x).sum();
        if embedding.is_empty() || norm_sq <= 0.05 {
            return Ok(());
        }
        let mut normalized = embedding.to_vec();
        l2_normalize(&mut normalized);
        let blob = encode_f32_vec(&normalized);
        let model = normalize_voiceprint_model(model);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE meeting_participants SET voiceprint_blob = ?3, voiceprint_model = ?4
             WHERE meeting_id = ?1 AND speaker_label = ?2",
            params![meeting_id, speaker_label, blob, model],
        )?;
        Ok(())
    }

    pub fn get_meeting_participant_voiceprint(
        &self,
        meeting_id: &str,
        speaker_label: &str,
    ) -> Result<Option<Vec<f32>>> {
        Ok(self
            .get_meeting_participant_voiceprint_with_model(meeting_id, speaker_label)?
            .map(|(v, _)| v))
    }

    pub fn get_meeting_participant_voiceprint_with_model(
        &self,
        meeting_id: &str,
        speaker_label: &str,
    ) -> Result<Option<(Vec<f32>, String)>> {
        let conn = self.conn.lock();
        let row_opt: Option<(Option<Vec<u8>>, Option<String>)> = conn
            .query_row(
                "SELECT voiceprint_blob, voiceprint_model FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, speaker_label],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((Some(blob), model_opt)) = row_opt {
            let vec = decode_f32_vec(&blob);
            let norm_sq: f32 = vec.iter().map(|x| x * x).sum();
            if norm_sq > 0.05 {
                let model = normalize_voiceprint_model(
                    model_opt.as_deref().unwrap_or(VOICEPRINT_MODEL_DSP),
                )
                .to_string();
                return Ok(Some((vec, model)));
            }
        }
        Ok(None)
    }

    /// Retroactively promotes an unidentified cluster (e.g. `SPK_1`) across all segments
    /// and participant metadata once its stabilized acoustic centroid matches a known voiceprint.
    #[allow(clippy::too_many_arguments)]
    pub fn rename_meeting_speaker_cluster(
        &self,
        meeting_id: &str,
        old_label: &str,
        new_label: &str,
        display_name: &str,
        person_id: Option<&str>,
        email: Option<&str>,
        is_self: bool,
        source: IdentificationSource,
        confidence: f32,
    ) -> Result<()> {
        let conn = self.conn.lock();
        if old_label != new_label {
            // Merge into existing target participant row if present, preserving talk time & best voiceprint
            let existing_target: Option<(i64, Option<Vec<u8>>, Option<String>)> = conn
                .query_row(
                    "SELECT talk_time_ms, voiceprint_blob, voiceprint_model FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, new_label],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let old_row: Option<(i64, Option<Vec<u8>>, Option<String>)> = conn
                .query_row(
                    "SELECT talk_time_ms, voiceprint_blob, voiceprint_model FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, old_label],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;

            if let Some((target_talk, target_vp, target_model)) = existing_target {
                let (old_talk, old_vp, old_model) = old_row.unwrap_or((0, None, None));
                let target_is_neural = target_vp.is_some()
                    && target_model.as_deref() == Some(VOICEPRINT_MODEL_NEURAL);
                let old_is_neural = old_vp.is_some()
                    && old_model.as_deref() == Some(VOICEPRINT_MODEL_NEURAL);
                let (merged_vp, merged_model) = if target_is_neural {
                    (target_vp, target_model)
                } else if old_is_neural {
                    (old_vp, old_model)
                } else if target_vp.is_some() {
                    (target_vp, target_model)
                } else {
                    (old_vp, old_model)
                };
                conn.execute(
                    "UPDATE meeting_participants
                     SET display_name = ?3,
                         person_id = COALESCE(?4, person_id),
                         email = COALESCE(?5, email),
                         is_self = ?6,
                         identification_source = ?7,
                         confidence = MAX(confidence, ?8),
                         talk_time_ms = ?9,
                         voiceprint_blob = COALESCE(?10, voiceprint_blob),
                         voiceprint_model = COALESCE(?11, voiceprint_model)
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![
                        meeting_id,
                        new_label,
                        display_name,
                        person_id,
                        email,
                        is_self as i64,
                        source.as_str(),
                        confidence,
                        target_talk + old_talk,
                        merged_vp,
                        merged_model,
                    ],
                )?;
                conn.execute(
                    "DELETE FROM meeting_participants WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, old_label],
                )?;
            } else {
                conn.execute(
                    "UPDATE meeting_participants
                     SET speaker_label = ?3,
                         display_name = ?4,
                         person_id = COALESCE(?5, person_id),
                         email = COALESCE(?6, email),
                         is_self = ?7,
                         identification_source = ?8,
                         confidence = MAX(confidence, ?9)
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![
                        meeting_id,
                        old_label,
                        new_label,
                        display_name,
                        person_id,
                        email,
                        is_self as i64,
                        source.as_str(),
                        confidence,
                    ],
                )?;
            }
        } else {
            conn.execute(
                "UPDATE meeting_participants
                 SET display_name = ?3,
                     person_id = COALESCE(?4, person_id),
                     email = COALESCE(?5, email),
                     is_self = ?6,
                     identification_source = ?7,
                     confidence = MAX(confidence, ?8)
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![
                    meeting_id,
                    old_label,
                    display_name,
                    person_id,
                    email,
                    is_self as i64,
                    source.as_str(),
                    confidence,
                ],
            )?;
        }

        conn.execute(
            "UPDATE transcript_segments
             SET speaker_label = ?3, speaker_name = ?4, person_id = COALESCE(?5, person_id)
             WHERE meeting_id = ?1 AND speaker_label = ?2",
            params![meeting_id, old_label, new_label, display_name, person_id],
        )?;
        Ok(())
    }

    /// Checks whether a legacy DSP probe embedding matches the user's calibrated `self_voiceprint`.
    pub fn match_self_voiceprint(
        &self,
        sample_embedding: &[f32],
        threshold: f32,
    ) -> Result<Option<(String, f32)>> {
        self.match_self_voiceprint_for_model(sample_embedding, VOICEPRINT_MODEL_DSP, threshold)
    }

    /// Checks whether a probe embedding matches the user's calibrated `self_voiceprint`
    /// strictly within the same embedding model space (`wespeaker_v2` vs `dsp_v1`).
    pub fn match_self_voiceprint_for_model(
        &self,
        sample_embedding: &[f32],
        model: &str,
        threshold: f32,
    ) -> Result<Option<(String, f32)>> {
        let probe_norm: f32 = sample_embedding.iter().map(|x| x * x).sum();
        if sample_embedding.is_empty() || probe_norm <= 0.05 {
            return Ok(None);
        }
        let target_model = normalize_voiceprint_model(model);
        let profile = self.get_user_profile()?;
        if normalize_voiceprint_model(&profile.self_voiceprint_model) != target_model {
            return Ok(None);
        }
        if let Some(ref self_vp) = profile.self_voiceprint {
            let vp_norm: f32 = self_vp.iter().map(|x| x * x).sum();
            if vp_norm > 0.05 && self_vp.len() == sample_embedding.len() {
                let sim = cosine_similarity(sample_embedding, self_vp);
                if sim >= threshold {
                    return Ok(Some((profile.display_name, sim)));
                }
            }
        }
        Ok(None)
    }

    pub fn match_voiceprint(
        &self,
        sample_embedding: &[f32],
        calendar_emails: &[String],
        threshold: f32,
    ) -> Result<Option<(Person, f32)>> {
        self.match_voiceprint_for_model(
            sample_embedding,
            VOICEPRINT_MODEL_DSP,
            calendar_emails,
            &[],
            threshold,
        )
    }

    /// Matches a legacy DSP acoustic embedding against enrolled Person voiceprints.
    pub fn match_voiceprint_excluding(
        &self,
        sample_embedding: &[f32],
        calendar_emails: &[String],
        excluded_person_ids: &[String],
        threshold: f32,
    ) -> Result<Option<(Person, f32)>> {
        self.match_voiceprint_for_model(
            sample_embedding,
            VOICEPRINT_MODEL_DSP,
            calendar_emails,
            excluded_person_ids,
            threshold,
        )
    }

    /// Matches an embedding strictly against enrolled Person voiceprints from the SAME model
    /// family (`wespeaker_v2` neural embeddings OR `dsp_v1` legacy DSP embeddings), enforcing
    /// model-calibrated calendar priors and runner-up margin guards so neural and DSP spaces
    /// never cross-contaminate.
    pub fn match_voiceprint_for_model(
        &self,
        sample_embedding: &[f32],
        model: &str,
        calendar_emails: &[String],
        excluded_person_ids: &[String],
        threshold: f32,
    ) -> Result<Option<(Person, f32)>> {
        let probe_norm: f32 = sample_embedding.iter().map(|x| x * x).sum();
        if sample_embedding.is_empty() || probe_norm <= 0.05 {
            return Ok(None);
        }
        let target_model = normalize_voiceprint_model(model);
        let is_neural = target_model == VOICEPRINT_MODEL_NEURAL;
        let cal_boost = if is_neural { 0.04_f32 } else { 0.05_f32 };
        let high_conf_bypass = if is_neural { 0.72_f32 } else { 0.84_f32 };
        let min_margin = if is_neural { 0.06_f32 } else { 0.035_f32 };

        let candidates = self.list_person_voiceprints()?;
        let mut best: Option<(Person, f32)> = None;
        let mut second_best_sim: f32 = -1.0;

        for (person, vp) in candidates {
            if normalize_voiceprint_model(&person.voiceprint_model) != target_model {
                continue;
            }
            if excluded_person_ids.iter().any(|id| id == &person.id) {
                continue;
            }
            if vp.len() != sample_embedding.len() {
                continue;
            }
            let vp_norm: f32 = vp.iter().map(|x| x * x).sum();
            if vp_norm <= 0.05 {
                continue;
            }
            let mut sim = cosine_similarity(sample_embedding, &vp);
            // Calendar attendee prior boost when person is invited to the call
            if let Some(ref email) = person.email {
                if calendar_emails
                    .iter()
                    .any(|ce| ce.eq_ignore_ascii_case(email))
                {
                    sim = (sim + cal_boost).min(0.99);
                }
            }
            if best.as_ref().map(|(_, b)| sim > *b).unwrap_or(true) {
                if let Some((_, prev_best)) = best {
                    second_best_sim = second_best_sim.max(prev_best);
                }
                best = Some((person, sim));
            } else {
                second_best_sim = second_best_sim.max(sim);
            }
        }

        if let Some((person, best_sim)) = best {
            if best_sim >= threshold {
                // Guard against ambiguous near-ties between two different enrolled profiles
                let clear_margin = second_best_sim < 0.0
                    || best_sim >= high_conf_bypass
                    || (best_sim - second_best_sim) >= min_margin;
                if clear_margin {
                    return Ok(Some((person, best_sim)));
                }
            }
        }
        Ok(None)
    }

    /// Renames a speaker cluster across a meeting, links or creates the Person record,
    /// and updates the person's learned voiceprint centroid whenever real audio exists.
    pub fn assign_speaker_identity(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        person_name: &str,
        person_email: Option<&str>,
        sample_embedding: Option<&[f32]>,
    ) -> Result<Person> {
        self.assign_speaker_identity_with_model(
            meeting_id,
            speaker_label,
            person_name,
            person_email,
            sample_embedding.map(|v| (v, VOICEPRINT_MODEL_DSP)),
        )
    }

    /// Merges a verified voiceprint embedding into a Person's stored centroid while strictly
    /// preserving model-space separation (`wespeaker_v2` vs legacy `dsp_v1`).
    fn merge_person_voiceprint_centroid(
        &self,
        person_id: &str,
        new_vec: &[f32],
        incoming_model: &str,
    ) -> Result<()> {
        let norm_sq: f32 = new_vec.iter().map(|x| x * x).sum();
        if new_vec.is_empty() || norm_sq <= 0.05 {
            return Ok(());
        }
        let incoming_norm = normalize_voiceprint_model(incoming_model);
        let current_vp = self
            .list_person_voiceprints()?
            .into_iter()
            .find(|(p, _)| p.id == person_id);

        match current_vp {
            Some((existing_p, old_vec)) => {
                let existing_norm = normalize_voiceprint_model(&existing_p.voiceprint_model);
                if existing_norm == incoming_norm {
                    let merged = update_voiceprint_centroid(
                        &old_vec,
                        existing_p.voiceprint_samples.max(1),
                        new_vec,
                    );
                    let new_count = existing_p.voiceprint_samples + 1;
                    let base_conf = if incoming_norm == VOICEPRINT_MODEL_NEURAL {
                        0.90
                    } else {
                        0.82
                    };
                    let conf = (base_conf + (new_count as f32 * 0.015)).min(0.99);
                    self.save_person_voiceprint_with_model(
                        person_id,
                        &merged,
                        incoming_norm,
                        new_count,
                        conf,
                    )?;
                } else if incoming_norm == VOICEPRINT_MODEL_NEURAL {
                    // Cleanly upgrade legacy DSP profile to superior neural WeSpeaker ResNet34!
                    self.save_person_voiceprint_with_model(
                        person_id,
                        new_vec,
                        VOICEPRINT_MODEL_NEURAL,
                        1,
                        0.91,
                    )?;
                }
                // else: person already has neural `wespeaker_v2`, ignore legacy `dsp_v1` fallback
            }
            None => {
                let init_conf = if incoming_norm == VOICEPRINT_MODEL_NEURAL {
                    0.91
                } else {
                    0.84
                };
                self.save_person_voiceprint_with_model(
                    person_id,
                    new_vec,
                    incoming_norm,
                    1,
                    init_conf,
                )?;
            }
        }
        Ok(())
    }

    /// Combines two meeting-level cluster voiceprints safely (averaging within the same model
    /// family, upgrading legacy DSP to neural, never downgrading neural to DSP).
    fn blend_cluster_voiceprints(
        target_vp: Option<(Vec<f32>, String)>,
        source_vp: Option<(Vec<f32>, String)>,
    ) -> Option<(Vec<f32>, String)> {
        match (target_vp, source_vp) {
            (Some((t_vec, t_model)), Some((s_vec, s_model))) => {
                let tm = normalize_voiceprint_model(&t_model);
                let sm = normalize_voiceprint_model(&s_model);
                if tm == sm && t_vec.len() == s_vec.len() {
                    let mut blended: Vec<f32> = t_vec
                        .iter()
                        .zip(s_vec.iter())
                        .map(|(a, b)| (a + b) * 0.5)
                        .collect();
                    l2_normalize(&mut blended);
                    Some((blended, tm.to_string()))
                } else if sm == VOICEPRINT_MODEL_NEURAL {
                    Some((s_vec, VOICEPRINT_MODEL_NEURAL.to_string()))
                } else {
                    Some((t_vec, tm.to_string()))
                }
            }
            (Some(t), None) => Some(t),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        }
    }

    /// Model-aware speaker identity assignment:
    /// - Same model (`wespeaker_v2` + `wespeaker_v2` or `dsp_v1` + `dsp_v1`): merges centroid cleanly.
    /// - Legacy `dsp_v1` upgraded by neural `wespeaker_v2`: cleanly replaces DSP vector with neural vector.
    /// - Existing neural `wespeaker_v2` never downgraded by a fallback `dsp_v1` vector.
    /// - If another speaker cluster in the same meeting already belongs to this person,
    ///   automatically merges both clusters (segments, talk time, and voiceprint) into one participant!
    pub fn assign_speaker_identity_with_model(
        &self,
        meeting_id: &str,
        speaker_label: &str,
        person_name: &str,
        person_email: Option<&str>,
        sample_embedding: Option<(&[f32], &str)>,
    ) -> Result<Person> {
        let explicit_valid = sample_embedding
            .filter(|(s, _)| s.iter().map(|x| x * x).sum::<f32>() > 0.05)
            .map(|(s, m)| (s.to_vec(), normalize_voiceprint_model(m).to_string()));
        let resolved_embedding = match explicit_valid {
            Some(pair) => Some(pair),
            None => self.get_meeting_participant_voiceprint_with_model(meeting_id, speaker_label)?,
        };

        let existing = self.find_person_by_name_or_email(person_name, person_email)?;

        let person = if let Some(mut p) = existing {
            p.last_seen_at = Some(Utc::now());
            if person_email.is_some() && p.email.is_none() {
                p.email = person_email.map(|e| e.to_string());
            }
            self.upsert_person(&p)?;
            p
        } else {
            let p = Person {
                id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                full_name: person_name.trim().to_string(),
                email: person_email.map(|s| s.to_string()),
                company: None,
                role_notes: "Aus Meeting-Sprecher-Zuordnung gelernt.".into(),
                voiceprint_samples: 0,
                voiceprint_confidence: 0.0,
                voiceprint_model: resolved_embedding
                    .as_ref()
                    .map(|(_, m)| m.clone())
                    .unwrap_or_else(default_voiceprint_model),
                meeting_count: 1,
                open_commitments: vec![],
                last_seen_at: Some(Utc::now()),
            };
            self.upsert_person(&p)?;
            p
        };

        // Capture the person's pre-assignment voiceprint so an accidental auto-merge can be undone losslessly.
        let person_vp_before = self.capture_person_voiceprint_snapshot(&person.id)?;

        // Only update learned voiceprint centroid with genuine audio embeddings
        // and NEVER average vectors from incompatible model spaces (`dsp_v1` vs `wespeaker_v2`).
        if let Some((ref new_vec, ref incoming_model)) = resolved_embedding {
            self.merge_person_voiceprint_centroid(&person.id, new_vec, incoming_model)?;
        }

        // Check whether another participant cluster in this meeting already maps to the same person.
        // If so, automatically unify them into one participant + unified speaker_label so fragmented
        // clusters collapse cleanly into a single speaker turn stream.
        let other_existing: Option<(String, i64, Option<String>)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT speaker_label, talk_time_ms, email FROM meeting_participants
                 WHERE meeting_id = ?1 AND person_id = ?2 AND speaker_label != ?3 AND is_self = 0
                 ORDER BY talk_time_ms DESC, speaker_label ASC
                 LIMIT 1",
                params![meeting_id, person.id, speaker_label],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        };

        if let Some((other_label, other_talk_ms, other_email)) = other_existing {
            let source_talk_ms: i64 = {
                let conn = self.conn.lock();
                conn.query_row(
                    "SELECT talk_time_ms FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![meeting_id, speaker_label],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0)
            };
            let other_vp = self.get_meeting_participant_voiceprint_with_model(meeting_id, &other_label)?;
            let blended_vp = Self::blend_cluster_voiceprints(other_vp, resolved_embedding.clone());

            // Keep whichever speaker_label owns real talk time (so e.g. assigning `SPK_1` absorbs
            // a 0ms `CAL_1` calendar placeholder without churning live cluster labels).
            let (keep_label, drop_label) = if other_talk_ms == 0 && source_talk_ms > 0 {
                (speaker_label.to_string(), other_label)
            } else {
                (other_label, speaker_label.to_string())
            };

            // Save full pre-merge snapshot (segments, both participants, cluster voiceprints & person voiceprint)
            // so accidental auto-merges can be undone with 1 click.
            let _ = self.record_speaker_merge_snapshot(
                meeting_id,
                &drop_label,
                &keep_label,
                Some(&person.full_name),
                Some((person.id.as_str(), person_vp_before)),
            );

            let merged_talk_ms = other_talk_ms.saturating_add(source_talk_ms);
            let merged_email = person.email.clone().or(other_email);

            {
                let conn = self.conn.lock();
                conn.execute(
                    "UPDATE meeting_participants
                     SET display_name = ?3, person_id = ?4, email = COALESCE(email, ?5),
                         identification_source = 'manual', confidence = 0.99, talk_time_ms = ?6
                     WHERE meeting_id = ?1 AND speaker_label = ?2",
                    params![
                        meeting_id,
                        keep_label,
                        person.full_name,
                        person.id,
                        merged_email,
                        merged_talk_ms,
                    ],
                )?;
                conn.execute(
                    "UPDATE transcript_segments
                     SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                     WHERE meeting_id = ?1 AND (speaker_label = ?2 OR speaker_label = ?3)",
                    params![
                        meeting_id,
                        drop_label,
                        keep_label,
                        person.full_name,
                        person.id,
                    ],
                )?;
                conn.execute(
                    "DELETE FROM meeting_participants
                     WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                    params![meeting_id, drop_label],
                )?;
            }
            if let Some((ref vec, ref model)) = blended_vp {
                let _ = self.save_meeting_participant_voiceprint_with_model(
                    meeting_id,
                    &keep_label,
                    vec,
                    model,
                );
            }
        } else {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meeting_participants
                 SET display_name = ?3, person_id = ?4, email = COALESCE(email, ?5),
                     identification_source = 'manual', confidence = 0.99
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![
                    meeting_id,
                    speaker_label,
                    person.full_name,
                    person.id,
                    person.email,
                ],
            )?;
            conn.execute(
                "UPDATE transcript_segments
                 SET speaker_name = ?3, person_id = ?4
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, speaker_label, person.full_name, person.id],
            )?;
        }

        Ok(self.get_person_by_id(&person.id)?.unwrap_or(person))
    }

    fn capture_person_voiceprint_snapshot(
        &self,
        person_id: &str,
    ) -> Result<Option<(Option<Vec<u8>>, String, i64, f64)>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT voiceprint_blob, voiceprint_model, voiceprint_samples, voiceprint_confidence
             FROM persons WHERE id = ?1",
            params![person_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(Into::into)
    }

    fn record_speaker_merge_snapshot(
        &self,
        meeting_id: &str,
        source_label: &str,
        target_label: &str,
        target_display_override: Option<&str>,
        person_vp_before: Option<(&str, Option<(Option<Vec<u8>>, String, i64, f64)>)>,
    ) -> Result<Option<String>> {
        #[derive(serde::Serialize)]
        struct ParticipantSnapshot {
            speaker_label: String,
            display_name: String,
            person_id: Option<String>,
            email: Option<String>,
            is_self: bool,
            identification_source: String,
            confidence: f64,
            talk_time_ms: i64,
        }
        #[derive(serde::Serialize)]
        struct SegmentSnapshot {
            id: String,
            speaker_label: String,
            speaker_name: String,
            person_id: Option<String>,
        }

        let conn = self.conn.lock();
        let src_row: Option<(ParticipantSnapshot, Option<Vec<u8>>, Option<String>)> = conn
            .query_row(
                "SELECT speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms,
                        voiceprint_blob, voiceprint_model
                 FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, source_label],
                |r| {
                    Ok((
                        ParticipantSnapshot {
                            speaker_label: r.get(0)?,
                            display_name: r.get(1)?,
                            person_id: r.get(2)?,
                            email: r.get(3)?,
                            is_self: r.get::<_, i64>(4)? != 0,
                            identification_source: r.get(5)?,
                            confidence: r.get(6)?,
                            talk_time_ms: r.get(7)?,
                        },
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .optional()?;

        let tgt_row: Option<(ParticipantSnapshot, Option<Vec<u8>>, Option<String>)> = conn
            .query_row(
                "SELECT speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms,
                        voiceprint_blob, voiceprint_model
                 FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, target_label],
                |r| {
                    Ok((
                        ParticipantSnapshot {
                            speaker_label: r.get(0)?,
                            display_name: r.get(1)?,
                            person_id: r.get(2)?,
                            email: r.get(3)?,
                            is_self: r.get::<_, i64>(4)? != 0,
                            identification_source: r.get(5)?,
                            confidence: r.get(6)?,
                            talk_time_ms: r.get(7)?,
                        },
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .optional()?;

        let (Some((src_snap, src_vp_blob, src_vp_model)), Some((tgt_snap, tgt_vp_blob, tgt_vp_model))) =
            (src_row, tgt_row)
        else {
            return Ok(None);
        };

        let mut seg_stmt = conn.prepare(
            "SELECT id, speaker_label, speaker_name, person_id
             FROM transcript_segments
             WHERE meeting_id = ?1 AND (speaker_label = ?2 OR speaker_label = ?3)",
        )?;
        let seg_snaps: Vec<SegmentSnapshot> = seg_stmt
            .query_map(params![meeting_id, source_label, target_label], |r| {
                Ok(SegmentSnapshot {
                    id: r.get(0)?,
                    speaker_label: r.get(1)?,
                    speaker_name: r.get(2)?,
                    person_id: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(seg_stmt);

        let id = format!("mrg_{}", uuid::Uuid::new_v4().simple());
        let src_display = src_snap.display_name.clone();
        let tgt_display = target_display_override
            .map(|s| s.to_string())
            .unwrap_or_else(|| tgt_snap.display_name.clone());
        let src_json = serde_json::to_string(&src_snap)?;
        let tgt_json = serde_json::to_string(&tgt_snap)?;
        let segs_json = serde_json::to_string(&seg_snaps)?;

        let (target_pid, vp_existed, vp_blob, vp_model, vp_samples, vp_conf) = match person_vp_before {
            Some((pid, Some((blob, model, samples, conf)))) => {
                (Some(pid.to_string()), 1i64, blob, Some(model), samples, conf)
            }
            Some((pid, None)) => (Some(pid.to_string()), 0i64, None, None, 0i64, 0.0f64),
            None => (None, 0i64, None, None, 0i64, 0.0f64),
        };

        conn.execute(
            "INSERT INTO speaker_merge_history (
                id, meeting_id, source_label, target_label,
                source_display_name, target_display_name,
                source_participant_json, target_participant_before_json,
                source_voiceprint_blob, source_voiceprint_model,
                target_voiceprint_before_blob, target_voiceprint_before_model,
                moved_segments_json,
                target_person_id, target_person_vp_existed,
                target_person_vp_before_blob, target_person_vp_before_model,
                target_person_vp_before_samples, target_person_vp_before_confidence,
                created_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20
             )",
            params![
                id,
                meeting_id,
                source_label,
                target_label,
                src_display,
                tgt_display,
                src_json,
                tgt_json,
                src_vp_blob,
                src_vp_model,
                tgt_vp_blob,
                tgt_vp_model,
                segs_json,
                target_pid,
                vp_existed,
                vp_blob,
                vp_model,
                vp_samples,
                vp_conf,
                Utc::now().to_rfc3339(),
            ],
        )?;

        Ok(Some(id))
    }

    pub fn list_speaker_merge_history(&self, meeting_id: &str) -> Result<Vec<SpeakerMergeRecord>> {
        #[derive(serde::Deserialize)]
        struct SegLite {
            speaker_label: String,
        }

        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, meeting_id, source_label, target_label,
                    source_display_name, target_display_name,
                    moved_segments_json, created_at
             FROM speaker_merge_history
             WHERE meeting_id = ?1
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![meeting_id], |r| {
                let src_label: String = r.get(2)?;
                let segs_json: String = r.get(6)?;
                let moved_count = serde_json::from_str::<Vec<SegLite>>(&segs_json)
                    .map(|v| v.iter().filter(|s| s.speaker_label == src_label).count())
                    .unwrap_or(0);
                Ok(SpeakerMergeRecord {
                    id: r.get(0)?,
                    meeting_id: r.get(1)?,
                    source_label: src_label,
                    target_label: r.get(3)?,
                    source_display_name: r.get(4)?,
                    target_display_name: r.get(5)?,
                    segment_count: moved_count,
                    created_at: parse_dt(&r.get::<_, String>(7)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Explicitly merges two detected speaker clusters in the same meeting (`source_label` -> `target_label`).
    /// Works for merging anonymous clusters (e.g. `SPK_2` -> `SPK_1`), merging into an identified person,
    /// or merging a falsely split remote cluster into `SELF` ("Ich"). Consolidates transcript segments,
    /// sums talk time, blends cluster voiceprints, trains the target person's voiceprint if linked,
    /// and saves a lossless undo snapshot in `speaker_merge_history`.
    pub fn merge_meeting_speakers(
        &self,
        meeting_id: &str,
        source_label: &str,
        target_label: &str,
    ) -> Result<Option<MeetingDetail>> {
        if source_label.trim().is_empty()
            || target_label.trim().is_empty()
            || source_label == target_label
            || source_label == "SELF"
        {
            return self.get_meeting_detail(meeting_id);
        }

        let (src_exists, src_talk_ms, src_email): (bool, i64, Option<String>) = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT talk_time_ms, email FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                params![meeting_id, source_label],
                |r| Ok((true, r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((false, 0, None))
        };
        if !src_exists {
            return self.get_meeting_detail(meeting_id);
        }

        let target_row: Option<(String, Option<String>, bool)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT display_name, person_id, is_self FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, target_label],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
            )
            .optional()?
        };
        let Some((target_display_name, target_person_id, target_is_self)) = target_row else {
            return self.get_meeting_detail(meeting_id);
        };

        let src_vp = self.get_meeting_participant_voiceprint_with_model(meeting_id, source_label)?;
        let tgt_vp = self.get_meeting_participant_voiceprint_with_model(meeting_id, target_label)?;

        let person_vp_before = if !target_is_self {
            if let Some(ref pid) = target_person_id {
                Some((pid.as_str(), self.capture_person_voiceprint_snapshot(pid)?))
            } else {
                None
            }
        } else {
            None
        };

        // Record full lossless undo snapshot before mutating participants, segments, or person voiceprint.
        let _ = self.record_speaker_merge_snapshot(
            meeting_id,
            source_label,
            target_label,
            None,
            person_vp_before,
        );

        // If merging into an enrolled Person, teach their voiceprint profile the merged cluster's
        // acoustic centroid so future calls won't split their voice again.
        if !target_is_self {
            if let (Some(ref pid), Some((ref vec, ref model))) = (&target_person_id, &src_vp) {
                let _ = self.merge_person_voiceprint_centroid(pid, vec, model);
            }
        }

        let seg_speaker_name = if target_is_self {
            self.get_user_profile()
                .map(|p| p.display_name)
                .unwrap_or_else(|_| target_display_name.clone())
        } else {
            target_display_name.clone()
        };

        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meeting_participants
                 SET talk_time_ms = talk_time_ms + ?3,
                     email = COALESCE(email, ?4)
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![meeting_id, target_label, src_talk_ms, src_email],
            )?;
            conn.execute(
                "UPDATE transcript_segments
                 SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                 WHERE meeting_id = ?1 AND speaker_label = ?2",
                params![
                    meeting_id,
                    source_label,
                    target_label,
                    seg_speaker_name,
                    target_person_id,
                ],
            )?;
            conn.execute(
                "DELETE FROM meeting_participants
                 WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                params![meeting_id, source_label],
            )?;
        }

        if !target_is_self {
            if let Some((ref vec, ref model)) = Self::blend_cluster_voiceprints(tgt_vp, src_vp) {
                let _ = self.save_meeting_participant_voiceprint_with_model(
                    meeting_id,
                    target_label,
                    vec,
                    model,
                );
            }
        }

        self.get_meeting_detail(meeting_id)
    }

    /// Losslessly reverses a previous speaker merge (explicit or automatic), restoring the original
    /// speaker participant, transcript segment attributions, cluster voiceprints, and target person's
    /// pre-merge voiceprint centroid.
    pub fn undo_speaker_merge(
        &self,
        meeting_id: &str,
        merge_id: &str,
    ) -> Result<Option<MeetingDetail>> {
        #[derive(serde::Deserialize)]
        struct ParticipantSnapshot {
            speaker_label: String,
            display_name: String,
            person_id: Option<String>,
            email: Option<String>,
            is_self: bool,
            identification_source: String,
            confidence: f64,
            talk_time_ms: i64,
        }
        #[derive(serde::Deserialize)]
        struct SegmentSnapshot {
            id: String,
            speaker_label: String,
            speaker_name: String,
            person_id: Option<String>,
        }

        {
            let conn = self.conn.lock();
            let row: Option<(
                String,
                String,
                Option<Vec<u8>>,
                Option<String>,
                Option<Vec<u8>>,
                Option<String>,
                String,
                Option<String>,
                i64,
                Option<Vec<u8>>,
                Option<String>,
                i64,
                f64,
            )> = conn
                .query_row(
                    "SELECT source_participant_json, target_participant_before_json,
                            source_voiceprint_blob, source_voiceprint_model,
                            target_voiceprint_before_blob, target_voiceprint_before_model,
                            moved_segments_json,
                            target_person_id, target_person_vp_existed,
                            target_person_vp_before_blob, target_person_vp_before_model,
                            target_person_vp_before_samples, target_person_vp_before_confidence
                     FROM speaker_merge_history
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![merge_id, meeting_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                            r.get(8)?,
                            r.get(9)?,
                            r.get(10)?,
                            r.get(11)?,
                            r.get(12)?,
                        ))
                    },
                )
                .optional()?;

            let Some((
                src_json,
                tgt_json,
                src_vp_blob,
                src_vp_model,
                tgt_vp_blob,
                tgt_vp_model,
                segs_json,
                target_pid,
                vp_existed,
                vp_blob,
                vp_model,
                vp_samples,
                vp_conf,
            )) = row
            else {
                drop(conn);
                return self.get_meeting_detail(meeting_id);
            };

            let src_snap: ParticipantSnapshot = serde_json::from_str(&src_json)?;
            let tgt_snap: ParticipantSnapshot = serde_json::from_str(&tgt_json)?;
            let seg_snaps: Vec<SegmentSnapshot> = serde_json::from_str(&segs_json)?;

            conn.execute(
                "INSERT OR REPLACE INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms,
                    voiceprint_blob, voiceprint_model
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    meeting_id,
                    src_snap.speaker_label,
                    src_snap.display_name,
                    src_snap.person_id,
                    src_snap.email,
                    src_snap.is_self as i64,
                    src_snap.identification_source,
                    src_snap.confidence,
                    src_snap.talk_time_ms,
                    src_vp_blob,
                    src_vp_model.unwrap_or_else(|| VOICEPRINT_MODEL_DSP.to_string()),
                ],
            )?;

            conn.execute(
                "INSERT OR REPLACE INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms,
                    voiceprint_blob, voiceprint_model
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    meeting_id,
                    tgt_snap.speaker_label,
                    tgt_snap.display_name,
                    tgt_snap.person_id,
                    tgt_snap.email,
                    tgt_snap.is_self as i64,
                    tgt_snap.identification_source,
                    tgt_snap.confidence,
                    tgt_snap.talk_time_ms,
                    tgt_vp_blob,
                    tgt_vp_model.unwrap_or_else(|| VOICEPRINT_MODEL_DSP.to_string()),
                ],
            )?;

            for seg in seg_snaps {
                conn.execute(
                    "UPDATE transcript_segments
                     SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![
                        seg.id,
                        meeting_id,
                        seg.speaker_label,
                        seg.speaker_name,
                        seg.person_id,
                    ],
                )?;
            }

            if vp_existed != 0 {
                if let Some(pid) = target_pid {
                    let _ = conn.execute(
                        "UPDATE persons
                         SET voiceprint_blob = ?2,
                             voiceprint_model = ?3,
                             voiceprint_samples = ?4,
                             voiceprint_confidence = ?5
                         WHERE id = ?1",
                        params![
                            pid,
                            vp_blob,
                            vp_model.unwrap_or_else(default_voiceprint_model),
                            vp_samples,
                            vp_conf,
                        ],
                    );
                }
            }

            conn.execute(
                "DELETE FROM speaker_merge_history WHERE id = ?1 AND meeting_id = ?2",
                params![merge_id, meeting_id],
            )?;
        }

        self.get_meeting_detail(meeting_id)
    }

    /// Reassigns ONLY the specified transcript segment IDs in a meeting to a different speaker/person
    /// (or `"SELF"`), without altering any stored voiceprints. Recalculates talk times for all
    /// participants in the meeting and prunes empty auto-clustered speakers that have 0 segments left.
    pub fn reassign_transcript_segments_speaker(
        &self,
        meeting_id: &str,
        segment_ids: &[String],
        person_name: Option<&str>,
        person_email: Option<&str>,
        company: Option<&str>,
        target_speaker_label: Option<&str>,
    ) -> Result<Option<MeetingDetail>> {
        if segment_ids.is_empty() {
            return self.get_meeting_detail(meeting_id);
        }

        let target_lbl_clean = target_speaker_label
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let person_name_clean = person_name.map(str::trim).filter(|s| !s.is_empty());

        let (resolved_label, resolved_name, resolved_person_id): (String, String, Option<String>) =
            if target_lbl_clean == Some("SELF") {
                let profile = self.get_user_profile()?;
                let display_name = if profile.display_name.trim().is_empty() {
                    "Ich".to_string()
                } else {
                    profile.display_name
                };
                {
                    let conn = self.conn.lock();
                    let exists: bool = conn
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM meeting_participants WHERE meeting_id = ?1 AND speaker_label = 'SELF')",
                            params![meeting_id],
                            |r| r.get::<_, i64>(0),
                        )
                        .unwrap_or(0)
                        != 0;
                    if !exists {
                        conn.execute(
                            "INSERT INTO meeting_participants (
                                meeting_id, speaker_label, display_name, person_id, email,
                                is_self, identification_source, confidence, talk_time_ms
                             ) VALUES (?1, 'SELF', ?2, NULL, ?3, 1, 'mic_self', 1.0, 0)",
                            params![meeting_id, display_name, profile.email],
                        )?;
                    }
                }
                ("SELF".to_string(), display_name, None)
            } else if let Some(lbl) = target_lbl_clean {
                let existing: Option<(String, Option<String>)> = {
                    let conn = self.conn.lock();
                    conn.query_row(
                        "SELECT display_name, person_id FROM meeting_participants
                         WHERE meeting_id = ?1 AND speaker_label = ?2",
                        params![meeting_id, lbl],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                };
                let Some((disp, pid)) = existing else {
                    return self.get_meeting_detail(meeting_id);
                };
                (lbl.to_string(), disp, pid)
            } else if let Some(name) = person_name_clean {
                let clean_email = person_email.map(str::trim).filter(|s| !s.is_empty());
                let clean_company = company.map(str::trim).filter(|s| !s.is_empty());
                let existing_person =
                    self.find_person_by_name_or_email(name, clean_email)?;
                let person = if let Some(mut p) = existing_person {
                    p.last_seen_at = Some(Utc::now());
                    if clean_email.is_some() && p.email.is_none() {
                        p.email = clean_email.map(|s| s.to_string());
                    }
                    if clean_company.is_some() && p.company.is_none() {
                        p.company = clean_company.map(|s| s.to_string());
                    }
                    self.upsert_person(&p)?;
                    p
                } else {
                    let p = Person {
                        id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                        full_name: name.to_string(),
                        email: clean_email.map(|s| s.to_string()),
                        company: clean_company.map(|s| s.to_string()),
                        role_notes: "Aus Transkript-Abschnitt zugeordnet.".into(),
                        voiceprint_samples: 0,
                        voiceprint_confidence: 0.0,
                        voiceprint_model: default_voiceprint_model(),
                        meeting_count: 1,
                        open_commitments: vec![],
                        last_seen_at: Some(Utc::now()),
                    };
                    self.upsert_person(&p)?;
                    p
                };

                // Reuse existing participant label in this meeting for the same person if present;
                // otherwise create a fresh participant entry without touching any voiceprints.
                let existing_label: Option<String> = {
                    let conn = self.conn.lock();
                    conn.query_row(
                        "SELECT speaker_label FROM meeting_participants
                         WHERE meeting_id = ?1 AND person_id = ?2 AND is_self = 0
                         ORDER BY talk_time_ms DESC, speaker_label ASC
                         LIMIT 1",
                        params![meeting_id, person.id],
                        |r| r.get(0),
                    )
                    .optional()?
                };
                let label = if let Some(lbl) = existing_label {
                    lbl
                } else {
                    let new_lbl = format!(
                        "SPK_M_{}",
                        &uuid::Uuid::new_v4().simple().to_string()[..8]
                    );
                    let conn = self.conn.lock();
                    conn.execute(
                        "INSERT INTO meeting_participants (
                            meeting_id, speaker_label, display_name, person_id, email,
                            is_self, identification_source, confidence, talk_time_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 'manual', 0.99, 0)",
                        params![
                            meeting_id,
                            new_lbl,
                            person.full_name,
                            person.id,
                            person.email,
                        ],
                    )?;
                    new_lbl
                };
                (label, person.full_name, Some(person.id))
            } else {
                return self.get_meeting_detail(meeting_id);
            };

        {
            let conn = self.conn.lock();
            for seg_id in segment_ids {
                conn.execute(
                    "UPDATE transcript_segments
                     SET speaker_label = ?3, speaker_name = ?4, person_id = ?5
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![
                        seg_id,
                        meeting_id,
                        resolved_label,
                        resolved_name,
                        resolved_person_id,
                    ],
                )?;
            }

            // Recompute accurate talk_time_ms for all participants in this meeting
            let mut sum_stmt = conn.prepare(
                "SELECT speaker_label, COALESCE(SUM(MAX(0, end_ms - start_ms)), 0), COUNT(*)
                 FROM transcript_segments
                 WHERE meeting_id = ?1
                 GROUP BY speaker_label",
            )?;
            let mut stats: HashMap<String, (i64, i64)> = HashMap::new();
            let rows = sum_stmt.query_map(params![meeting_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
            })?;
            for r in rows.flatten() {
                stats.insert(r.0, (r.1, r.2));
            }
            drop(sum_stmt);

            let mut p_stmt = conn.prepare(
                "SELECT speaker_label, is_self, identification_source
                 FROM meeting_participants
                 WHERE meeting_id = ?1",
            )?;
            let parts: Vec<(String, bool, String)> = p_stmt
                .query_map(params![meeting_id], |r| {
                    Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(p_stmt);

            for (lbl, is_self, source) in parts {
                let (talk_ms, seg_count) = stats.get(&lbl).copied().unwrap_or((0, 0));
                if !is_self && seg_count == 0 && source == "unidentified_cluster" {
                    conn.execute(
                        "DELETE FROM meeting_participants
                         WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                        params![meeting_id, lbl],
                    )?;
                } else {
                    conn.execute(
                        "UPDATE meeting_participants
                         SET talk_time_ms = ?3
                         WHERE meeting_id = ?1 AND speaker_label = ?2",
                        params![meeting_id, lbl, talk_ms],
                    )?;
                }
            }
        }

        self.get_meeting_detail(meeting_id)
    }

    /// Clears a person's learned voiceprint embedding without deleting the person,
    /// their contact metadata, or any meeting/transcript history.
    pub fn reset_person_voiceprint(&self, person_id: &str) -> Result<Option<Person>> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE persons
                 SET voiceprint_blob = NULL,
                     voiceprint_samples = 0,
                     voiceprint_confidence = 0.0,
                     voiceprint_model = ?2
                 WHERE id = ?1",
                params![person_id, default_voiceprint_model()],
            )?;
        }
        self.get_person_by_id(person_id)
    }

    pub fn delete_person(&self, person_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "UPDATE meeting_participants SET person_id = NULL WHERE person_id = ?1",
            params![person_id],
        );
        let _ = conn.execute(
            "UPDATE transcript_segments SET person_id = NULL WHERE person_id = ?1",
            params![person_id],
        );
        let affected = conn.execute("DELETE FROM persons WHERE id = ?1", params![person_id])?;
        Ok(affected > 0)
    }

    pub fn add_meeting_participant(
        &self,
        meeting_id: &str,
        display_name: &str,
        email: Option<&str>,
        company: Option<&str>,
        existing_person_id: Option<&str>,
    ) -> Result<Option<MeetingDetail>> {
        let clean_name = display_name.trim();
        if clean_name.is_empty() {
            return self.get_meeting_detail(meeting_id);
        }
        let clean_email = email
            .map(|e| e.trim())
            .filter(|e| !e.is_empty())
            .map(|e| e.to_string());
        let clean_company = company
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .map(|c| c.to_string());

        let matched = match existing_person_id {
            Some(pid) if !pid.trim().is_empty() => self.get_person_by_id(pid.trim())?,
            _ => None,
        };
        let matched = match matched {
            Some(p) => Some(p),
            None => self.find_person_by_name_or_email(clean_name, clean_email.as_deref())?,
        };

        let person = if let Some(mut p) = matched {
            p.last_seen_at = Some(Utc::now());
            if clean_email.is_some() && p.email.is_none() {
                p.email = clean_email.clone();
            }
            if clean_company.is_some() && p.company.is_none() {
                p.company = clean_company.clone();
            }
            self.upsert_person(&p)?;
            p
        } else {
            let p = Person {
                id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                full_name: clean_name.to_string(),
                email: clean_email.clone(),
                company: clean_company.clone(),
                role_notes: "Manuell als Meeting-Teilnehmer hinzugefügt.".into(),
                voiceprint_samples: 0,
                voiceprint_confidence: 0.0,
                voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
                meeting_count: 1,
                open_commitments: vec![],
                last_seen_at: Some(Utc::now()),
            };
            self.upsert_person(&p)?;
            p
        };

        let speaker_label = format!("MAN_{}", &person.id[..person.id.len().min(12)]);
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 'manual', 1.0, 0)
                 ON CONFLICT(meeting_id, speaker_label) DO UPDATE SET
                    display_name = excluded.display_name,
                    person_id = excluded.person_id,
                    email = COALESCE(excluded.email, meeting_participants.email)",
                params![
                    meeting_id,
                    speaker_label,
                    person.full_name,
                    person.id,
                    person.email,
                ],
            )?;
        }
        self.get_meeting_detail(meeting_id)
    }

    pub fn remove_meeting_participant(
        &self,
        meeting_id: &str,
        speaker_label: &str,
    ) -> Result<Option<MeetingDetail>> {
        if speaker_label == "SELF" {
            return self.get_meeting_detail(meeting_id);
        }
        {
            let conn = self.conn.lock();
            conn.execute(
                "DELETE FROM meeting_participants WHERE meeting_id = ?1 AND speaker_label = ?2 AND is_self = 0",
                params![meeting_id, speaker_label],
            )?;
        }
        self.get_meeting_detail(meeting_id)
    }

    // -------------------------------------------------------------------------
    // Meetings, Transcripts & Screen-Sharing Frames
    // -------------------------------------------------------------------------

    pub fn save_meeting(&self, meeting: &Meeting) -> Result<()> {
        let actions_json = serde_json::to_string(&meeting.action_items)?;
        let ended_str = meeting.ended_at.map(|d| d.to_rfc3339());
        let should_index = !meeting.executive_summary.is_empty()
            || !meeting.enhanced_markdown.is_empty()
            || !meeting.raw_user_notes.is_empty();
        let index_pre = if should_index {
            let clean_notes = strip_inline_data_images(&meeting.raw_user_notes);
            let body = format!(
                "{}\n{}\n{}",
                meeting.executive_summary, meeting.enhanced_markdown, clean_notes
            );
            let snippet = if !meeting.executive_summary.is_empty() {
                meeting.executive_summary.clone()
            } else {
                clean_notes.chars().take(220).collect()
            };
            let combined = format!("{}\n{body}", meeting.title);
            let emb_blob = encode_f32_vec(&embed_text_local_256(&combined));
            let meta_str = serde_json::to_string(&serde_json::json!({
                "meeting_id": meeting.id,
                "app": meeting.detected_app
            }))?;
            Some((body, snippet, emb_blob, meta_str))
        } else {
            None
        };
        let series_key = compute_series_key(&meeting.title);

        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO meetings (
                id, title, calendar_event_id, detected_app, project_tag,
                started_at, ended_at, status, template_id, prep_brief,
                raw_user_notes, executive_summary, enhanced_markdown, action_items_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                detected_app = excluded.detected_app,
                project_tag = excluded.project_tag,
                ended_at = excluded.ended_at,
                status = excluded.status,
                template_id = excluded.template_id,
                prep_brief = excluded.prep_brief,
                raw_user_notes = excluded.raw_user_notes,
                executive_summary = excluded.executive_summary,
                enhanced_markdown = excluded.enhanced_markdown,
                action_items_json = excluded.action_items_json",
            params![
                meeting.id,
                meeting.title,
                meeting.calendar_event_id,
                meeting.detected_app,
                meeting.project_tag,
                meeting.started_at.to_rfc3339(),
                ended_str,
                meeting.status.as_str(),
                meeting.template_id,
                meeting.prep_brief,
                meeting.raw_user_notes,
                meeting.executive_summary,
                meeting.enhanced_markdown,
                actions_json,
            ],
        )?;

        {
            let mut p_stmt = tx.prepare_cached(
                "INSERT INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(meeting_id, speaker_label) DO UPDATE SET
                    display_name = excluded.display_name,
                    person_id = COALESCE(excluded.person_id, meeting_participants.person_id),
                    email = COALESCE(excluded.email, meeting_participants.email),
                    identification_source = excluded.identification_source,
                    confidence = excluded.confidence,
                    talk_time_ms = excluded.talk_time_ms",
            )?;
            for part in &meeting.participants {
                p_stmt.execute(params![
                    meeting.id,
                    part.speaker_label,
                    part.display_name,
                    part.person_id,
                    part.email,
                    part.is_self as i64,
                    part.identification_source.as_str(),
                    part.confidence,
                    part.talk_time_ms as i64,
                ])?;
            }
        }

        // Persist explicit folder links
        {
            let mut fl_stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
            )?;
            for fid in &meeting.folder_ids {
                let _ = fl_stmt.execute(params![meeting.id, fid]);
            }

            // Auto-link any folder whose auto_series_keys contains this meeting's recurring series_key
            if let Some(skey) = series_key {
                let mut f_stmt = tx.prepare("SELECT id, auto_series_keys_json FROM meeting_folders")?;
                let folder_rules: Vec<(String, Vec<String>)> = f_stmt
                    .query_map([], |r| {
                        let id: String = r.get(0)?;
                        let json_str: String = r.get(1)?;
                        let keys: Vec<String> = serde_json::from_str(&json_str).unwrap_or_default();
                        Ok((id, keys))
                    })?
                    .filter_map(|r| r.ok())
                    .collect();
                for (fid, keys) in folder_rules {
                    if keys.iter().any(|k| k.eq_ignore_ascii_case(&skey)) {
                        let _ = fl_stmt.execute(params![meeting.id, fid]);
                    }
                }
            }
        }

        if let Some((body, snippet, emb_blob, meta_str)) = index_pre {
            index_memory_document_precomputed_in_conn(
                &tx,
                &format!("meeting:{}", meeting.id),
                "meeting",
                &meeting.title,
                &body,
                &snippet,
                meeting.started_at,
                meeting.project_tag.as_deref(),
                &meta_str,
                &emb_blob,
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn reindex_meeting_summary_by_id(&self, meeting_id: &str) -> Result<()> {
        let row: Option<(String, String, Option<String>, DateTime<Utc>, String, String, String)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT title, detected_app, project_tag, started_at,
                        raw_user_notes, executive_summary, enhanced_markdown
                 FROM meetings WHERE id = ?1",
                params![meeting_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        parse_dt(&r.get::<_, String>(3)?),
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?
        };
        let Some((title, detected_app, project_tag, started_at, raw_notes, exec_summary, enhanced_md)) =
            row
        else {
            return Ok(());
        };
        if exec_summary.is_empty() && enhanced_md.is_empty() && raw_notes.is_empty() {
            return Ok(());
        }
        let clean_notes = strip_inline_data_images(&raw_notes);
        let body = format!("{exec_summary}\n{enhanced_md}\n{clean_notes}");
        let snippet = if !exec_summary.is_empty() {
            exec_summary
        } else {
            clean_notes.chars().take(220).collect()
        };
        self.index_memory_document(
            &format!("meeting:{meeting_id}"),
            "meeting",
            &title,
            &body,
            &snippet,
            started_at,
            project_tag.as_deref(),
            &serde_json::json!({ "meeting_id": meeting_id, "app": detected_app }),
        )
    }

    pub fn update_meeting_user_notes(&self, meeting_id: &str, raw_notes: &str) -> Result<()> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings SET raw_user_notes = ?2 WHERE id = ?1",
                params![meeting_id, raw_notes],
            )?;
        }
        self.reindex_meeting_summary_by_id(meeting_id)?;
        Ok(())
    }

    pub fn ensure_note_revision_backfill(&self, meeting_id: &str) -> Result<()> {
        let existing_count: i64 = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT COUNT(*) FROM meeting_note_revisions WHERE meeting_id = ?1",
                params![meeting_id],
                |r| r.get(0),
            )?
        };
        if existing_count > 0 {
            return Ok(());
        }
        let snapshot: Option<(String, String, String, DateTime<Utc>)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT enhanced_markdown, executive_summary, template_id, COALESCE(ended_at, started_at)
                 FROM meetings WHERE id = ?1",
                params![meeting_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        parse_dt(&r.get::<_, String>(3)?),
                    ))
                },
            )
            .optional()?
        };
        if let Some((md, summary, tpl_id, ts)) = snapshot {
            if !md.trim().is_empty() {
                let _ = self.record_meeting_note_revision_at(
                    meeting_id,
                    &md,
                    &summary,
                    &tpl_id,
                    "Bestehende Version",
                    "enhance",
                    None,
                    ts,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_meeting_note_revision(
        &self,
        meeting_id: &str,
        enhanced_markdown: &str,
        executive_summary: &str,
        template_id: &str,
        provider_model: &str,
        trigger_kind: &str,
        trigger_note: Option<&str>,
    ) -> Result<Option<MeetingNoteRevision>> {
        self.record_meeting_note_revision_at(
            meeting_id,
            enhanced_markdown,
            executive_summary,
            template_id,
            provider_model,
            trigger_kind,
            trigger_note,
            Utc::now(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_meeting_note_revision_at(
        &self,
        meeting_id: &str,
        enhanced_markdown: &str,
        executive_summary: &str,
        template_id: &str,
        provider_model: &str,
        trigger_kind: &str,
        trigger_note: Option<&str>,
        created_at: DateTime<Utc>,
    ) -> Result<Option<MeetingNoteRevision>> {
        if enhanced_markdown.trim().is_empty() {
            return Ok(None);
        }
        let conn = self.conn.lock();
        let latest: Option<(String, u32, String, String, String, DateTime<Utc>)> = conn
            .query_row(
                "SELECT id, version_number, enhanced_markdown, provider_model, trigger_kind, created_at
                 FROM meeting_note_revisions
                 WHERE meeting_id = ?1
                 ORDER BY version_number DESC
                 LIMIT 1",
                params![meeting_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u32,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        parse_dt(&r.get::<_, String>(5)?),
                    ))
                },
            )
            .optional()?;

        if let Some((latest_id, latest_ver, latest_md, latest_prov, latest_kind, latest_ts)) = latest {
            // Skip exact no-op saves
            if latest_md.trim() == enhanced_markdown.trim()
                && (trigger_kind == "manual_edit"
                    || (latest_prov == provider_model && latest_kind == trigger_kind))
            {
                return Ok(None);
            }
            // Collapse rapid debounced manual typing saves within 12s into the active edit revision
            if trigger_kind == "manual_edit"
                && latest_kind == "manual_edit"
                && (created_at - latest_ts).num_seconds().abs() <= 12
            {
                conn.execute(
                    "UPDATE meeting_note_revisions
                     SET enhanced_markdown = ?2, executive_summary = ?3, created_at = ?4
                     WHERE id = ?1",
                    params![
                        latest_id,
                        enhanced_markdown,
                        executive_summary,
                        created_at.to_rfc3339(),
                    ],
                )?;
                return Ok(Some(MeetingNoteRevision {
                    id: latest_id,
                    meeting_id: meeting_id.to_string(),
                    version_number: latest_ver,
                    enhanced_markdown: enhanced_markdown.to_string(),
                    executive_summary: executive_summary.to_string(),
                    template_id: template_id.to_string(),
                    provider_model: provider_model.to_string(),
                    trigger_kind: trigger_kind.to_string(),
                    trigger_note: trigger_note.map(|s| s.to_string()),
                    created_at,
                }));
            }
            let next_ver = latest_ver + 1;
            let rev = MeetingNoteRevision {
                id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
                meeting_id: meeting_id.to_string(),
                version_number: next_ver,
                enhanced_markdown: enhanced_markdown.to_string(),
                executive_summary: executive_summary.to_string(),
                template_id: template_id.to_string(),
                provider_model: provider_model.to_string(),
                trigger_kind: trigger_kind.to_string(),
                trigger_note: trigger_note.map(|s| s.to_string()),
                created_at,
            };
            conn.execute(
                "INSERT INTO meeting_note_revisions (
                    id, meeting_id, version_number, enhanced_markdown, executive_summary,
                    template_id, provider_model, trigger_kind, trigger_note, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    rev.id,
                    rev.meeting_id,
                    rev.version_number as i64,
                    rev.enhanced_markdown,
                    rev.executive_summary,
                    rev.template_id,
                    rev.provider_model,
                    rev.trigger_kind,
                    rev.trigger_note,
                    rev.created_at.to_rfc3339(),
                ],
            )?;
            return Ok(Some(rev));
        }

        let rev = MeetingNoteRevision {
            id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: meeting_id.to_string(),
            version_number: 1,
            enhanced_markdown: enhanced_markdown.to_string(),
            executive_summary: executive_summary.to_string(),
            template_id: template_id.to_string(),
            provider_model: provider_model.to_string(),
            trigger_kind: trigger_kind.to_string(),
            trigger_note: trigger_note.map(|s| s.to_string()),
            created_at,
        };
        conn.execute(
            "INSERT INTO meeting_note_revisions (
                id, meeting_id, version_number, enhanced_markdown, executive_summary,
                template_id, provider_model, trigger_kind, trigger_note, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rev.id,
                rev.meeting_id,
                rev.version_number as i64,
                rev.enhanced_markdown,
                rev.executive_summary,
                rev.template_id,
                rev.provider_model,
                rev.trigger_kind,
                rev.trigger_note,
                rev.created_at.to_rfc3339(),
            ],
        )?;
        Ok(Some(rev))
    }

    pub fn list_meeting_note_revisions(&self, meeting_id: &str) -> Result<Vec<MeetingNoteRevision>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, meeting_id, version_number, enhanced_markdown, executive_summary,
                    template_id, provider_model, trigger_kind, trigger_note, created_at
             FROM meeting_note_revisions
             WHERE meeting_id = ?1
             ORDER BY version_number DESC",
        )?;
        let rows = stmt
            .query_map(params![meeting_id], |r| {
                Ok(MeetingNoteRevision {
                    id: r.get(0)?,
                    meeting_id: r.get(1)?,
                    version_number: r.get::<_, i64>(2)? as u32,
                    enhanced_markdown: r.get(3)?,
                    executive_summary: r.get(4)?,
                    template_id: r.get(5)?,
                    provider_model: r.get(6)?,
                    trigger_kind: r.get(7)?,
                    trigger_note: r.get(8)?,
                    created_at: parse_dt(&r.get::<_, String>(9)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn restore_meeting_note_revision(
        &self,
        meeting_id: &str,
        revision_id: &str,
    ) -> Result<Option<MeetingDetail>> {
        let target: Option<MeetingNoteRevision> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT id, meeting_id, version_number, enhanced_markdown, executive_summary,
                        template_id, provider_model, trigger_kind, trigger_note, created_at
                 FROM meeting_note_revisions
                 WHERE meeting_id = ?1 AND id = ?2",
                params![meeting_id, revision_id],
                |r| {
                    Ok(MeetingNoteRevision {
                        id: r.get(0)?,
                        meeting_id: r.get(1)?,
                        version_number: r.get::<_, i64>(2)? as u32,
                        enhanced_markdown: r.get(3)?,
                        executive_summary: r.get(4)?,
                        template_id: r.get(5)?,
                        provider_model: r.get(6)?,
                        trigger_kind: r.get(7)?,
                        trigger_note: r.get(8)?,
                        created_at: parse_dt(&r.get::<_, String>(9)?),
                    })
                },
            )
            .optional()?
        };
        let Some(rev) = target else {
            return Ok(None);
        };

        self.ensure_note_revision_backfill(meeting_id)?;
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings
                 SET enhanced_markdown = ?2,
                     executive_summary = CASE WHEN ?3 != '' THEN ?3 ELSE executive_summary END,
                     template_id = CASE WHEN ?4 != '' THEN ?4 ELSE template_id END
                 WHERE id = ?1",
                params![
                    meeting_id,
                    rev.enhanced_markdown,
                    rev.executive_summary,
                    rev.template_id
                ],
            )?;
        }
        let restore_note = format!("Wiederhergestellt aus v{}", rev.version_number);
        let _ = self.record_meeting_note_revision(
            meeting_id,
            &rev.enhanced_markdown,
            &rev.executive_summary,
            &rev.template_id,
            &rev.provider_model,
            "restore",
            Some(&restore_note),
        )?;
        self.reindex_meeting_summary_by_id(meeting_id)?;
        self.get_meeting_detail(meeting_id)
    }

    pub fn update_meeting_enhanced_markdown(
        &self,
        meeting_id: &str,
        enhanced_markdown: &str,
    ) -> Result<Option<MeetingDetail>> {
        self.ensure_note_revision_backfill(meeting_id)?;
        let exec_summary = enhanced_markdown
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        let template_id = {
            let conn = self.conn.lock();
            let tpl = conn
                .query_row(
                    "SELECT template_id FROM meetings WHERE id = ?1",
                    params![meeting_id],
                    |r| r.get::<_, String>(0),
                )
                .unwrap_or_else(|_| "general".to_string());
            conn.execute(
                "UPDATE meetings SET enhanced_markdown = ?2, executive_summary = CASE WHEN ?3 != '' THEN ?3 ELSE executive_summary END WHERE id = ?1",
                params![meeting_id, enhanced_markdown, exec_summary],
            )?;
            tpl
        };
        let _ = self.record_meeting_note_revision(
            meeting_id,
            enhanced_markdown,
            &exec_summary,
            &template_id,
            "Manuelle Bearbeitung",
            "manual_edit",
            None,
        )?;
        self.reindex_meeting_summary_by_id(meeting_id)?;
        self.get_meeting_detail(meeting_id)
    }

    pub fn update_meeting_template_id(
        &self,
        meeting_id: &str,
        template_id: &str,
    ) -> Result<Option<MeetingDetail>> {
        let clean = template_id.trim();
        if !clean.is_empty() {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings SET template_id = ?2 WHERE id = ?1",
                params![meeting_id, clean],
            )?;
        }
        self.get_meeting_detail(meeting_id)
    }

    pub fn update_meeting_title(&self, meeting_id: &str, title: &str) -> Result<()> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings SET title = ?2 WHERE id = ?1",
                params![meeting_id, trimmed],
            )?;
        }
        self.reindex_meeting_summary_by_id(meeting_id)?;
        Ok(())
    }

    pub fn delete_meeting(&self, meeting_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let thread_id = format!("meeting:{meeting_id}");

        let mut doc_ids: Vec<String> = Vec::new();
        {
            let mut stmt =
                tx.prepare_cached("SELECT id FROM transcript_segments WHERE meeting_id = ?1")?;
            for id in stmt
                .query_map(params![meeting_id], |r| r.get::<_, String>(0))?
                .filter_map(|r| r.ok())
            {
                doc_ids.push(format!("transcript:{id}"));
            }
        }
        {
            let mut stmt =
                tx.prepare_cached("SELECT id FROM screenshare_frames WHERE meeting_id = ?1")?;
            for id in stmt
                .query_map(params![meeting_id], |r| r.get::<_, String>(0))?
                .filter_map(|r| r.ok())
            {
                doc_ids.push(format!("screenshare:{id}"));
            }
        }
        doc_ids.push(format!("meeting:{meeting_id}"));

        delete_memory_docs_in_conn(&tx, &doc_ids)?;

        let _ = tx.execute("DELETE FROM chat_messages WHERE thread_id = ?1", params![thread_id]);
        let _ = tx.execute("DELETE FROM chat_messages WHERE meeting_id = ?1", params![meeting_id]);
        let _ = tx.execute("DELETE FROM transcript_segments WHERE meeting_id = ?1", params![meeting_id]);
        let _ = tx.execute("DELETE FROM screenshare_frames WHERE meeting_id = ?1", params![meeting_id]);
        let _ = tx.execute("DELETE FROM meeting_participants WHERE meeting_id = ?1", params![meeting_id]);
        let _ = tx.execute("DELETE FROM meeting_folder_links WHERE meeting_id = ?1", params![meeting_id]);
        let _ = tx.execute("DELETE FROM meeting_note_revisions WHERE meeting_id = ?1", params![meeting_id]);
        let _ = tx.execute("DELETE FROM speaker_merge_history WHERE meeting_id = ?1", params![meeting_id]);
        let affected = tx.execute("DELETE FROM meetings WHERE id = ?1", params![meeting_id])?;
        tx.commit()?;
        Ok(affected > 0)
    }

    /// Atomically replaces all system-audio (`channel = 'system'`) transcript segments and
    /// auto-clustered remote participants for a meeting after recording-wide neural diarization.
    /// Preserves all microphone (`SELF`) segments and manually/calendar-added participants.
    pub fn replace_system_transcript_segments(
        &self,
        meeting_id: &str,
        new_segments: &[TranscriptSegment],
        remote_participants: &[MeetingParticipant],
    ) -> Result<()> {
        self.replace_system_transcript_segments_from(
            meeting_id,
            0,
            new_segments,
            remote_participants,
        )
    }

    /// Replaces only system-audio transcript segments starting at or after `from_start_ms`
    /// (`from_start_ms == 0` replaces the whole recording; `from_start_ms > 0` preserves every
    /// segment and participant from earlier recording sessions when resuming a meeting!).
    /// Recalculates exact cumulative `talk_time_ms` per speaker across the entire meeting.
    pub fn replace_system_transcript_segments_from(
        &self,
        meeting_id: &str,
        from_start_ms: u64,
        new_segments: &[TranscriptSegment],
        remote_participants: &[MeetingParticipant],
    ) -> Result<()> {
        let now = Utc::now();
        let precomputed = prepare_transcript_index_batch(new_segments)?;
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let old_doc_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM transcript_segments
                 WHERE meeting_id = ?1 AND channel = 'system' AND start_ms >= ?2",
            )?;
            let rows = stmt
                .query_map(params![meeting_id, from_start_ms as i64], |r| {
                    r.get::<_, String>(0)
                })?
                .filter_map(|r| r.ok())
                .map(|sid| format!("transcript:{sid}"))
                .collect();
            rows
        };
        delete_memory_docs_in_conn(&tx, &old_doc_ids)?;
        tx.execute(
            "DELETE FROM transcript_segments
             WHERE meeting_id = ?1 AND channel = 'system' AND start_ms >= ?2",
            params![meeting_id, from_start_ms as i64],
        )?;
        // Only remove stale auto-clustered participants on a fresh (from_start_ms == 0) pass.
        // When resuming an existing meeting, preserve all prior-session participants cleanly!
        if from_start_ms == 0 {
            tx.execute(
                "DELETE FROM meeting_participants
                 WHERE meeting_id = ?1
                   AND is_self = 0
                   AND identification_source NOT IN ('manual', 'calendar_prior')",
                params![meeting_id],
            )?;
        }
        {
            let mut p_stmt = tx.prepare_cached(
                "INSERT INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8)
                 ON CONFLICT(meeting_id, speaker_label) DO UPDATE SET
                    display_name = CASE
                        WHEN meeting_participants.identification_source IN ('manual', 'voiceprint', 'calendar_prior')
                             AND excluded.identification_source = 'unidentified_cluster'
                        THEN meeting_participants.display_name
                        ELSE excluded.display_name
                    END,
                    person_id = COALESCE(excluded.person_id, meeting_participants.person_id),
                    email = COALESCE(excluded.email, meeting_participants.email),
                    identification_source = CASE
                        WHEN meeting_participants.identification_source IN ('manual', 'voiceprint', 'calendar_prior')
                             AND excluded.identification_source = 'unidentified_cluster'
                        THEN meeting_participants.identification_source
                        ELSE excluded.identification_source
                    END,
                    confidence = MAX(meeting_participants.confidence, excluded.confidence),
                    talk_time_ms = CASE
                        WHEN ?9 > 0 THEN meeting_participants.talk_time_ms + excluded.talk_time_ms
                        ELSE excluded.talk_time_ms
                    END",
            )?;
            for part in remote_participants {
                if part.is_self {
                    continue;
                }
                p_stmt.execute(params![
                    meeting_id,
                    part.speaker_label,
                    part.display_name,
                    part.person_id,
                    part.email,
                    part.identification_source.as_str(),
                    part.confidence,
                    part.talk_time_ms as i64,
                    from_start_ms as i64,
                ])?;
            }
        }
        write_precomputed_segments_in_tx(&tx, new_segments, &precomputed, now)?;
        // Recalculate exact cumulative talk_time_ms from all persisted segments for this meeting
        tx.execute(
            "UPDATE meeting_participants
             SET talk_time_ms = COALESCE(
                 (SELECT SUM(MAX(0, ts.end_ms - ts.start_ms))
                  FROM transcript_segments ts
                  WHERE ts.meeting_id = meeting_participants.meeting_id
                    AND ts.speaker_label = meeting_participants.speaker_label),
                 talk_time_ms
             )
             WHERE meeting_id = ?1",
            params![meeting_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces Microphone-channel transcript segments from `from_start_ms` onwards (preserving
    /// System segments and earlier resume sessions) and recalculates cumulative talk time.
    pub fn replace_mic_transcript_segments_from(
        &self,
        meeting_id: &str,
        from_start_ms: u64,
        new_segments: &[TranscriptSegment],
    ) -> Result<()> {
        let now = Utc::now();
        let precomputed = prepare_transcript_index_batch(new_segments)?;
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let old_doc_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM transcript_segments
                 WHERE meeting_id = ?1 AND channel = 'mic' AND start_ms >= ?2",
            )?;
            let rows = stmt
                .query_map(params![meeting_id, from_start_ms as i64], |r| {
                    r.get::<_, String>(0)
                })?
                .filter_map(|r| r.ok())
                .map(|sid| format!("transcript:{sid}"))
                .collect();
            rows
        };
        delete_memory_docs_in_conn(&tx, &old_doc_ids)?;
        tx.execute(
            "DELETE FROM transcript_segments
             WHERE meeting_id = ?1 AND channel = 'mic' AND start_ms >= ?2",
            params![meeting_id, from_start_ms as i64],
        )?;
        write_precomputed_segments_in_tx(&tx, new_segments, &precomputed, now)?;
        tx.execute(
            "UPDATE meeting_participants
             SET talk_time_ms = COALESCE(
                 (SELECT SUM(MAX(0, ts.end_ms - ts.start_ms))
                  FROM transcript_segments ts
                  WHERE ts.meeting_id = meeting_participants.meeting_id
                    AND ts.speaker_label = meeting_participants.speaker_label),
                 talk_time_ms
             )
             WHERE meeting_id = ?1",
            params![meeting_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts and indexes a batch of transcript segments inside a single SQLite transaction
    /// (100x+ faster than per-segment autocommits for bulk imports and post-recording rebuilds).
    pub fn insert_transcript_segments_batch(&self, segments: &[TranscriptSegment]) -> Result<()> {
        if segments.is_empty() {
            return Ok(());
        }
        let now = Utc::now();
        let precomputed = prepare_transcript_index_batch(segments)?;
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        write_precomputed_segments_in_tx(&tx, segments, &precomputed, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn insert_transcript_segment(&self, seg: &TranscriptSegment) -> Result<()> {
        self.insert_transcript_segments_batch(std::slice::from_ref(seg))
    }

    /// Updates only the text of existing transcript segments (preserving IDs, speakers, channels,
    /// timestamps, and voiceprint assignments) and refreshes their hybrid search index entries.
    pub fn update_transcript_segment_texts(
        &self,
        meeting_id: &str,
        updates: &[(String, String)],
    ) -> Result<usize> {
        if updates.is_empty() {
            return Ok(0);
        }
        let now = Utc::now();
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let mut updated_count = 0usize;
        for (seg_id, new_text) in updates {
            let trimmed = new_text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let meta: Option<(String, i64, String)> = tx
                .query_row(
                    "SELECT speaker_name, start_ms, text FROM transcript_segments
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![seg_id, meeting_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            if let Some((speaker_name, start_ms, prev_text)) = meta {
                if prev_text.trim() == trimmed {
                    continue;
                }
                tx.execute(
                    "UPDATE transcript_segments SET text = ?1 WHERE id = ?2 AND meeting_id = ?3",
                    params![trimmed, seg_id, meeting_id],
                )?;
                index_memory_document_in_conn(
                    &tx,
                    &format!("transcript:{seg_id}"),
                    "transcript",
                    &format!("{speaker_name} (Meeting-Zitat)"),
                    trimmed,
                    &format!("{speaker_name}: {trimmed}"),
                    now,
                    None,
                    &serde_json::json!({
                        "meeting_id": meeting_id,
                        "speaker": speaker_name,
                        "start_ms": start_ms.max(0) as u64
                    }),
                )?;
                updated_count += 1;
            }
        }
        tx.commit()?;
        Ok(updated_count)
    }

    pub fn insert_screenshare_frame(&self, frame: &ScreenShareFrame) -> Result<()> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT OR REPLACE INTO screenshare_frames (
                    id, meeting_id, captured_at_ms, presenter_name, dhash_hex,
                    image_data_url, ocr_text, slide_title
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    frame.id,
                    frame.meeting_id,
                    frame.captured_at_ms as i64,
                    frame.presenter_name,
                    frame.dhash_hex,
                    frame.image_data_url,
                    frame.ocr_text,
                    frame.slide_title,
                ],
            )?;
        }
        self.index_memory_document(
            &format!("screenshare:{}", frame.id),
            "screenshare",
            &frame.slide_title,
            &frame.ocr_text,
            &frame.ocr_text.chars().take(240).collect::<String>(),
            Utc::now(),
            None,
            &serde_json::json!({
                "meeting_id": frame.meeting_id,
                "captured_at_ms": frame.captured_at_ms,
                "presenter": frame.presenter_name,
            }),
        )?;
        Ok(())
    }

    pub fn list_meetings(&self) -> Result<Vec<Meeting>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, title, calendar_event_id, detected_app, project_tag,
                    started_at, ended_at, status, template_id, prep_brief,
                    raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                    (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                    (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id),
                    (SELECT MAX(end_ms) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id)
             FROM meetings
             ORDER BY started_at DESC",
        )?;

        let mut meetings: Vec<Meeting> = stmt
            .query_map([], |row| {
                let started_at = parse_dt(&row.get::<_, String>(5)?);
                let ended_str: Option<String> = row.get(6)?;
                let ended_at = ended_str.map(|s| parse_dt(&s));
                let actions_str: String = row.get(13)?;
                let title: String = row.get(1)?;
                let series_key = compute_series_key(&title);
                let max_tr_end_ms: Option<i64> = row.get(16)?;
                let duration_ms = compute_meeting_duration_ms(started_at, ended_at, max_tr_end_ms);
                Ok(Meeting {
                    id: row.get(0)?,
                    title,
                    calendar_event_id: row.get(2)?,
                    detected_app: row.get(3)?,
                    project_tag: row.get(4)?,
                    started_at,
                    ended_at,
                    status: MeetingStatus::from_str(&row.get::<_, String>(7)?),
                    template_id: row.get(8)?,
                    prep_brief: row.get(9)?,
                    raw_user_notes: row.get(10)?,
                    executive_summary: row.get(11)?,
                    enhanced_markdown: row.get(12)?,
                    action_items: serde_json::from_str(&actions_str).unwrap_or_default(),
                    participants: Vec::new(),
                    transcript_count: row.get::<_, i64>(14)? as usize,
                    screenshare_count: row.get::<_, i64>(15)? as usize,
                    folder_ids: Vec::new(),
                    series_key,
                    duration_ms,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        // Bulk-load participants and folder links in 2 queries instead of 2*N queries!
        let mut participants_by_meeting: HashMap<String, Vec<MeetingParticipant>> = HashMap::new();
        {
            let mut p_stmt = conn.prepare(
                "SELECT meeting_id, speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms
                 FROM meeting_participants
                 ORDER BY is_self DESC, talk_time_ms DESC",
            )?;
            let rows = p_stmt.query_map([], |row| {
                let mid: String = row.get(0)?;
                Ok((
                    mid,
                    MeetingParticipant {
                        speaker_label: row.get(1)?,
                        display_name: row.get(2)?,
                        person_id: row.get(3)?,
                        email: row.get(4)?,
                        is_self: row.get::<_, i64>(5)? != 0,
                        identification_source: IdentificationSource::from_str(
                            &row.get::<_, String>(6)?,
                        ),
                        confidence: row.get(7)?,
                        talk_time_ms: row.get::<_, i64>(8)? as u64,
                    },
                ))
            })?;
            for pair in rows.filter_map(|r| r.ok()) {
                participants_by_meeting
                    .entry(pair.0)
                    .or_default()
                    .push(pair.1);
            }
        }

        let mut folders_by_meeting: HashMap<String, Vec<String>> = HashMap::new();
        {
            let mut fl_stmt =
                conn.prepare("SELECT meeting_id, folder_id FROM meeting_folder_links")?;
            let rows = fl_stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for pair in rows.filter_map(|r| r.ok()) {
                folders_by_meeting.entry(pair.0).or_default().push(pair.1);
            }
        }

        for m in &mut meetings {
            if let Some(parts) = participants_by_meeting.remove(&m.id) {
                m.participants = parts;
            }
            if let Some(fids) = folders_by_meeting.remove(&m.id) {
                m.folder_ids = fids;
            }
        }
        Ok(meetings)
    }

    pub fn get_meeting_by_id(&self, meeting_id: &str) -> Result<Option<Meeting>> {
        let conn = self.conn.lock();
        let mut meeting = match conn
            .query_row(
                "SELECT id, title, calendar_event_id, detected_app, project_tag,
                        started_at, ended_at, status, template_id, prep_brief,
                        raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                        (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id),
                        (SELECT MAX(end_ms) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id)
                 FROM meetings
                 WHERE id = ?1",
                params![meeting_id],
                |row| {
                    let started_at = parse_dt(&row.get::<_, String>(5)?);
                    let ended_str: Option<String> = row.get(6)?;
                    let ended_at = ended_str.map(|s| parse_dt(&s));
                    let actions_str: String = row.get(13)?;
                    let title: String = row.get(1)?;
                    let series_key = compute_series_key(&title);
                    let max_tr_end_ms: Option<i64> = row.get(16)?;
                    let duration_ms =
                        compute_meeting_duration_ms(started_at, ended_at, max_tr_end_ms);
                    Ok(Meeting {
                        id: row.get(0)?,
                        title,
                        calendar_event_id: row.get(2)?,
                        detected_app: row.get(3)?,
                        project_tag: row.get(4)?,
                        started_at,
                        ended_at,
                        status: MeetingStatus::from_str(&row.get::<_, String>(7)?),
                        template_id: row.get(8)?,
                        prep_brief: row.get(9)?,
                        raw_user_notes: row.get(10)?,
                        executive_summary: row.get(11)?,
                        enhanced_markdown: row.get(12)?,
                        action_items: serde_json::from_str(&actions_str).unwrap_or_default(),
                        participants: Vec::new(),
                        transcript_count: row.get::<_, i64>(14)? as usize,
                        screenshare_count: row.get::<_, i64>(15)? as usize,
                        folder_ids: Vec::new(),
                        series_key,
                        duration_ms,
                    })
                },
            )
            .optional()?
        {
            Some(m) => m,
            None => return Ok(None),
        };

        let mut p_stmt = conn.prepare(
            "SELECT speaker_label, display_name, person_id, email, is_self,
                    identification_source, confidence, talk_time_ms
             FROM meeting_participants
             WHERE meeting_id = ?1
             ORDER BY is_self DESC, talk_time_ms DESC",
        )?;
        meeting.participants = p_stmt
            .query_map(params![meeting_id], |row| {
                Ok(MeetingParticipant {
                    speaker_label: row.get(0)?,
                    display_name: row.get(1)?,
                    person_id: row.get(2)?,
                    email: row.get(3)?,
                    is_self: row.get::<_, i64>(4)? != 0,
                    identification_source: IdentificationSource::from_str(
                        &row.get::<_, String>(5)?,
                    ),
                    confidence: row.get(6)?,
                    talk_time_ms: row.get::<_, i64>(7)? as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut fl_stmt =
            conn.prepare("SELECT folder_id FROM meeting_folder_links WHERE meeting_id = ?1")?;
        meeting.folder_ids = fl_stmt
            .query_map(params![meeting_id], |row| row.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .collect();

        Ok(Some(meeting))
    }

    pub fn get_meeting_detail(&self, meeting_id: &str) -> Result<Option<MeetingDetail>> {
        let conn = self.conn.lock();
        let mut meeting = match conn
            .query_row(
                "SELECT id, title, calendar_event_id, detected_app, project_tag,
                        started_at, ended_at, status, template_id, prep_brief,
                        raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                        (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id),
                        (SELECT MAX(end_ms) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id)
                 FROM meetings
                 WHERE id = ?1",
                params![meeting_id],
                |row| {
                    let started_at = parse_dt(&row.get::<_, String>(5)?);
                    let ended_str: Option<String> = row.get(6)?;
                    let ended_at = ended_str.map(|s| parse_dt(&s));
                    let actions_str: String = row.get(13)?;
                    let title: String = row.get(1)?;
                    let series_key = compute_series_key(&title);
                    let max_tr_end_ms: Option<i64> = row.get(16)?;
                    let duration_ms =
                        compute_meeting_duration_ms(started_at, ended_at, max_tr_end_ms);
                    Ok(Meeting {
                        id: row.get(0)?,
                        title,
                        calendar_event_id: row.get(2)?,
                        detected_app: row.get(3)?,
                        project_tag: row.get(4)?,
                        started_at,
                        ended_at,
                        status: MeetingStatus::from_str(&row.get::<_, String>(7)?),
                        template_id: row.get(8)?,
                        prep_brief: row.get(9)?,
                        raw_user_notes: row.get(10)?,
                        executive_summary: row.get(11)?,
                        enhanced_markdown: row.get(12)?,
                        action_items: serde_json::from_str(&actions_str).unwrap_or_default(),
                        participants: Vec::new(),
                        transcript_count: row.get::<_, i64>(14)? as usize,
                        screenshare_count: row.get::<_, i64>(15)? as usize,
                        folder_ids: Vec::new(),
                        series_key,
                        duration_ms,
                    })
                },
            )
            .optional()?
        {
            Some(m) => m,
            None => return Ok(None),
        };

        {
            let mut p_stmt = conn.prepare(
                "SELECT speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms
                 FROM meeting_participants
                 WHERE meeting_id = ?1
                 ORDER BY is_self DESC, talk_time_ms DESC",
            )?;
            meeting.participants = p_stmt
                .query_map(params![meeting_id], |row| {
                    Ok(MeetingParticipant {
                        speaker_label: row.get(0)?,
                        display_name: row.get(1)?,
                        person_id: row.get(2)?,
                        email: row.get(3)?,
                        is_self: row.get::<_, i64>(4)? != 0,
                        identification_source: IdentificationSource::from_str(
                            &row.get::<_, String>(5)?,
                        ),
                        confidence: row.get(6)?,
                        talk_time_ms: row.get::<_, i64>(7)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut fl_stmt = conn.prepare(
                "SELECT folder_id FROM meeting_folder_links WHERE meeting_id = ?1",
            )?;
            meeting.folder_ids = fl_stmt
                .query_map(params![meeting_id], |row| row.get::<_, String>(0))?
                .filter_map(|r| r.ok())
                .collect();
        }

        let mut t_stmt = conn.prepare(
            "SELECT id, meeting_id, speaker_label, speaker_name, person_id,
                    channel, start_ms, end_ms, text, confidence
             FROM transcript_segments WHERE meeting_id = ?1 ORDER BY start_ms ASC",
        )?;
        let transcript = t_stmt
            .query_map(params![meeting_id], |row| {
                Ok(TranscriptSegment {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    speaker_label: row.get(2)?,
                    speaker_name: row.get(3)?,
                    person_id: row.get(4)?,
                    channel: AudioChannel::from_str(&row.get::<_, String>(5)?),
                    start_ms: row.get::<_, i64>(6)? as u64,
                    end_ms: row.get::<_, i64>(7)? as u64,
                    text: row.get(8)?,
                    confidence: row.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut s_stmt = conn.prepare(
            "SELECT id, meeting_id, captured_at_ms, presenter_name, dhash_hex,
                    image_data_url, ocr_text, slide_title
             FROM screenshare_frames WHERE meeting_id = ?1 ORDER BY captured_at_ms ASC",
        )?;
        let screenshares = s_stmt
            .query_map(params![meeting_id], |row| {
                Ok(ScreenShareFrame {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    captured_at_ms: row.get::<_, i64>(2)? as u64,
                    presenter_name: row.get(3)?,
                    dhash_hex: row.get(4)?,
                    image_data_url: row.get(5)?,
                    ocr_text: row.get(6)?,
                    slide_title: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        drop(s_stmt);
        drop(t_stmt);
        drop(conn);

        let chat_messages = self.list_chat_messages(&format!("meeting:{meeting_id}"))?;
        let note_revisions = self.list_meeting_note_revisions(meeting_id)?;
        let speaker_merges = self.list_speaker_merge_history(meeting_id)?;
        Ok(Some(MeetingDetail {
            meeting,
            transcript,
            screenshares,
            chat_messages,
            note_revisions,
            speaker_merges,
        }))
    }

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
            &format!("{}\nApps: {}\nURLs: {}", ep.summary, ep.primary_apps.join(", "), ep.urls.join(" ")),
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
            let mut s1 = tx.prepare("SELECT 'snapshot:' || id FROM context_snapshots WHERE captured_at >= ?1")?;
            del_ids.extend(s1.query_map(params![cutoff], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));

            let mut s2 = tx.prepare("SELECT 'episode:' || id FROM context_episodes WHERE ended_at >= ?1")?;
            del_ids.extend(s2.query_map(params![cutoff], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));

            let mut s3 = tx.prepare("SELECT 'clipboard:' || id FROM clipboard_items WHERE captured_at >= ?1")?;
            del_ids.extend(s3.query_map(params![cutoff], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));
        }

        let c1 = tx.execute("DELETE FROM context_snapshots WHERE captured_at >= ?1", params![cutoff])?;
        let c2 = tx.execute("DELETE FROM context_episodes WHERE ended_at >= ?1", params![cutoff])?;
        let c3 = tx.execute("DELETE FROM clipboard_items WHERE captured_at >= ?1", params![cutoff])?;
        let c4 = tx.execute("DELETE FROM dictation_history WHERE created_at >= ?1", params![cutoff])?;

        delete_memory_docs_in_conn(&tx, &del_ids)?;
        tx.commit()?;
        Ok(c1 + c2 + c3 + c4)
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
            let mut s1 = tx.prepare("SELECT 'snapshot:' || id FROM context_snapshots WHERE captured_at < ?1")?;
            del_ids.extend(s1.query_map(params![cutoff], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));

            let mut s2 = tx.prepare("SELECT 'episode:' || id FROM context_episodes WHERE ended_at < ?1")?;
            del_ids.extend(s2.query_map(params![cutoff], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));

            let mut s3 = tx.prepare("SELECT 'clipboard:' || id FROM clipboard_items WHERE captured_at < ?1")?;
            del_ids.extend(s3.query_map(params![cutoff], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));
        }

        let c1 = tx.execute("DELETE FROM context_snapshots WHERE captured_at < ?1", params![cutoff])?;
        let c2 = tx.execute("DELETE FROM context_episodes WHERE ended_at < ?1", params![cutoff])?;
        let c3 = tx.execute("DELETE FROM clipboard_items WHERE captured_at < ?1", params![cutoff])?;
        let c4 = tx.execute("DELETE FROM dictation_history WHERE created_at < ?1", params![cutoff])?;
        let c5 = tx.execute("DELETE FROM mcp_audit_logs WHERE created_at < ?1", params![cutoff])?;

        delete_memory_docs_in_conn(&tx, &del_ids)?;
        tx.commit()?;
        Ok(c1 + c2 + c3 + c4 + c5)
    }

    // -------------------------------------------------------------------------
    // Recipes & Chat Threads
    // -------------------------------------------------------------------------

    pub fn list_recipes(&self) -> Result<Vec<Recipe>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, slug, name_de, name_en, description_de, description_en,
                    icon_key, scope, prompt_template, preferred_model,
                    is_builtin, is_favorite, usage_count
             FROM recipes ORDER BY is_favorite DESC, usage_count DESC, slug ASC",
        )?;
        let items = stmt
            .query_map([], |row| {
                Ok(Recipe {
                    id: row.get(0)?,
                    slug: row.get(1)?,
                    name_de: row.get(2)?,
                    name_en: row.get(3)?,
                    description_de: row.get(4)?,
                    description_en: row.get(5)?,
                    icon_key: row.get(6)?,
                    scope: RecipeScope::from_str(&row.get::<_, String>(7)?),
                    prompt_template: row.get(8)?,
                    preferred_model: row.get(9)?,
                    is_builtin: row.get::<_, i64>(10)? != 0,
                    is_favorite: row.get::<_, i64>(11)? != 0,
                    usage_count: row.get::<_, i64>(12)? as u32,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    pub fn upsert_recipe(&self, recipe: &Recipe) -> Result<()> {
        let slug = if recipe.slug.starts_with('/') {
            recipe.slug.clone()
        } else {
            format!("/{}", recipe.slug)
        };
        let conn = self.conn.lock();
        let updated = conn.execute(
            "UPDATE recipes
             SET slug = ?2,
                 name_de = ?3,
                 name_en = ?4,
                 description_de = ?5,
                 description_en = ?6,
                 icon_key = ?7,
                 scope = ?8,
                 prompt_template = ?9,
                 preferred_model = ?10,
                 is_favorite = ?11
             WHERE id = ?1",
            params![
                recipe.id,
                slug,
                recipe.name_de,
                recipe.name_en,
                recipe.description_de,
                recipe.description_en,
                recipe.icon_key,
                recipe.scope.as_str(),
                recipe.prompt_template,
                recipe.preferred_model,
                recipe.is_favorite as i64,
            ],
        )?;
        if updated == 0 {
            conn.execute(
                "INSERT INTO recipes (
                    id, slug, name_de, name_en, description_de, description_en,
                    icon_key, scope, prompt_template, preferred_model,
                    is_builtin, is_favorite, usage_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(slug) DO UPDATE SET
                    name_de = excluded.name_de,
                    name_en = excluded.name_en,
                    description_de = excluded.description_de,
                    description_en = excluded.description_en,
                    icon_key = excluded.icon_key,
                    scope = excluded.scope,
                    prompt_template = excluded.prompt_template,
                    preferred_model = excluded.preferred_model,
                    is_favorite = excluded.is_favorite",
                params![
                    recipe.id,
                    slug,
                    recipe.name_de,
                    recipe.name_en,
                    recipe.description_de,
                    recipe.description_en,
                    recipe.icon_key,
                    recipe.scope.as_str(),
                    recipe.prompt_template,
                    recipe.preferred_model,
                    recipe.is_builtin as i64,
                    recipe.is_favorite as i64,
                    recipe.usage_count as i64,
                ],
            )?;
        }
        Ok(())
    }

    pub fn increment_recipe_usage(&self, slug: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE recipes SET usage_count = usage_count + 1 WHERE slug = ?1",
            params![slug],
        )?;
        Ok(())
    }

    pub fn delete_recipe(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM recipes WHERE id = ?1 AND is_builtin = 0",
            params![id],
        )?;
        Ok(())
    }

    pub fn insert_chat_message(&self, msg: &ChatMessage) -> Result<()> {
        let sources_json = serde_json::to_string(&msg.sources)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO chat_messages (
                id, thread_id, meeting_id, role, content, recipe_slug, sources_json, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                msg.id,
                msg.thread_id,
                msg.meeting_id,
                msg.role,
                msg.content,
                msg.recipe_slug,
                sources_json,
                msg.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_chat_messages(&self, thread_id: &str) -> Result<Vec<ChatMessage>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, meeting_id, role, content, recipe_slug, sources_json, created_at
             FROM chat_messages WHERE thread_id = ?1 ORDER BY created_at ASC",
        )?;
        let msgs = stmt
            .query_map(params![thread_id], |row| {
                let src_str: String = row.get(6)?;
                Ok(ChatMessage {
                    id: row.get(0)?,
                    thread_id: row.get(1)?,
                    meeting_id: row.get(2)?,
                    role: row.get(3)?,
                    content: row.get(4)?,
                    recipe_slug: row.get(5)?,
                    sources: serde_json::from_str(&src_str).unwrap_or_default(),
                    created_at: parse_dt(&row.get::<_, String>(7)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(msgs)
    }

    pub fn list_chat_threads(&self, limit: usize) -> Result<Vec<ChatThreadSummary>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "WITH grouped AS (
                SELECT
                    thread_id,
                    MAX(meeting_id) AS meeting_id,
                    COUNT(*) AS msg_count,
                    MAX(created_at) AS last_at
                FROM chat_messages
                GROUP BY thread_id
             )
             SELECT
                g.thread_id,
                g.meeting_id,
                g.msg_count,
                g.last_at,
                (
                    SELECT u.content FROM chat_messages u
                    WHERE u.thread_id = g.thread_id AND u.role = 'user'
                    ORDER BY u.created_at ASC LIMIT 1
                ) AS first_user_msg,
                m.title AS meeting_title
             FROM grouped g
             LEFT JOIN meetings m ON m.id = g.meeting_id
             ORDER BY g.last_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit.max(1) as i64], |row| {
                let thread_id: String = row.get(0)?;
                let meeting_id: Option<String> = row.get(1)?;
                let msg_count: i64 = row.get(2)?;
                let last_at: String = row.get(3)?;
                let first_user_msg: Option<String> = row.get(4)?;
                let meeting_title: Option<String> = row.get(5)?;
                let raw_title = if let Some(mt) = meeting_title.filter(|s| !s.trim().is_empty()) {
                    mt
                } else if let Some(um) = first_user_msg.filter(|s| !s.trim().is_empty()) {
                    let clean: String = um.split_whitespace().collect::<Vec<_>>().join(" ");
                    if clean.chars().count() > 54 {
                        format!("{}…", clean.chars().take(54).collect::<String>())
                    } else {
                        clean
                    }
                } else if thread_id == "global:workspace" {
                    "Workspace".to_string()
                } else {
                    thread_id.clone()
                };
                Ok(ChatThreadSummary {
                    thread_id,
                    title: raw_title,
                    meeting_id,
                    message_count: msg_count.max(0) as usize,
                    last_message_at: parse_dt(&last_at),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn delete_chat_thread(&self, thread_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM chat_messages WHERE thread_id = ?1",
            params![thread_id],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Privacy Rules, MCP Policy, Audit Log & AI Provider Settings
    // -------------------------------------------------------------------------

    pub fn list_privacy_rules(&self) -> Result<Vec<PrivacyRule>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, kind, pattern, description, is_enabled, is_builtin
             FROM privacy_rules ORDER BY is_builtin DESC, id ASC",
        )?;
        let rules = stmt
            .query_map([], |row| {
                Ok(PrivacyRule {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    pattern: row.get(2)?,
                    description: row.get(3)?,
                    is_enabled: row.get::<_, i64>(4)? != 0,
                    is_builtin: row.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rules)
    }

    pub fn upsert_privacy_rule(&self, rule: &PrivacyRule) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO privacy_rules (id, kind, pattern, description, is_enabled, is_builtin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                kind = excluded.kind,
                pattern = excluded.pattern,
                description = excluded.description,
                is_enabled = excluded.is_enabled",
            params![
                rule.id,
                rule.kind,
                rule.pattern,
                rule.description,
                rule.is_enabled as i64,
                rule.is_builtin as i64,
            ],
        )?;
        Ok(())
    }

    pub fn toggle_privacy_rule(&self, id: &str, is_enabled: bool) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE privacy_rules SET is_enabled = ?2 WHERE id = ?1",
            params![id, is_enabled as i64],
        )?;
        Ok(())
    }

    pub fn delete_privacy_rule(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM privacy_rules WHERE id = ?1 AND is_builtin = 0",
            params![id],
        )?;
        Ok(())
    }

    pub fn get_privacy_shield_settings(&self) -> Result<PrivacyShieldSettings> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'privacy_shield_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let settings = match opt {
            Some(s) => match serde_json::from_str(&s) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("[backtext-storage] Failed to parse privacy_shield_settings JSON, using defaults: {err}");
                    PrivacyShieldSettings::default()
                }
            },
            None => PrivacyShieldSettings::default(),
        };
        Ok(settings)
    }

    pub fn save_privacy_shield_settings(&self, settings: &PrivacyShieldSettings) -> Result<()> {
        let val = serde_json::to_string(settings)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('privacy_shield_settings', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Returns distinct `(app_name, app_bundle_id)` pairs and distinct normalized website domains
    /// previously observed in ambient context snapshots.
    pub fn list_seen_context_apps_and_domains(&self) -> Result<(Vec<(String, String)>, Vec<String>)> {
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

    pub fn get_mcp_policy(&self) -> Result<McpGovernancePolicy> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'mcp_policy'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let policy = match opt {
            Some(s) => match serde_json::from_str(&s) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("[backtext-storage] Corrupt mcp_policy JSON, failing closed: {err}");
                    McpGovernancePolicy::fail_closed()
                }
            },
            None => McpGovernancePolicy::default(),
        };
        Ok(policy)
    }

    pub fn save_mcp_policy(&self, policy: &McpGovernancePolicy) -> Result<()> {
        let val = serde_json::to_string(policy)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('mcp_policy', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_ai_settings(&self) -> Result<AiProviderSettings> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'ai_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        drop(conn);
        let mut settings: AiProviderSettings = match opt {
            Some(s) => match serde_json::from_str(&s) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("[backtext-storage] Failed to parse ai_settings JSON, using defaults: {err}");
                    AiProviderSettings::default()
                }
            },
            None => AiProviderSettings::default(),
        };
        if settings.stt_provider == "local_whisper" {
            settings.stt_provider = "local_nemotron".to_string();
        }
        settings.openai_api_key_set = self.secrets.has_secret(secrets::KEY_OPENAI);
        settings.anthropic_api_key_set = self.secrets.has_secret(secrets::KEY_ANTHROPIC);
        settings.gemini_api_key_set = self.secrets.has_secret(secrets::KEY_GEMINI);
        settings.openrouter_api_key_set = self.secrets.has_secret(secrets::KEY_OPENROUTER);
        settings.primalabs_api_key_set = self.secrets.has_secret(secrets::KEY_PRIMALABS);
        settings.deepgram_api_key_set = self.secrets.has_secret(secrets::KEY_DEEPGRAM);
        settings.groq_api_key_set = self.secrets.has_secret(secrets::KEY_GROQ);
        Ok(settings)
    }

    pub fn save_ai_settings(&self, settings: &AiProviderSettings) -> Result<()> {
        let val = serde_json::to_string(settings)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('ai_settings', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn save_self_voiceprint_embedding(&self, embedding: &[f32]) -> Result<UserProfile> {
        self.save_self_voiceprint_embedding_with_model(embedding, VOICEPRINT_MODEL_DSP)
    }

    pub fn save_self_voiceprint_embedding_with_model(
        &self,
        embedding: &[f32],
        model: &str,
    ) -> Result<UserProfile> {
        let mut profile = self.get_user_profile()?;
        let mut normalized = embedding.to_vec();
        l2_normalize(&mut normalized);
        profile.self_voiceprint = Some(normalized);
        profile.self_voiceprint_model = normalize_voiceprint_model(model).to_string();
        profile.has_self_voiceprint = true;
        self.save_user_profile(&profile)?;
        self.get_user_profile()
    }

    pub fn update_snapshot_dwell(&self, snapshot_id: &str, added_ms: u64) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE context_snapshots SET dwell_ms = dwell_ms + ?2 WHERE id = ?1",
            params![snapshot_id, added_ms as i64],
        )?;
        Ok(())
    }

    pub fn update_memory_vector_embedding(&self, doc_id: &str, embedding: &[f32]) -> Result<()> {
        if embedding.len() != EMBEDDING_DIM {
            return Ok(());
        }
        let blob = encode_f32_vec(embedding);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE memory_vectors SET embedding_blob = ?2 WHERE doc_id = ?1",
            params![doc_id, blob],
        )?;
        Ok(())
    }

    pub fn has_demo_data(&self) -> Result<bool> {
        let conn = self.conn.lock();
        let cnt: i64 = conn.query_row(
            "SELECT COUNT(*) FROM meetings WHERE id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            [],
            |r| r.get(0),
        )?;
        Ok(cnt > 0)
    }

    /// Removes the initial demo dataset while preserving user profile, recipes, templates, vocabulary, and privacy rules.
    pub fn clear_demo_data(&self) -> Result<usize> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let mut demo_doc_ids: Vec<String> = vec![
            "meeting:mtg_arch_sync".into(),
            "meeting:mtg_upcoming_velox".into(),
            "meeting:mtg_arch_sync_prev".into(),
            "episode:ep_mcp_spec".into(),
            "episode:ep_recipes_design".into(),
            "snapshot:snap_1".into(),
            "snapshot:snap_2".into(),
            "clipboard:clip_1".into(),
            "clipboard:clip_2".into(),
        ];
        {
            let mut s1 = tx.prepare(
                "SELECT 'transcript:' || id FROM transcript_segments
                 WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            )?;
            demo_doc_ids.extend(s1.query_map([], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));

            let mut s2 = tx.prepare(
                "SELECT 'screenshare:' || id FROM screenshare_frames
                 WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            )?;
            demo_doc_ids.extend(s2.query_map([], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()));
        }
        delete_memory_docs_in_conn(&tx, &demo_doc_ids)?;

        let mut removed = 0;
        for sql in [
            "DELETE FROM transcript_segments WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM screenshare_frames WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_participants WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_folder_links WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_note_revisions WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM speaker_merge_history WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM chat_messages WHERE meeting_id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev') OR thread_id IN ('meeting:mtg_arch_sync', 'meeting:mtg_upcoming_velox', 'meeting:mtg_arch_sync_prev')",
            "DELETE FROM meetings WHERE id IN ('mtg_arch_sync', 'mtg_upcoming_velox', 'mtg_arch_sync_prev')",
            "DELETE FROM meeting_folders WHERE id IN ('fld_product', 'fld_customers')",
            "DELETE FROM persons WHERE id IN ('per_anna', 'per_markus', 'per_clara')",
            "DELETE FROM context_episodes WHERE id IN ('ep_mcp_spec', 'ep_recipes_design')",
            "DELETE FROM context_snapshots WHERE id IN ('snap_1', 'snap_2')",
            "DELETE FROM clipboard_items WHERE id IN ('clip_1', 'clip_2')",
            "DELETE FROM learned_preferences WHERE id IN ('lp_1', 'lp_2', 'lp_3')",
        ] {
            removed += tx.execute(sql, [])?;
        }
        tx.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('demo_cleared', 'true', ?1)
             ON CONFLICT(key) DO UPDATE SET value_json = 'true', updated_at = excluded.updated_at",
            params![Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn list_calendar_feeds(&self) -> Result<Vec<CalendarFeedConfig>> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'calendar_feeds'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(opt
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default())
    }

    pub fn save_calendar_feeds(&self, feeds: &[CalendarFeedConfig]) -> Result<()> {
        let val = serde_json::to_string(feeds)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('calendar_feeds', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Upserts a real calendar event as a scheduled meeting with an automatically synthesized Pre-Meeting Brief.
    pub fn upsert_calendar_event_meeting(
        &self,
        event_id: &str,
        title: &str,
        starts_at: DateTime<Utc>,
        ends_at: Option<DateTime<Utc>>,
        conference_app: &str,
        attendees: &[(String, String)],
    ) -> Result<bool> {
        let already_exists: bool = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT 1 FROM meetings WHERE calendar_event_id = ?1 LIMIT 1",
                params![event_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        };
        if already_exists {
            return Ok(false);
        }

        let profile = self.get_user_profile()?;
        let known_persons = self.list_persons()?;
        let recent_eps = self.list_context_episodes(3)?;

        let mut participants = vec![MeetingParticipant {
            speaker_label: "SELF".into(),
            display_name: format!("{} (Ich)", profile.display_name),
            person_id: None,
            email: profile.email.clone(),
            is_self: true,
            identification_source: IdentificationSource::CalendarPrior,
            confidence: 1.0,
            talk_time_ms: 0,
        }];

        let mut brief_lines = vec![format!(
            "**Vorbereitungs-Briefing (aus Kalender & Gedächtnis):**"
        )];

        for (idx, (name, email)) in attendees.iter().enumerate() {
            let matched = known_persons.iter().find(|p| {
                p.email
                    .as_deref()
                    .map(|e| e.eq_ignore_ascii_case(email))
                    .unwrap_or(false)
                    || p.full_name.eq_ignore_ascii_case(name)
            });

            if let Some(p) = matched {
                if !p.open_commitments.is_empty() {
                    brief_lines.push(format!(
                        "- **Offen mit {}:** {}",
                        p.full_name,
                        p.open_commitments.join(" · ")
                    ));
                } else {
                    brief_lines.push(format!("- **Teilnehmer {}:** {}", p.full_name, p.role_notes));
                }
            }

            participants.push(MeetingParticipant {
                speaker_label: format!("CAL_{}", idx + 1),
                display_name: if name.trim().is_empty() {
                    email.clone()
                } else {
                    name.clone()
                },
                person_id: matched.map(|p| p.id.clone()),
                email: if email.is_empty() { None } else { Some(email.clone()) },
                is_self: false,
                identification_source: IdentificationSource::CalendarPrior,
                confidence: 0.95,
                talk_time_ms: 0,
            });
        }

        if let Some(ep) = recent_eps.first() {
            brief_lines.push(format!(
                "- **Dein jüngster Arbeitskontext:** *{}* ({})",
                ep.title,
                ep.primary_apps.join(", ")
            ));
        }

        let meeting = Meeting {
            id: format!("mtg_cal_{}", uuid::Uuid::new_v4().simple()),
            title: title.to_string(),
            calendar_event_id: Some(event_id.to_string()),
            detected_app: conference_app.to_string(),
            project_tag: profile.active_projects.first().cloned(),
            started_at: starts_at,
            ended_at: ends_at,
            status: MeetingStatus::Scheduled,
            template_id: "general".into(),
            prep_brief: Some(brief_lines.join("\n")),
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants,
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: compute_series_key(title),
            duration_ms: compute_meeting_duration_ms(starts_at, ends_at, None),
        };
        self.save_meeting(&meeting)?;
        Ok(true)
    }

    /// Automatically removes past calendar-synced `Scheduled` meetings where no recording,
    /// screenshare, manual user notes, or AI summary were ever created.
    /// Meetings with any user notes or transcript are always preserved.
    pub fn prune_expired_unrecorded_calendar_meetings(&self, grace_minutes: i64) -> Result<Vec<String>> {
        let cutoff = Utc::now() - chrono::Duration::minutes(grace_minutes.max(0));
        let candidate_ids: Vec<String> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare(
                "SELECT id, started_at, ended_at, raw_user_notes, enhanced_markdown,
                        (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id)
                 FROM meetings
                 WHERE status = 'scheduled' AND calendar_event_id IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    parse_dt(&row.get::<_, String>(1)?),
                    row.get::<_, Option<String>>(2)?.map(|s| parse_dt(&s)),
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)? as usize,
                    row.get::<_, i64>(6)? as usize,
                ))
            })?;
            rows.filter_map(|r| r.ok())
                .filter_map(|(id, started_at, ended_at, raw_notes, enhanced_md, tr_cnt, ss_cnt)| {
                    let effective_end =
                        ended_at.unwrap_or_else(|| started_at + chrono::Duration::minutes(60));
                    if effective_end <= cutoff
                        && tr_cnt == 0
                        && ss_cnt == 0
                        && raw_notes.trim().is_empty()
                        && enhanced_md.trim().is_empty()
                    {
                        Some(id)
                    } else {
                        None
                    }
                })
                .collect()
        };
        let mut removed = Vec::new();
        for id in candidate_ids {
            if self.delete_meeting(&id)? {
                removed.push(id);
            }
        }
        Ok(removed)
    }

    // -------------------------------------------------------------------------
    // Meeting Templates (Granola-Style Custom Summary Templates)
    // -------------------------------------------------------------------------

    pub fn list_meeting_templates(&self) -> Result<Vec<MeetingTemplate>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name_de, name_en, description_de, description_en, icon_key,
                    sections_prompt, is_builtin, created_at
             FROM meeting_templates
             ORDER BY is_builtin DESC, name_de ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(MeetingTemplate {
                    id: row.get(0)?,
                    name_de: row.get(1)?,
                    name_en: row.get(2)?,
                    description_de: row.get(3)?,
                    description_en: row.get(4)?,
                    icon_key: row.get(5)?,
                    sections_prompt: row.get(6)?,
                    is_builtin: row.get::<_, i64>(7)? != 0,
                    created_at: parse_dt(&row.get::<_, String>(8)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_meeting_template(&self, template_id: &str) -> Result<Option<MeetingTemplate>> {
        Ok(self
            .list_meeting_templates()?
            .into_iter()
            .find(|t| t.id == template_id))
    }

    pub fn upsert_meeting_template(&self, tpl: &MeetingTemplate) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO meeting_templates (
                id, name_de, name_en, description_de, description_en, icon_key,
                sections_prompt, is_builtin, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                name_de = excluded.name_de,
                name_en = excluded.name_en,
                description_de = excluded.description_de,
                description_en = excluded.description_en,
                icon_key = excluded.icon_key,
                sections_prompt = excluded.sections_prompt",
            params![
                tpl.id,
                tpl.name_de,
                tpl.name_en,
                tpl.description_de,
                tpl.description_en,
                tpl.icon_key,
                tpl.sections_prompt,
                tpl.is_builtin as i64,
                tpl.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_meeting_template(&self, template_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let affected = conn.execute(
            "DELETE FROM meeting_templates WHERE id = ?1 AND is_builtin = 0",
            params![template_id],
        )?;
        Ok(affected > 0)
    }

    pub fn reset_meeting_template(&self, template_id: &str) -> Result<Vec<MeetingTemplate>> {
        if let Some(builtin) = seed::builtin_meeting_templates()
            .into_iter()
            .find(|t| t.id == template_id)
        {
            self.upsert_meeting_template(&builtin)?;
        }
        self.list_meeting_templates()
    }

    // -------------------------------------------------------------------------
    // Meeting Folders & Recurring Series Auto-Add Rules
    // -------------------------------------------------------------------------

    pub fn list_meeting_folders(&self) -> Result<Vec<MeetingFolder>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, color, description, auto_series_keys_json, created_at,
                    (SELECT COUNT(*) FROM meeting_folder_links l WHERE l.folder_id = meeting_folders.id)
             FROM meeting_folders
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let keys_json: String = row.get(4)?;
                Ok(MeetingFolder {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    description: row.get(3)?,
                    auto_series_keys: serde_json::from_str(&keys_json).unwrap_or_default(),
                    created_at: parse_dt(&row.get::<_, String>(5)?),
                    meeting_count: row.get::<_, i64>(6)? as usize,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn upsert_meeting_folder(&self, folder: &MeetingFolder) -> Result<()> {
        let keys_json = serde_json::to_string(&folder.auto_series_keys)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO meeting_folders (id, name, color, description, auto_series_keys_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                color = excluded.color,
                description = excluded.description,
                auto_series_keys_json = excluded.auto_series_keys_json",
            params![
                folder.id,
                folder.name,
                folder.color,
                folder.description,
                keys_json,
                folder.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_meeting_folder(&self, folder_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "DELETE FROM meeting_folder_links WHERE folder_id = ?1",
            params![folder_id],
        );
        let affected = conn.execute("DELETE FROM meeting_folders WHERE id = ?1", params![folder_id])?;
        Ok(affected > 0)
    }

    pub fn set_meeting_folders(&self, meeting_id: &str, folder_ids: &[String]) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM meeting_folder_links WHERE meeting_id = ?1",
            params![meeting_id],
        )?;
        for fid in folder_ids {
            conn.execute(
                "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
                params![meeting_id, fid],
            )?;
        }
        Ok(())
    }

    pub fn add_meetings_to_folder(&self, meeting_ids: &[String], folder_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        for mid in meeting_ids {
            conn.execute(
                "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
                params![mid, folder_id],
            )?;
        }
        Ok(())
    }

    /// Registers a recurring series key on `folder_id` and retro-links all existing matching meetings.
    pub fn add_series_auto_folder(&self, folder_id: &str, series_key: &str) -> Result<Vec<MeetingFolder>> {
        let clean_key = series_key.trim().to_lowercase();
        if !clean_key.is_empty() {
            if let Some(mut fld) = self
                .list_meeting_folders()?
                .into_iter()
                .find(|f| f.id == folder_id)
            {
                if !fld.auto_series_keys.iter().any(|k| k.eq_ignore_ascii_case(&clean_key)) {
                    fld.auto_series_keys.push(clean_key.clone());
                    self.upsert_meeting_folder(&fld)?;
                }
                let matching_ids: Vec<String> = {
                    let conn = self.conn.lock();
                    let mut stmt = conn.prepare("SELECT id, title FROM meetings")?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })?
                        .filter_map(|r| r.ok())
                        .filter(|(_, title)| {
                            compute_series_key(title)
                                .as_deref()
                                .map(|k| k.eq_ignore_ascii_case(&clean_key))
                                .unwrap_or(false)
                        })
                        .map(|(id, _)| id)
                        .collect();
                    rows
                };
                self.add_meetings_to_folder(&matching_ids, folder_id)?;
            }
        }
        self.list_meeting_folders()
    }

    // -------------------------------------------------------------------------
    // Voice Typing Dictation History
    // -------------------------------------------------------------------------

    pub fn insert_dictation_entry(&self, entry: &DictationEntry) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO dictation_history (id, raw_text, cleaned_text, target_app, duration_ms, pasted, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.id,
                entry.raw_text,
                entry.cleaned_text,
                entry.target_app,
                entry.duration_ms as i64,
                entry.pasted as i64,
                entry.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_dictation_history(&self, limit: usize) -> Result<Vec<DictationEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, raw_text, cleaned_text, target_app, duration_ms, pasted, created_at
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_search_finds_seeded_meeting_and_screenshare() {
        let store = StorageEngine::open_in_memory().unwrap();
        let hits = store
            .search_hybrid("ScreenCaptureKit dHash Vision OCR", 10, None, None, None)
            .unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().any(|h| h.source_kind == "screenshare" || h.source_kind == "meeting"));
    }

    #[test]
    fn voiceprint_matching_and_manual_learning_work() {
        let store = StorageEngine::open_in_memory().unwrap();
        let probe = embed_text_local_256("voiceprint::markus_klein_baritone_de_pitch_122hz");
        let matched = store
            .match_voiceprint(&probe, &["markus@kernwerk.dev".to_string()], 0.75)
            .unwrap();
        assert!(matched.is_some());
        let (person, conf) = matched.unwrap();
        assert_eq!(person.full_name, "Markus Klein");
        assert!(conf > 0.90);
    }

    #[test]
    fn purge_recent_context_clears_recent_items_only() {
        let store = StorageEngine::open_in_memory().unwrap();
        let purged = store.purge_recent_context(25).unwrap();
        assert!(purged >= 1);
        let meetings = store.list_meetings().unwrap();
        assert!(meetings.len() >= 2, "Meetings should remain intact when purging ambient snapshots");
    }

    #[test]
    fn sqlcipher_encrypts_database_at_rest_and_clears_demo_data() {
        let dir = std::env::temp_dir().join(format!("backtext_sqlcipher_{}", uuid::Uuid::new_v4().simple()));
        let db_path = dir.join("backtext.db");
        {
            let store = StorageEngine::open(&db_path).unwrap();
            assert!(store.is_encrypted(), "Expected SQLCipher AES-256 encryption to be active");
            assert!(store.has_demo_data().unwrap());
            let removed = store.clear_demo_data().unwrap();
            assert!(removed > 0);
            assert!(!store.has_demo_data().unwrap());
        }
        // Raw file bytes on disk MUST NOT start with plaintext SQLite header
        assert!(
            !file_is_plaintext_sqlite(&db_path),
            "Encrypted SQLCipher DB should never expose plaintext SQLite header"
        );
        // Reopening with persisted vault key succeeds transparently
        let reopened = StorageEngine::open(&db_path).unwrap();
        assert!(reopened.is_encrypted());
        assert!(!reopened.has_demo_data().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_delete_meeting_and_provider_keys_work() {
        let store = StorageEngine::open_in_memory().unwrap();
        let meetings = store.list_meetings().unwrap();
        let first_id = meetings[0].id.clone();

        store.update_meeting_title(&first_id, "Q4 Launch Sync").unwrap();
        let renamed = store.get_meeting_detail(&first_id).unwrap().unwrap();
        assert_eq!(renamed.meeting.title, "Q4 Launch Sync");

        store.secrets().set_secret(secrets::KEY_OPENROUTER, "sk-or-test").unwrap();
        store.secrets().set_secret(secrets::KEY_PRIMALABS, "pl-test-key").unwrap();
        let mut cfg = store.get_ai_settings().unwrap();
        assert!(cfg.openrouter_api_key_set);
        assert!(cfg.primalabs_api_key_set);
        cfg.hover_shortcut = "CommandOrControl+Shift+Space".into();
        store.save_ai_settings(&cfg).unwrap();
        assert_eq!(
            store.get_ai_settings().unwrap().hover_shortcut,
            "CommandOrControl+Shift+Space"
        );

        assert!(store.delete_meeting(&first_id).unwrap());
        assert!(store.get_meeting_detail(&first_id).unwrap().is_none());
    }

    #[test]
    fn templates_folders_auto_series_and_dictation_history_work() {
        let store = StorageEngine::open_in_memory().unwrap();

        // 7 built-in templates seeded automatically
        let tpls = store.list_meeting_templates().unwrap();
        assert!(tpls.len() >= 7);
        assert!(tpls.iter().any(|t| t.id == "architecture"));

        // Custom template CRUD
        let custom = MeetingTemplate {
            id: "tpl_custom_qbr".into(),
            name_de: "Kunden-QBR".into(),
            name_en: "Customer QBR".into(),
            description_de: "Quartalsreview".into(),
            description_en: "Quarterly review".into(),
            icon_key: "sparkles".into(),
            sections_prompt: "### KPIs\n### Risiken\n### Action Items".into(),
            is_builtin: false,
            created_at: Utc::now(),
        };
        store.upsert_meeting_template(&custom).unwrap();
        assert!(store.get_meeting_template("tpl_custom_qbr").unwrap().is_some());
        store.update_meeting_template_id("mtg_arch_sync", "tpl_custom_qbr").unwrap();
        let detail = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
        assert_eq!(detail.meeting.template_id, "tpl_custom_qbr");

        // Recurring series detection + auto-series folder linking
        let expected_series_key = detail.meeting.series_key.clone().expect("series_key should be computed");
        let meetings = store.list_meetings().unwrap();
        let arch_series = meetings
            .iter()
            .filter(|m| m.series_key.as_deref() == Some(expected_series_key.as_str()))
            .count();
        assert!(arch_series >= 2, "Expected current + previous seeded meeting in recurring series");

        let custom_folder = MeetingFolder {
            id: "fld_series_test".into(),
            name: "Architektur Serie".into(),
            color: "#2F6B53".into(),
            description: "Automatisch verknüpft".into(),
            auto_series_keys: vec![],
            created_at: Utc::now(),
            meeting_count: 0,
        };
        store.upsert_meeting_folder(&custom_folder).unwrap();
        let folders = store.add_series_auto_folder("fld_series_test", &expected_series_key).unwrap();
        let linked = folders.iter().find(|f| f.id == "fld_series_test").unwrap();
        assert!(linked.meeting_count >= 2);

        // Dictation history persistence
        let entry = DictationEntry {
            id: "dict_test_1".into(),
            raw_text: "ähm test mit backtext".into(),
            cleaned_text: "Test mit backtext.".into(),
            target_app: "Slack".into(),
            duration_ms: 2100,
            pasted: true,
            created_at: Utc::now(),
        };
        store.insert_dictation_entry(&entry).unwrap();
        let hist = store.list_dictation_history(10).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].cleaned_text, "Test mit backtext.");
    }

    #[test]
    fn expired_unrecorded_calendar_meetings_are_pruned_while_noted_and_future_stay() {
        let store = StorageEngine::open_in_memory().unwrap();
        let now = Utc::now();

        // 1. Past calendar event with NO recording and NO notes -> MUST be pruned
        store
            .upsert_calendar_event_meeting(
                "evt_past_empty",
                "Past Unrecorded Sync",
                now - chrono::Duration::hours(3),
                Some(now - chrono::Duration::hours(2)),
                "Zoom (Kalender)",
                &[],
            )
            .unwrap();

        // 2. Past calendar event WITH user notes -> MUST be preserved
        store
            .upsert_calendar_event_meeting(
                "evt_past_noted",
                "Past Noted Sync",
                now - chrono::Duration::hours(3),
                Some(now - chrono::Duration::hours(2)),
                "Google Meet (Kalender)",
                &[],
            )
            .unwrap();
        let noted_id = store
            .list_meetings()
            .unwrap()
            .into_iter()
            .find(|m| m.calendar_event_id.as_deref() == Some("evt_past_noted"))
            .unwrap()
            .id;
        store
            .update_meeting_user_notes(&noted_id, "- Wichtige eigene Notiz")
            .unwrap();

        // 3. Future calendar event -> MUST be preserved
        store
            .upsert_calendar_event_meeting(
                "evt_future",
                "Upcoming Sync",
                now + chrono::Duration::hours(2),
                Some(now + chrono::Duration::hours(3)),
                "Microsoft Teams (Kalender)",
                &[],
            )
            .unwrap();

        let pruned = store.prune_expired_unrecorded_calendar_meetings(15).unwrap();
        assert_eq!(pruned.len(), 1, "Only the empty past calendar meeting should be pruned");

        let remaining = store.list_meetings().unwrap();
        assert!(!remaining.iter().any(|m| m.calendar_event_id.as_deref() == Some("evt_past_empty")));
        assert!(remaining.iter().any(|m| m.calendar_event_id.as_deref() == Some("evt_past_noted")));
        assert!(remaining.iter().any(|m| m.calendar_event_id.as_deref() == Some("evt_future")));

        // Verify learned preference deletion & demo cleanup
        let pref = LearnedPreference {
            id: "lp_custom_1".into(),
            category: "Stil".into(),
            fact_text: "Immer konkrete Next Steps am Ende nennen.".into(),
            confidence: 1.0,
            source_ref: Some("Manuell".into()),
            is_active: true,
            created_at: now,
        };
        store.upsert_learned_preference(&pref).unwrap();
        assert!(store.list_learned_preferences().unwrap().iter().any(|p| p.id == "lp_custom_1"));
        assert!(store.delete_learned_preference("lp_custom_1").unwrap());
        assert!(!store.list_learned_preferences().unwrap().iter().any(|p| p.id == "lp_custom_1"));
    }

    #[test]
    fn meeting_note_revisions_record_restore_and_cascade_cleanly() {
        let store = StorageEngine::open_in_memory().unwrap();
        let detail = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
        assert!(
            detail.note_revisions.len() >= 2,
            "Demo meeting should start with seeded v1 & v2 revisions"
        );
        assert_eq!(detail.note_revisions[0].version_number, 2);
        assert_eq!(detail.note_revisions[1].version_number, 1);
        assert_eq!(detail.note_revisions[0].provider_model, "anthropic:claude-sonnet-4-20250514");
        assert_eq!(detail.note_revisions[1].provider_model, "local_hybrid_synthesizer");

        // Recording a new AI rewrite creates v3
        let rev3 = store
            .record_meeting_note_revision(
                "mtg_arch_sync",
                "### Kompakte Fassung\n- Fokus auf MCP < 10ms [01:44]",
                "Kompakte Fassung",
                "architecture",
                "antigravity_cli:gemini-3.8-flash-high",
                "rewrite",
                Some("Kürze auf die 3 wichtigsten Fakten"),
            )
            .unwrap()
            .expect("v3 should be created");
        assert_eq!(rev3.version_number, 3);
        assert_eq!(rev3.provider_model, "antigravity_cli:gemini-3.8-flash-high");

        // Restoring v1 updates active enhanced_markdown AND creates non-destructive v4 restore revision
        let v1_id = detail.note_revisions[1].id.clone();
        let v1_md = detail.note_revisions[1].enhanced_markdown.clone();
        let restored = store
            .restore_meeting_note_revision("mtg_arch_sync", &v1_id)
            .unwrap()
            .expect("restore should return updated detail");
        assert_eq!(restored.meeting.enhanced_markdown, v1_md);
        assert_eq!(restored.note_revisions.len(), 4);
        assert_eq!(restored.note_revisions[0].version_number, 4);
        assert_eq!(restored.note_revisions[0].trigger_kind, "restore");
        assert_eq!(
            restored.note_revisions[0].trigger_note.as_deref(),
            Some("Wiederhergestellt aus v1")
        );

        // Replacing system transcript segments preserves Mic (SELF) segments & updates system speakers
        let new_sys_segs = vec![
            TranscriptSegment {
                id: "seg_diar_1".into(),
                meeting_id: "mtg_arch_sync".into(),
                speaker_label: "SPK_1".into(),
                speaker_name: "Sprecher 1".into(),
                person_id: None,
                channel: AudioChannel::System,
                start_ms: 1000,
                end_ms: 5000,
                text: "Hallo Holger, wie geht es dir?".into(),
                confidence: 0.96,
            },
            TranscriptSegment {
                id: "seg_diar_2".into(),
                meeting_id: "mtg_arch_sync".into(),
                speaker_label: "SPK_2".into(),
                speaker_name: "Sprecher 2".into(),
                person_id: None,
                channel: AudioChannel::System,
                start_ms: 5200,
                end_ms: 9500,
                text: "Wunderschönen guten Tag lieber Thomas!".into(),
                confidence: 0.96,
            },
        ];
        let new_remote_parts = vec![
            MeetingParticipant {
                speaker_label: "SPK_1".into(),
                display_name: "Sprecher 1".into(),
                person_id: None,
                email: None,
                is_self: false,
                identification_source: IdentificationSource::UnidentifiedCluster,
                confidence: 0.92,
                talk_time_ms: 4000,
            },
            MeetingParticipant {
                speaker_label: "SPK_2".into(),
                display_name: "Sprecher 2".into(),
                person_id: None,
                email: None,
                is_self: false,
                identification_source: IdentificationSource::UnidentifiedCluster,
                confidence: 0.92,
                talk_time_ms: 4300,
            },
        ];
        store
            .replace_system_transcript_segments("mtg_arch_sync", &new_sys_segs, &new_remote_parts)
            .unwrap();
        let after_diar = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
        let sys_segs: Vec<_> = after_diar
            .transcript
            .iter()
            .filter(|s| s.channel == AudioChannel::System)
            .collect();
        let mic_segs: Vec<_> = after_diar
            .transcript
            .iter()
            .filter(|s| s.channel == AudioChannel::Microphone)
            .collect();
        assert_eq!(sys_segs.len(), 2);
        assert!(!mic_segs.is_empty(), "SELF mic segments must be preserved");
        assert!(after_diar.meeting.participants.iter().any(|p| p.speaker_label == "SPK_2"));

        // Deleting meeting cascades note revisions cleanly
        assert!(store.delete_meeting("mtg_arch_sync").unwrap());
        assert!(store.list_meeting_note_revisions("mtg_arch_sync").unwrap().is_empty());
    }

    #[test]
    fn neural_and_dsp_voiceprint_spaces_stay_isolated_and_upgrade_cleanly() {
        let store = StorageEngine::open_in_memory().unwrap();

        // Seeded Anna Weber starts with legacy `dsp_v1` voiceprint
        let anna = store
            .list_persons()
            .unwrap()
            .into_iter()
            .find(|p| p.id == "per_anna")
            .unwrap();
        assert_eq!(anna.voiceprint_model, VOICEPRINT_MODEL_DSP);
        assert!(anna.voiceprint_samples > 1);

        let anna_dsp_vec = store
            .list_person_voiceprints()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == "per_anna")
            .unwrap()
            .1;

        // 1. Strict isolation: querying with `wespeaker_v2` MUST NOT match Anna's legacy `dsp_v1` vector
        //    even when passing the EXACT SAME raw vector!
        let cross_hit = store
            .match_voiceprint_for_model(&anna_dsp_vec, VOICEPRINT_MODEL_NEURAL, &[], &[], 0.50)
            .unwrap();
        assert!(
            cross_hit.is_none(),
            "Neural probe must NEVER match a legacy dsp_v1 voiceprint"
        );

        // 2. Self voiceprint isolation & preservation across profile text edits
        let mut self_neural = vec![0.0f32; EMBEDDING_DIM];
        self_neural[3] = 0.8;
        self_neural[11] = 0.6;
        l2_normalize(&mut self_neural);
        let prof_after = store
            .save_self_voiceprint_embedding_with_model(&self_neural, VOICEPRINT_MODEL_NEURAL)
            .unwrap();
        assert_eq!(prof_after.self_voiceprint_model, VOICEPRINT_MODEL_NEURAL);
        assert!(
            store
                .match_self_voiceprint_for_model(&self_neural, VOICEPRINT_MODEL_DSP, 0.50)
                .unwrap()
                .is_none(),
            "DSP probe must NEVER match a neural self voiceprint"
        );
        assert!(
            store
                .match_self_voiceprint_for_model(&self_neural, VOICEPRINT_MODEL_NEURAL, 0.60)
                .unwrap()
                .is_some()
        );

        // Simulate frontend `save_user_profile` edit where `self_voiceprint` is omitted (None)
        let mut edited_prof = store.get_user_profile().unwrap();
        edited_prof.self_voiceprint = None;
        edited_prof.self_voiceprint_model = VOICEPRINT_MODEL_DSP.to_string(); // stale default from old client
        edited_prof.role = "Principal Engineer".to_string();
        store.save_user_profile(&edited_prof).unwrap();
        let reloaded_prof = store.get_user_profile().unwrap();
        assert_eq!(
            reloaded_prof.self_voiceprint_model, VOICEPRINT_MODEL_NEURAL,
            "Regular profile edits without new audio must preserve self_voiceprint_model"
        );

        // 3. Clean DSP -> Neural upgrade via persisted meeting participant neural centroid
        let mut anna_neural = vec![0.0f32; EMBEDDING_DIM];
        anna_neural[20] = 0.7;
        anna_neural[42] = 0.7;
        l2_normalize(&mut anna_neural);
        store
            .save_meeting_participant_voiceprint_with_model(
                "mtg_arch_sync",
                "SPK_2",
                &anna_neural,
                VOICEPRINT_MODEL_NEURAL,
            )
            .unwrap();

        let upgraded = store
            .assign_speaker_identity_with_model(
                "mtg_arch_sync",
                "SPK_2",
                "Anna Weber",
                Some("anna.weber@nordlicht.io"),
                None,
            )
            .unwrap();
        assert_eq!(upgraded.voiceprint_model, VOICEPRINT_MODEL_NEURAL);
        assert_eq!(
            upgraded.voiceprint_samples, 1,
            "Upgrading DSP -> Neural must replace rather than average incompatible vector spaces"
        );
        assert!(upgraded.voiceprint_confidence >= 0.90);

        // 4. Existing Neural profile MUST NOT be downgraded if a fallback DSP vector arrives later
        let after_dsp_fallback = store
            .assign_speaker_identity_with_model(
                "mtg_arch_sync",
                "SPK_2",
                "Anna Weber",
                Some("anna.weber@nordlicht.io"),
                Some((&anna_dsp_vec, VOICEPRINT_MODEL_DSP)),
            )
            .unwrap();
        assert_eq!(
            after_dsp_fallback.voiceprint_model, VOICEPRINT_MODEL_NEURAL,
            "Fallback DSP vector must never downgrade an enrolled neural voiceprint"
        );
        assert_eq!(after_dsp_fallback.voiceprint_samples, 1);

        // 5. Neural matching works at calibrated 0.58 threshold & enforces 0.06 runner-up margin guard
        let mut probe_anna = anna_neural.clone();
        probe_anna[99] = 1.15; // pushes cosine similarity to ~0.65 (typical cross-mic WeSpeaker score)
        l2_normalize(&mut probe_anna);
        let sim_check = cosine_similarity(&probe_anna, &anna_neural);
        assert!(sim_check > 0.58 && sim_check < 0.72, "sim={sim_check:.3}");

        let matched = store
            .match_voiceprint_for_model(&probe_anna, VOICEPRINT_MODEL_NEURAL, &[], &[], 0.58)
            .unwrap()
            .expect("Neural WeSpeaker probe at ~0.65 must match Anna");
        assert_eq!(matched.0.id, "per_anna");
    }

    #[test]
    fn duplicate_speakers_auto_merge_on_same_person_and_explicit_merge() {
        let store = StorageEngine::open_in_memory().unwrap();
        let now = Utc::now();
        let mid = "mtg_merge_speakers";
        let meeting = Meeting {
            id: mid.into(),
            title: "Speaker Merge Test".into(),
            calendar_event_id: None,
            detected_app: "Microsoft Teams".into(),
            project_tag: None,
            started_at: now,
            ended_at: Some(now + chrono::Duration::minutes(15)),
            status: MeetingStatus::Completed,
            template_id: "general".into(),
            prep_brief: None,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants: vec![
                MeetingParticipant {
                    speaker_label: "SELF".into(),
                    display_name: "Luka (Ich)".into(),
                    person_id: None,
                    email: None,
                    is_self: true,
                    identification_source: IdentificationSource::MicSelf,
                    confidence: 1.0,
                    talk_time_ms: 10_000,
                },
                MeetingParticipant {
                    speaker_label: "SPK_1".into(),
                    display_name: "Sprecher 1".into(),
                    person_id: None,
                    email: None,
                    is_self: false,
                    identification_source: IdentificationSource::UnidentifiedCluster,
                    confidence: 0.72,
                    talk_time_ms: 25_000,
                },
                MeetingParticipant {
                    speaker_label: "SPK_2".into(),
                    display_name: "Sprecher 2".into(),
                    person_id: None,
                    email: None,
                    is_self: false,
                    identification_source: IdentificationSource::UnidentifiedCluster,
                    confidence: 0.70,
                    talk_time_ms: 15_000,
                },
                MeetingParticipant {
                    speaker_label: "SPK_3".into(),
                    display_name: "Sprecher 3".into(),
                    person_id: None,
                    email: None,
                    is_self: false,
                    identification_source: IdentificationSource::UnidentifiedCluster,
                    confidence: 0.68,
                    talk_time_ms: 5_000,
                },
            ],
            transcript_count: 0,
            screenshare_count: 0,
            duration_ms: Some(900_000),
            folder_ids: vec![],
            series_key: None,
        };
        store.save_meeting(&meeting).unwrap();

        let mut vp1 = vec![0.0f32; EMBEDDING_DIM];
        vp1[5] = 0.8;
        vp1[12] = 0.6;
        l2_normalize(&mut vp1);
        let mut vp2 = vec![0.0f32; EMBEDDING_DIM];
        vp2[5] = 0.6;
        vp2[12] = 0.8;
        l2_normalize(&mut vp2);
        store
            .save_meeting_participant_voiceprint_with_model(mid, "SPK_1", &vp1, VOICEPRINT_MODEL_NEURAL)
            .unwrap();
        store
            .save_meeting_participant_voiceprint_with_model(mid, "SPK_2", &vp2, VOICEPRINT_MODEL_NEURAL)
            .unwrap();

        for (id, lbl, name, start, end) in [
            ("s1", "SPK_1", "Sprecher 1", 0, 10_000),
            ("s2", "SPK_2", "Sprecher 2", 11_000, 20_000),
            ("s3", "SPK_3", "Sprecher 3", 21_000, 26_000),
        ] {
            store
                .insert_transcript_segment(&TranscriptSegment {
                    id: id.into(),
                    meeting_id: mid.into(),
                    speaker_label: lbl.into(),
                    speaker_name: name.into(),
                    person_id: None,
                    channel: AudioChannel::System,
                    start_ms: start,
                    end_ms: end,
                    text: format!("Beitrag von {lbl}"),
                    confidence: 0.9,
                })
                .unwrap();
        }

        // 1. Assign SPK_1 and SPK_2 to the same person -> must auto-merge into ONE participant + combined talk_time + 2 voiceprint samples!
        let p1 = store
            .assign_speaker_identity_with_model(mid, "SPK_1", "Max Mustermann", Some("max@firma.de"), None)
            .unwrap();
        let p2 = store
            .assign_speaker_identity_with_model(mid, "SPK_2", "Max Mustermann", Some("max@firma.de"), None)
            .unwrap();
        assert_eq!(p1.id, p2.id);
        assert_eq!(p2.voiceprint_samples, 2);

        let detail = store.get_meeting_detail(mid).unwrap().unwrap();
        let max_parts: Vec<_> = detail
            .meeting
            .participants
            .iter()
            .filter(|p| p.person_id.as_deref() == Some(p1.id.as_str()))
            .collect();
        assert_eq!(max_parts.len(), 1, "Duplicate clusters for the same person must merge into 1 participant");
        assert_eq!(max_parts[0].talk_time_ms, 40_000);
        let max_segs: Vec<_> = detail
            .transcript
            .iter()
            .filter(|s| s.speaker_label == max_parts[0].speaker_label)
            .collect();
        assert_eq!(max_segs.len(), 2);
        assert!(max_segs.iter().all(|s| s.speaker_name == "Max Mustermann"));

        // 2. Explicitly merge SPK_3 into SELF -> updates segment to SELF and sums talk_time into SELF
        let merged = store.merge_meeting_speakers(mid, "SPK_3", "SELF").unwrap().unwrap();
        assert!(!merged.meeting.participants.iter().any(|p| p.speaker_label == "SPK_3"));
        let self_part = merged.meeting.participants.iter().find(|p| p.speaker_label == "SELF").unwrap();
        assert_eq!(self_part.talk_time_ms, 15_000);
        let s3 = merged.transcript.iter().find(|s| s.id == "s3").unwrap();
        assert_eq!(s3.speaker_label, "SELF");
    }

    #[test]
    fn legacy_local_whisper_settings_auto_migrate_to_local_nemotron() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mut settings = AiProviderSettings::default();
        assert_eq!(settings.stt_provider, "local_nemotron");

        settings.stt_provider = "local_whisper".into();
        store.save_ai_settings(&settings).unwrap();

        let loaded = store.get_ai_settings().unwrap();
        assert_eq!(
            loaded.stt_provider, "local_nemotron",
            "Legacy local_whisper provider must transparently migrate to local_nemotron"
        );
    }

    #[test]
    fn speaker_merge_undo_restores_segments_participants_and_person_voiceprint() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mid = "mtg_undo_merge_test";
        let now = Utc::now();
        store
            .save_meeting(&Meeting {
                id: mid.into(),
                title: "Undo Merge Test".into(),
                calendar_event_id: None,
                detected_app: "Microsoft Teams".into(),
                project_tag: None,
                started_at: now,
                ended_at: None,
                status: MeetingStatus::Completed,
                template_id: "general".into(),
                prep_brief: None,
                raw_user_notes: String::new(),
                executive_summary: String::new(),
                enhanced_markdown: String::new(),
                action_items: vec![],
                participants: vec![
                    MeetingParticipant {
                        speaker_label: "SPK_1".into(),
                        display_name: "Sprecher 1".into(),
                        person_id: None,
                        email: None,
                        is_self: false,
                        identification_source: IdentificationSource::UnidentifiedCluster,
                        confidence: 0.72,
                        talk_time_ms: 15_000,
                    },
                    MeetingParticipant {
                        speaker_label: "SPK_2".into(),
                        display_name: "Sprecher 2".into(),
                        person_id: None,
                        email: None,
                        is_self: false,
                        identification_source: IdentificationSource::UnidentifiedCluster,
                        confidence: 0.70,
                        talk_time_ms: 12_000,
                    },
                ],
                transcript_count: 0,
                screenshare_count: 0,
                folder_ids: vec![],
                series_key: None,
                duration_ms: None,
            })
            .unwrap();

        let mut vp1 = vec![0.0f32; EMBEDDING_DIM];
        vp1[3] = 1.0;
        let mut vp2 = vec![0.0f32; EMBEDDING_DIM];
        vp2[44] = 1.0;
        store
            .save_meeting_participant_voiceprint_with_model(mid, "SPK_1", &vp1, VOICEPRINT_MODEL_NEURAL)
            .unwrap();
        store
            .save_meeting_participant_voiceprint_with_model(mid, "SPK_2", &vp2, VOICEPRINT_MODEL_NEURAL)
            .unwrap();

        for (id, lbl, name, start, end) in [
            ("u1", "SPK_1", "Sprecher 1", 0, 15_000),
            ("u2", "SPK_2", "Sprecher 2", 16_000, 28_000),
        ] {
            store
                .insert_transcript_segment(&TranscriptSegment {
                    id: id.into(),
                    meeting_id: mid.into(),
                    speaker_label: lbl.into(),
                    speaker_name: name.into(),
                    person_id: None,
                    channel: AudioChannel::System,
                    start_ms: start,
                    end_ms: end,
                    text: format!("Text von {lbl}"),
                    confidence: 0.92,
                })
                .unwrap();
        }

        // Assign SPK_1 to Clara -> Clara gets pure vp1 (1 sample)
        let clara = store
            .assign_speaker_identity_with_model(mid, "SPK_1", "Clara Test", Some("clara@test.de"), None)
            .unwrap();
        assert_eq!(clara.voiceprint_samples, 1);

        // Accidentally merge SPK_2 (different voice vp2!) into SPK_1 (Clara)
        let merged = store.merge_meeting_speakers(mid, "SPK_2", "SPK_1").unwrap().unwrap();
        assert_eq!(merged.meeting.participants.len(), 1);
        assert_eq!(merged.speaker_merges.len(), 1);
        assert_eq!(merged.speaker_merges[0].source_label, "SPK_2");
        assert_eq!(merged.speaker_merges[0].segment_count, 1);
        let clara_contaminated = store
            .list_persons()
            .unwrap()
            .into_iter()
            .find(|p| p.id == clara.id)
            .unwrap();
        assert_eq!(clara_contaminated.voiceprint_samples, 2);

        // Undo merge -> restores SPK_2, segment u2, talk_time_ms, AND Clara's clean 1-sample voiceprint!
        let merge_id = merged.speaker_merges[0].id.clone();
        let restored = store.undo_speaker_merge(mid, &merge_id).unwrap().unwrap();
        assert!(restored.speaker_merges.is_empty());
        assert_eq!(restored.meeting.participants.len(), 2);
        let p2 = restored
            .meeting
            .participants
            .iter()
            .find(|p| p.speaker_label == "SPK_2")
            .expect("SPK_2 must be restored");
        assert_eq!(p2.talk_time_ms, 12_000);
        let seg_u2 = restored.transcript.iter().find(|s| s.id == "u2").unwrap();
        assert_eq!(seg_u2.speaker_label, "SPK_2");
        assert_eq!(seg_u2.speaker_name, "Sprecher 2");

        let clara_restored = store
            .list_persons()
            .unwrap()
            .into_iter()
            .find(|p| p.id == clara.id)
            .unwrap();
        assert_eq!(
            clara_restored.voiceprint_samples, 1,
            "Person voiceprint samples must be restored to pre-merge state"
        );
        let (clara_vp_after, _) = store
            .list_person_voiceprints()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == clara.id)
            .map(|(p, v)| (v, p))
            .unwrap();
        assert!(
            cosine_similarity(&clara_vp_after, &vp1) > 0.99,
            "Restored voiceprint must match pure pre-merge vp1"
        );

        // Reset person voiceprint -> clears only voiceprint, keeps contact & meeting link!
        let after_reset = store.reset_person_voiceprint(&clara.id).unwrap().unwrap();
        assert_eq!(after_reset.full_name, "Clara Test");
        assert_eq!(after_reset.email.as_deref(), Some("clara@test.de"));
        assert_eq!(after_reset.voiceprint_samples, 0);
        assert_eq!(after_reset.voiceprint_confidence, 0.0);
        assert!(
            !store
                .list_person_voiceprints()
                .unwrap()
                .iter()
                .any(|(p, _)| p.id == clara.id),
            "Reset person must no longer appear in active voiceprints"
        );
    }

    #[test]
    fn reassign_single_transcript_segment_preserves_other_segments_and_voiceprints() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mid = "mtg_reassign_seg_test";
        let now = Utc::now();
        store
            .save_meeting(&Meeting {
                id: mid.into(),
                title: "Segment Reassign Test".into(),
                calendar_event_id: None,
                detected_app: "Zoom".into(),
                project_tag: None,
                started_at: now,
                ended_at: None,
                status: MeetingStatus::Completed,
                template_id: "general".into(),
                prep_brief: None,
                raw_user_notes: String::new(),
                executive_summary: String::new(),
                enhanced_markdown: String::new(),
                action_items: vec![],
                participants: vec![MeetingParticipant {
                    speaker_label: "SPK_1".into(),
                    display_name: "Sprecher 1".into(),
                    person_id: None,
                    email: None,
                    is_self: false,
                    identification_source: IdentificationSource::UnidentifiedCluster,
                    confidence: 0.75,
                    talk_time_ms: 20_000,
                }],
                transcript_count: 0,
                screenshare_count: 0,
                folder_ids: vec![],
                series_key: None,
                duration_ms: None,
            })
            .unwrap();

        for (id, start, end) in [("seg_a", 0, 10_000), ("seg_b", 11_000, 21_000)] {
            store
                .insert_transcript_segment(&TranscriptSegment {
                    id: id.into(),
                    meeting_id: mid.into(),
                    speaker_label: "SPK_1".into(),
                    speaker_name: "Sprecher 1".into(),
                    person_id: None,
                    channel: AudioChannel::System,
                    start_ms: start,
                    end_ms: end,
                    text: format!("Abschnitt {id}"),
                    confidence: 0.9,
                })
                .unwrap();
        }

        // Move ONLY seg_b to "Jonas Berg" -> seg_a stays SPK_1, Jonas gets 0 voiceprint samples & 10s talk time!
        let updated = store
            .reassign_transcript_segments_speaker(
                mid,
                &["seg_b".to_string()],
                Some("Jonas Berg"),
                Some("jonas@firma.de"),
                None,
                None,
            )
            .unwrap()
            .unwrap();

        let seg_a = updated.transcript.iter().find(|s| s.id == "seg_a").unwrap();
        let seg_b = updated.transcript.iter().find(|s| s.id == "seg_b").unwrap();
        assert_eq!(seg_a.speaker_label, "SPK_1");
        assert_eq!(seg_b.speaker_name, "Jonas Berg");
        assert_ne!(seg_b.speaker_label, "SPK_1");

        let spk1 = updated
            .meeting
            .participants
            .iter()
            .find(|p| p.speaker_label == "SPK_1")
            .unwrap();
        let jonas_part = updated
            .meeting
            .participants
            .iter()
            .find(|p| p.display_name == "Jonas Berg")
            .unwrap();
        assert_eq!(spk1.talk_time_ms, 10_000);
        assert_eq!(jonas_part.talk_time_ms, 10_000);

        let jonas_person = store
            .list_persons()
            .unwrap()
            .into_iter()
            .find(|p| p.full_name == "Jonas Berg")
            .unwrap();
        assert_eq!(
            jonas_person.voiceprint_samples, 0,
            "Single-segment reassignment must not contaminate voiceprints"
        );
    }

    #[test]
    fn search_hybrid_finds_older_fts_match_past_500_newer_docs() {
        let store = StorageEngine::open_in_memory().unwrap();
        let old_ts = Utc::now() - Duration::days(30);
        store
            .index_memory_document(
                "episode:old_needle",
                "episode",
                "Quantum Zebra Architecture Note",
                "Unique phrase quantumzebra9942 lives in an older episode.",
                "Unique phrase quantumzebra9942",
                old_ts,
                Some("backtext"),
                &serde_json::json!({}),
            )
            .unwrap();

        let now = Utc::now();
        for i in 0..520 {
            store
                .index_memory_document(
                    &format!("snapshot:filler_{i}"),
                    "screen_context",
                    &format!("Routine status window {i}"),
                    "Routine status update without target keyword.",
                    "Routine status",
                    now + Duration::seconds(i),
                    None,
                    &serde_json::json!({}),
                )
                .unwrap();
        }

        let hits = store
            .search_hybrid("quantumzebra9942", 10, None, None, None)
            .unwrap();
        assert!(
            hits.iter().any(|h| h.id == "episode:old_needle"),
            "FTS join must surface older matching doc even when >500 newer docs exist"
        );
    }

    #[test]
    fn purge_older_than_days_removes_expired_data_and_search_docs() {
        let store = StorageEngine::open_in_memory().unwrap();
        let old_ts = Utc::now() - Duration::days(45);
        let fresh_ts = Utc::now() - Duration::days(2);

        store
            .insert_context_snapshot(&ContextSnapshot {
                id: "snap_old".into(),
                captured_at: old_ts,
                app_bundle_id: "com.apple.Safari".into(),
                app_name: "Safari".into(),
                window_title: "Old window".into(),
                browser_url: None,
                dwell_ms: 4000,
                dhash_hex: "1111111111111111".into(),
                extracted_text: "ExpiredSnapshotNeedle991".into(),
                extraction_method: ExtractionMethod::Accessibility,
                relevance_score: 0.7,
                project_tag: None,
                redacted_secrets_count: 0,
                episode_id: None,
            })
            .unwrap();
        store
            .insert_context_snapshot(&ContextSnapshot {
                id: "snap_fresh".into(),
                captured_at: fresh_ts,
                app_bundle_id: "com.apple.Safari".into(),
                app_name: "Safari".into(),
                window_title: "Fresh window".into(),
                browser_url: None,
                dwell_ms: 4000,
                dhash_hex: "2222222222222222".into(),
                extracted_text: "FreshSnapshotNeedle992".into(),
                extraction_method: ExtractionMethod::Accessibility,
                relevance_score: 0.7,
                project_tag: None,
                redacted_secrets_count: 0,
                episode_id: None,
            })
            .unwrap();
        store
            .insert_dictation_entry(&DictationEntry {
                id: "dict_old".into(),
                raw_text: "old dictation".into(),
                cleaned_text: "old dictation".into(),
                target_app: "Notes".into(),
                duration_ms: 1000,
                pasted: true,
                created_at: old_ts,
            })
            .unwrap();
        store
            .record_mcp_audit(&McpAuditEntry {
                id: "aud_old".into(),
                client_name: "test".into(),
                transport: "stdio".into(),
                tool_name: "get_live_context".into(),
                query_summary: "old".into(),
                items_returned: 1,
                duration_ms: 1,
                allowed: true,
                created_at: old_ts,
            })
            .unwrap();

        let deleted = store.purge_older_than_days(30).unwrap();
        assert!(deleted >= 3, "Expected old snapshot, dictation, and audit rows deleted");
        assert!(store.purge_older_than_days(0).unwrap() == 0);

        let old_hits = store
            .search_hybrid("ExpiredSnapshotNeedle991", 5, None, None, None)
            .unwrap();
        assert!(old_hits.iter().all(|h| h.id != "snapshot:snap_old"));
        let fresh_hits = store
            .search_hybrid("FreshSnapshotNeedle992", 5, None, None, None)
            .unwrap();
        assert!(fresh_hits.iter().any(|h| h.id == "snapshot:snap_fresh"));
        assert!(store.list_mcp_audit_logs(10).unwrap().iter().all(|a| a.id != "aud_old"));
        assert!(store.list_dictation_history(10).unwrap().iter().all(|d| d.id != "dict_old"));
    }

    #[test]
    fn corrupt_mcp_policy_fails_closed() {
        let store = StorageEngine::open_in_memory().unwrap();
        {
            let conn = store.conn.lock();
            conn.execute(
                "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('mcp_policy', '{corrupt json', ?1)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
                params![Utc::now().to_rfc3339()],
            )
            .unwrap();
        }
        let policy = store.get_mcp_policy().unwrap();
        assert!(!policy.enabled);
        assert!(!policy.allow_live_context);
        assert!(!policy.allow_raw_transcripts);
        assert!(!policy.allow_agent_writeback);
    }

    #[test]
    fn sanitize_fts_query_handles_operators_and_punctuation_safely() {
        let sanitized = sanitize_fts_query("-- foo \"bar\" OR baz");
        assert!(sanitized.contains("\"foo\""));
        assert!(sanitized.contains("\"bar\""));
        assert!(sanitized.contains("\"baz\""));
        assert!(!sanitized.contains("--"));

        let store = StorageEngine::open_in_memory().unwrap();
        // Must execute without raising an FTS5 syntax error
        let _ = store
            .search_hybrid("-- foo \"bar\" OR baz ) ( * :", 10, None, None, None)
            .unwrap();
    }
}




