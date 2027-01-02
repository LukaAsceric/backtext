use anyhow::{Context, Result};
use rusqlite::{params, Connection};

pub(crate) const SCHEMA_SQL: &str = include_str!("../migrations/0001_initial_schema.sql");
pub const LATEST_SCHEMA_VERSION: u32 = 9;

struct Migration {
    version: u32,
    name: &'static str,
    apply: fn(&Connection) -> Result<()>,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_initial_schema",
        apply: apply_v1_initial_schema,
    },
    Migration {
        version: 2,
        name: "0002_voiceprint_models_indexes_and_fts_rowid",
        apply: apply_v2_voiceprint_models_indexes_and_fts_rowid,
    },
    Migration {
        version: 3,
        name: "0003_context_tasks",
        apply: apply_v3_context_tasks,
    },
    Migration {
        version: 4,
        name: "0004_meeting_calendar_description",
        apply: apply_v4_meeting_calendar_description,
    },
    Migration {
        version: 5,
        name: "0005_context_task_completion_provenance",
        apply: apply_v5_context_task_completion,
    },
    Migration {
        version: 6,
        name: "0006_context_task_screenshot",
        apply: apply_v6_context_task_screenshot,
    },
    Migration {
        version: 7,
        name: "0007_vocabulary_misspellings_and_provenance",
        apply: apply_v7_vocabulary_misspellings,
    },
    Migration {
        version: 8,
        name: "0008_dictation_context_info",
        apply: |conn| {
            exec_idempotent_alter(
                conn,
                "ALTER TABLE dictation_history ADD COLUMN context_json TEXT",
            )
        },
    },
    Migration {
        version: 9,
        name: "0009_trash_items",
        apply: |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS trash_items (
                    id TEXT PRIMARY KEY,
                    kind TEXT NOT NULL,
                    item_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    payload_json TEXT NOT NULL,
                    deleted_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_trash_deleted ON trash_items(deleted_at DESC);",
            )?;
            Ok(())
        },
    },
];

fn apply_v1_initial_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA_SQL)?;
    Ok(())
}

fn apply_v2_voiceprint_models_indexes_and_fts_rowid(conn: &Connection) -> Result<()> {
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

fn apply_v3_context_tasks(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS context_tasks (
            id TEXT PRIMARY KEY,
            task TEXT NOT NULL,
            owner TEXT NOT NULL,
            requester TEXT,
            due_hint TEXT,
            project_tag TEXT,
            status TEXT NOT NULL DEFAULT 'suggested',
            confidence REAL NOT NULL DEFAULT 0.0,
            direction TEXT NOT NULL,
            extraction_mode TEXT NOT NULL,
            rationale TEXT NOT NULL DEFAULT '',
            evidence_quote TEXT NOT NULL DEFAULT '',
            source_kind TEXT NOT NULL,
            source_app TEXT NOT NULL,
            source_window_title TEXT NOT NULL,
            source_url TEXT,
            source_snapshot_id TEXT,
            source_episode_id TEXT,
            fingerprint_hash TEXT NOT NULL,
            embedding_blob BLOB NOT NULL,
            notified_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            expires_at TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_context_tasks_status_created ON context_tasks(status, created_at DESC);
         CREATE INDEX IF NOT EXISTS idx_context_tasks_fingerprint ON context_tasks(fingerprint_hash);",
    )?;
    Ok(())
}

fn apply_v4_meeting_calendar_description(conn: &Connection) -> Result<()> {
    exec_idempotent_alter(
        conn,
        "ALTER TABLE meetings ADD COLUMN calendar_description TEXT",
    )?;
    Ok(())
}

fn apply_v5_context_task_completion(conn: &Connection) -> Result<()> {
    for sql in [
        "ALTER TABLE context_tasks ADD COLUMN completed_at TEXT",
        "ALTER TABLE context_tasks ADD COLUMN completion_source TEXT",
        "ALTER TABLE context_tasks ADD COLUMN completion_evidence TEXT",
        "ALTER TABLE context_tasks ADD COLUMN completion_app TEXT",
    ] {
        exec_idempotent_alter(conn, sql)?;
    }
    Ok(())
}

fn apply_v6_context_task_screenshot(conn: &Connection) -> Result<()> {
    exec_idempotent_alter(
        conn,
        "ALTER TABLE context_tasks ADD COLUMN screenshot_data_url TEXT",
    )?;
    Ok(())
}

fn apply_v7_vocabulary_misspellings(conn: &Connection) -> Result<()> {
    for sql in [
        "ALTER TABLE custom_vocabulary ADD COLUMN misspellings_json TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE custom_vocabulary ADD COLUMN source TEXT NOT NULL DEFAULT 'manual'",
        "ALTER TABLE custom_vocabulary ADD COLUMN use_count INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE custom_vocabulary ADD COLUMN last_used_at TEXT",
    ] {
        exec_idempotent_alter(conn, sql)?;
    }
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

/// One-time fast backfill that maps legacy `memory_fts` rows (where `doc_id` is UNINDEXED)
/// to their B-tree-indexed `rowid` in `memory_vectors.fts_rowid` inside the caller's transaction.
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
    let mut sel = conn.prepare("SELECT rowid, doc_id FROM memory_fts")?;
    let pairs: Vec<(i64, String)> = sel
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .filter_map(|r| r.ok())
        .collect();
    let mut upd =
        conn.prepare_cached("UPDATE memory_vectors SET fts_rowid = ?1 WHERE doc_id = ?2")?;
    for (rowid, doc_id) in pairs {
        let _ = upd.execute(params![rowid, doc_id]);
    }
    Ok(())
}

pub(crate) fn read_schema_version(conn: &Connection) -> Result<u32> {
    let version: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
    u32::try_from(version)
        .with_context(|| format!("Invalid negative PRAGMA user_version: {version}"))
}

pub(crate) fn apply_schema_migrations(conn: &Connection) -> Result<u32> {
    let mut current = read_schema_version(conn)?;
    if current > LATEST_SCHEMA_VERSION {
        anyhow::bail!(
            "Database schema version {current} is newer than supported version {LATEST_SCHEMA_VERSION}"
        );
    }
    if current == LATEST_SCHEMA_VERSION {
        return Ok(current);
    }

    for migration in MIGRATIONS {
        if migration.version <= current {
            continue;
        }
        let tx = conn.unchecked_transaction()?;
        (migration.apply)(&tx).with_context(|| {
            format!(
                "Failed to apply schema migration {} (v{})",
                migration.name, migration.version
            )
        })?;
        tx.pragma_update(None, "user_version", migration.version)?;
        tx.commit()?;
        current = migration.version;
    }

    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_in_memory_db_migrates_to_latest_version() {
        let conn = Connection::open_in_memory().unwrap();
        let ver = apply_schema_migrations(&conn).unwrap();
        assert_eq!(ver, LATEST_SCHEMA_VERSION);
        assert_eq!(read_schema_version(&conn).unwrap(), LATEST_SCHEMA_VERSION);
    }

    #[test]
    fn legacy_unversioned_db_upgrades_preserving_rows_and_backfilling_fts_rowid() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE user_profile (
                id TEXT PRIMARY KEY,
                display_name TEXT NOT NULL,
                email TEXT,
                role TEXT NOT NULL,
                organization TEXT NOT NULL,
                ui_language TEXT NOT NULL DEFAULT 'de',
                preferred_output_language TEXT NOT NULL DEFAULT 'de',
                writing_style TEXT NOT NULL,
                tone_instructions TEXT NOT NULL,
                active_projects_json TEXT NOT NULL DEFAULT '[]',
                self_voiceprint_blob BLOB,
                auto_record_meetings INTEGER NOT NULL DEFAULT 1,
                consent_reminder_enabled INTEGER NOT NULL DEFAULT 1,
                retention_days INTEGER NOT NULL DEFAULT 90,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE persons (
                id TEXT PRIMARY KEY,
                full_name TEXT NOT NULL,
                email TEXT,
                company TEXT,
                role_notes TEXT NOT NULL DEFAULT '',
                voiceprint_blob BLOB,
                voiceprint_samples INTEGER NOT NULL DEFAULT 0,
                voiceprint_confidence REAL NOT NULL DEFAULT 0.0,
                open_commitments_json TEXT NOT NULL DEFAULT '[]',
                last_seen_at TEXT
            );
            CREATE TABLE meeting_participants (
                meeting_id TEXT NOT NULL,
                speaker_label TEXT NOT NULL,
                display_name TEXT NOT NULL,
                person_id TEXT,
                email TEXT,
                is_self INTEGER NOT NULL DEFAULT 0,
                identification_source TEXT NOT NULL,
                confidence REAL NOT NULL DEFAULT 0.0,
                talk_time_ms INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (meeting_id, speaker_label)
            );
            CREATE VIRTUAL TABLE memory_fts USING fts5(
                doc_id UNINDEXED,
                source_kind UNINDEXED,
                title,
                body,
                project_tag,
                tokenize = 'unicode61 remove_diacritics 2'
            );
            CREATE TABLE memory_vectors (
                doc_id TEXT PRIMARY KEY,
                source_kind TEXT NOT NULL,
                title TEXT NOT NULL,
                snippet TEXT NOT NULL,
                timestamp TEXT NOT NULL,
                project_tag TEXT,
                metadata_json TEXT NOT NULL DEFAULT '{}',
                embedding_blob BLOB NOT NULL
            );",
        )
        .unwrap();

        conn.execute(
            "INSERT INTO user_profile (id, display_name, role, organization, writing_style, tone_instructions, updated_at)
             VALUES ('default', 'Ada Lovelace', 'Engineer', 'Analytical', 'clear', 'concise', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_fts (doc_id, source_kind, title, body, project_tag)
             VALUES ('doc_legacy_1', 'meeting', 'Legacy Title', 'Legacy body content', 'core')",
            [],
        )
        .unwrap();
        let expected_fts_rowid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO memory_vectors (doc_id, source_kind, title, snippet, timestamp, project_tag, metadata_json, embedding_blob)
             VALUES ('doc_legacy_1', 'meeting', 'Legacy Title', 'Legacy body', '2026-01-01T00:00:00Z', 'core', '{}', X'0000803F')",
            [],
        )
        .unwrap();

        assert_eq!(read_schema_version(&conn).unwrap(), 0);
        let ver = apply_schema_migrations(&conn).unwrap();
        assert_eq!(ver, LATEST_SCHEMA_VERSION);
        assert_eq!(read_schema_version(&conn).unwrap(), LATEST_SCHEMA_VERSION);

        let (name, width, model): (String, String, String) = conn
            .query_row(
                "SELECT display_name, meeting_content_width, self_voiceprint_model FROM user_profile WHERE id = 'default'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(name, "Ada Lovelace");
        assert_eq!(width, "standard");
        assert_eq!(model, "dsp_v1");

        let backfilled_rowid: Option<i64> = conn
            .query_row(
                "SELECT fts_rowid FROM memory_vectors WHERE doc_id = 'doc_legacy_1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(backfilled_rowid, Some(expected_fts_rowid));

        // Migration v4 must add `calendar_description` cleanly to existing `meetings` table.
        let has_cal_desc_col: bool = conn
            .prepare("SELECT name FROM pragma_table_info('meetings') WHERE name = 'calendar_description'")
            .unwrap()
            .query_row([], |r| r.get::<_, String>(0))
            .is_ok();
        assert!(has_cal_desc_col);

        // Migration v5/v6 must add completion provenance & screenshot columns cleanly to `context_tasks`.
        for col in [
            "completed_at",
            "completion_source",
            "completion_evidence",
            "completion_app",
            "screenshot_data_url",
        ] {
            let exists: bool = conn
                .prepare("SELECT name FROM pragma_table_info('context_tasks') WHERE name = ?1")
                .unwrap()
                .query_row([col], |r| r.get::<_, String>(0))
                .is_ok();
            assert!(exists, "missing v5/v6 column context_tasks.{col}");
        }

        // Migration v7 must add misspelling & provenance columns cleanly to `custom_vocabulary`.
        for col in ["misspellings_json", "source", "use_count", "last_used_at"] {
            let exists: bool = conn
                .prepare("SELECT name FROM pragma_table_info('custom_vocabulary') WHERE name = ?1")
                .unwrap()
                .query_row([col], |r| r.get::<_, String>(0))
                .is_ok();
            assert!(exists, "missing v7 column custom_vocabulary.{col}");
        }
    }

    #[test]
    fn future_schema_version_fails_closed() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 999u32).unwrap();
        let err = apply_schema_migrations(&conn).unwrap_err();
        assert!(err.to_string().contains("999"));
    }

    #[test]
    fn reapplying_migrations_on_current_db_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(
            apply_schema_migrations(&conn).unwrap(),
            LATEST_SCHEMA_VERSION
        );
        assert_eq!(
            apply_schema_migrations(&conn).unwrap(),
            LATEST_SCHEMA_VERSION
        );
    }
}
