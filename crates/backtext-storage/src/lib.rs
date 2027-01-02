pub mod backup;
pub mod cloud_sync;
pub mod granola_import;
pub mod migrations;
pub mod secrets;
pub mod seed;

mod context_store;
mod context_tasks;
mod live_assist;
mod meetings;
mod persons;
mod recipe_schedules;
mod search;
mod settings;
#[cfg(test)]
mod tests;
pub mod trash;

use anyhow::{Context, Result};
use backtext_core::*;
use chrono::{DateTime, Duration, Utc};
use parking_lot::Mutex;
use rusqlite::Connection;
use secrets::SecretVault;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use context_tasks::ContextTaskEdit;

const SQLITE_PLAINTEXT_HEADER: &[u8; 16] = b"SQLite format 3\0";

#[derive(Clone)]
pub struct StorageEngine {
    pub(crate) db_path: PathBuf,
    pub(crate) conn: Arc<Mutex<Connection>>,
    pub(crate) secrets: SecretVault,
    pub(crate) db_encrypted: bool,
}

pub(crate) fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|err| {
            eprintln!("backtext-storage: invalid timestamp '{s}': {err}");
            DateTime::<Utc>::UNIX_EPOCH
        })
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
        let _: i64 =
            verify_conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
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

impl StorageEngine {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_internal(path.as_ref(), false)
    }

    /// Opens an encrypted SQLCipher replica database for `backtext-sync-server`.
    /// Uses an isolated `0600` file-only master key inside `path`'s directory (never touching
    /// the desktop app's macOS Keychain) and skips demo-data seeding so an empty or purged
    /// replica never exposes fake meetings or persons.
    pub fn open_replica(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_internal(path.as_ref(), true)
    }

    fn open_internal(path: &Path, is_replica: bool) -> Result<Self> {
        let db_path = path.to_path_buf();
        let vault_dir = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        std::fs::create_dir_all(&vault_dir)
            .with_context(|| format!("Failed to create storage directory {:?}", vault_dir))?;

        let secrets = if is_replica {
            SecretVault::open_file_only(&vault_dir)
        } else {
            SecretVault::open(&vault_dir)
        };
        let key_hex = secrets.get_or_create_db_master_key_hex()?;

        // Auto-migrate legacy unencrypted v0.1.0 SQLite DB in place to AES-256 SQLCipher
        if db_path.exists() && file_is_plaintext_sqlite(&db_path) {
            migrate_plaintext_to_sqlcipher(&db_path, &key_hex).with_context(|| {
                format!(
                    "Failed to migrate plaintext database {:?} to SQLCipher",
                    db_path
                )
            })?;
        }

        let conn = Connection::open(&db_path)
            .with_context(|| format!("Failed to open SQLite database at {:?}", db_path))?;

        conn.execute_batch(&format!("PRAGMA key = \"x'{key_hex}'\";"))
            .with_context(|| "Failed to apply SQLCipher PRAGMA key")?;

        let cipher_version: String = conn
            .query_row("PRAGMA cipher_version;", [], |r| r.get::<_, String>(0))
            .with_context(|| {
                "SQLCipher cipher_version check failed (refusing unencrypted fallback)"
            })?;
        if cipher_version.is_empty() {
            anyhow::bail!(
                "SQLCipher is not active on opened connection (refusing unencrypted fallback)"
            );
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
        migrations::apply_schema_migrations(&conn)?;

        let engine = Self {
            db_path,
            conn: Arc::new(Mutex::new(conn)),
            secrets,
            db_encrypted: true,
        };
        if is_replica {
            engine.ensure_replica_policy_initialized()?;
        } else {
            engine.ensure_defaults_seeded()?;
        }
        Ok(engine)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::open_in_memory_internal(false)
    }

    pub fn open_in_memory_replica() -> Result<Self> {
        Self::open_in_memory_internal(true)
    }

    fn open_in_memory_internal(is_replica: bool) -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        migrations::apply_schema_migrations(&conn)?;
        let engine = Self {
            db_path: PathBuf::from(":memory:"),
            conn: Arc::new(Mutex::new(conn)),
            secrets: SecretVault::open_ephemeral(),
            db_encrypted: false,
        };
        if is_replica {
            engine.ensure_replica_policy_initialized()?;
        } else {
            engine.ensure_defaults_seeded()?;
        }
        Ok(engine)
    }

    pub fn schema_version(&self) -> Result<u32> {
        migrations::read_schema_version(&self.conn.lock())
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
        let token = self
            .secrets
            .get_or_create_secret(secrets::KEY_HTTP_API_TOKEN, || {
                let mut raw = [0u8; 32];
                rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut raw);
                hex::encode(raw)
            })?;

        if self.db_path != Path::new(":memory:") {
            let parent = self
                .db_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let _dir_lock = secrets::vault_dir_mutex(parent);
            let _dir_guard = _dir_lock.lock();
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
            conn.query_row("SELECT COUNT(*) FROM user_profile", [], |r| {
                r.get::<_, i64>(0)
            })? > 0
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
            self.save_person_voiceprint(
                &person.id,
                &vp,
                person.voiceprint_samples,
                person.voiceprint_confidence,
            )?;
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
}
