//! Password-protected backups. The live database is encrypted with a key from this Mac's
//! keychain, so a plain file copy could not be opened anywhere else.
use crate::{append_path_suffix, migrations, StorageEngine};
use anyhow::{Context, Result};
use rusqlite::{params, Connection, DatabaseName, OpenFlags};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MIN_BACKUP_PASSWORD_CHARS: usize = 8;
const PENDING_SUFFIX: &str = ".restore-pending";
const PREVIOUS_SUFFIX: &str = ".before-restore";
const PREVIOUS_MAX_AGE: Duration = Duration::from_secs(30 * 86_400);

fn open_with_key(path: &Path, pragma_key: &str) -> Result<Connection> {
    if !path.is_file() {
        anyhow::bail!("File {path:?} does not exist");
    }
    // ATTACH inherits these flags, and the export has to create the attached file
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    conn.pragma_update(None, "key", pragma_key)?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(conn)
}

/// Copies the opened database into a new file with a different key.
fn export_to(conn: &Connection, target: &Path, key: &str) -> Result<()> {
    let _ = std::fs::remove_file(target);
    let version = migrations::read_schema_version(conn)?;
    conn.execute(
        "ATTACH DATABASE ?1 AS target KEY ?2",
        params![target.to_string_lossy(), key],
    )?;
    // sqlcipher_export does not carry the schema version over
    let copied = conn
        .query_row("SELECT sqlcipher_export('target')", [], |_| Ok(()))
        .and_then(|_| {
            conn.pragma_update(
                Some(DatabaseName::Attached("target")),
                "user_version",
                version,
            )
        });
    conn.execute_batch("DETACH DATABASE target")?;
    copied?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Moves a closed database including its write-ahead log. The main file goes first: if that
/// fails, nothing has changed.
fn rename_with_sidecars(from: &Path, to: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(append_path_suffix(to, suffix));
    }
    std::fs::rename(from, to)?;
    for suffix in ["-wal", "-shm"] {
        let source = append_path_suffix(from, suffix);
        if source.exists() {
            std::fs::rename(&source, append_path_suffix(to, suffix))?;
        }
    }
    Ok(())
}

impl StorageEngine {
    fn raw_master_key(&self) -> Result<String> {
        Ok(format!(
            "x'{}'",
            self.secrets.get_or_create_db_master_key_hex()?
        ))
    }

    /// Writes everything in the database into `target`, encrypted with `password`.
    /// API keys live outside the database and are not included.
    pub fn create_backup(&self, target: &Path, password: &str) -> Result<()> {
        if password.chars().count() < MIN_BACKUP_PASSWORD_CHARS {
            anyhow::bail!("Das Passwort braucht mindestens {MIN_BACKUP_PASSWORD_CHARS} Zeichen.");
        }
        // Own connection: a large export must not block recording or dictation
        let source = open_with_key(&self.db_path, &self.raw_master_key()?)?;
        let partial = append_path_suffix(target, ".partial");
        let result = export_to(&source, &partial, password)
            .and_then(|_| open_with_key(&partial, password).map(drop))
            .and_then(|_| Ok(std::fs::rename(&partial, target)?));
        if result.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        result.context("Backup konnte nicht geschrieben werden")
    }

    /// Checks a backup and prepares it. It replaces the database on the next app start, see
    /// `apply_pending_restore`.
    pub fn stage_restore(&self, backup: &Path, password: &str) -> Result<()> {
        let source = open_with_key(backup, password)
            .map_err(|_| anyhow::anyhow!("Falsches Passwort oder keine backtext-Sicherung."))?;
        let known: i64 = source.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN ('meetings', 'user_profile')",
            [],
            |r| r.get(0),
        )?;
        if known != 2 {
            anyhow::bail!("Diese Datei ist keine backtext-Sicherung.");
        }
        if migrations::read_schema_version(&source)? > migrations::LATEST_SCHEMA_VERSION {
            anyhow::bail!(
                "Die Sicherung stammt aus einer neueren backtext-Version. Bitte zuerst backtext aktualisieren."
            );
        }
        let key = self.raw_master_key()?;
        let partial = append_path_suffix(&self.db_path, ".restore-partial");
        let result = export_to(&source, &partial, &key)
            .and_then(|_| open_with_key(&partial, &key).map(drop))
            .and_then(|_| {
                Ok(std::fs::rename(
                    &partial,
                    append_path_suffix(&self.db_path, PENDING_SUFFIX),
                )?)
            });
        if result.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        result.context("Sicherung konnte nicht eingelesen werden")
    }

    /// Swaps in a prepared backup. Must run before the database is opened. The replaced
    /// database stays next to it as `*.before-restore` for 30 days.
    pub fn apply_pending_restore(db_path: &Path) -> Result<bool> {
        let pending = append_path_suffix(db_path, PENDING_SUFFIX);
        if !pending.exists() {
            return Ok(false);
        }
        // After an interrupted swap the database is already gone and only the last step is left
        let previous = append_path_suffix(db_path, PREVIOUS_SUFFIX);
        let replaces = db_path.exists();
        if replaces {
            rename_with_sidecars(db_path, &previous)?;
            // Starts the 30 days now instead of at the last write
            let _ = std::fs::File::options()
                .append(true)
                .open(&previous)
                .and_then(|f| f.set_modified(SystemTime::now()));
        }
        if let Err(err) = std::fs::rename(&pending, db_path) {
            // Without this the app would start with a new, empty database
            if replaces {
                rename_with_sidecars(&previous, db_path)?;
            }
            return Err(err.into());
        }
        Ok(true)
    }

    pub fn purge_replaced_database(&self) {
        let previous: PathBuf = append_path_suffix(&self.db_path, PREVIOUS_SUFFIX);
        let expired = std::fs::metadata(&previous)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > PREVIOUS_MAX_AGE);
        if expired {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(append_path_suffix(&previous, suffix));
            }
        }
    }
}
