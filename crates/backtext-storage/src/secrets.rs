use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use anyhow::{bail, Context, Result};
use parking_lot::Mutex;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

static VAULT_DIR_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

pub(crate) fn vault_dir_mutex(dir: &Path) -> Arc<Mutex<()>> {
    let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let map = VAULT_DIR_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

pub const KEY_DB_MASTER: &str = "db_master_key";
pub const KEY_OPENAI: &str = "openai_api_key";
pub const KEY_ANTHROPIC: &str = "anthropic_api_key";
pub const KEY_GEMINI: &str = "gemini_api_key";
pub const KEY_OPENROUTER: &str = "openrouter_api_key";
pub const KEY_PRIMALABS: &str = "primalabs_api_key";
pub const KEY_DEEPGRAM: &str = "deepgram_api_key";
pub const KEY_GROQ: &str = "groq_api_key";
pub const KEY_HTTP_API_TOKEN: &str = "http_api_token";
pub const KEY_CLOUD_SYNC_TOKEN: &str = "cloud_sync_token";

pub fn custom_llm_secret_key(endpoint_id: &str) -> String {
    format!("custom_llm_api_key:{endpoint_id}")
}

const VAULT_V3_MAGIC: &[u8; 5] = b"BTKV3";
const VAULT_V3_SALT_LEN: usize = 32;
const VAULT_NONCE_LEN: usize = 12;
const VAULT_V3_INFO: &[u8] = b"backtext-vault-v3";

#[derive(Default)]
struct VaultState {
    cache: HashMap<String, String>,
    master_key_resolved: bool,
    file_cache_loaded: bool,
    file_corrupted: bool,
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn hkdf_sha256_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let prk = hmac_sha256(salt, ikm);
    let mut info_counter = Vec::with_capacity(info.len() + 1);
    info_counter.extend_from_slice(info);
    info_counter.push(0x01);
    hmac_sha256(&prk, &info_counter)
}

pub(crate) fn write_atomic_0600(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("vault");
    let tmp_path = parent.join(format!(
        ".{file_name}.tmp.{}",
        uuid::Uuid::new_v4().simple()
    ));

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp_path)
            .with_context(|| format!("Failed to create temp vault file {:?}", tmp_path))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }

    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("Failed to replace {:?}", path));
    }
    Ok(())
}

fn write_new_atomic_0600(path: &Path, bytes: &[u8]) -> Result<bool> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("vault");
    let tmp_path = parent.join(format!(
        ".{file_name}.tmp.{}",
        uuid::Uuid::new_v4().simple()
    ));

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp_path)
            .with_context(|| format!("Failed to create temp vault file {:?}", tmp_path))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }

    match std::fs::hard_link(&tmp_path, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp_path);
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&tmp_path);
            Ok(false)
        }
        Err(_) => {
            let _ = std::fs::remove_file(&tmp_path);
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(path) {
                Ok(mut f) => {
                    if let Err(err) = f.write_all(bytes).and_then(|_| f.sync_all()) {
                        drop(f);
                        let _ = std::fs::remove_file(path);
                        return Err(err).with_context(|| format!("Failed to write {:?}", path));
                    }
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ =
                            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
                    }
                    Ok(true)
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(err) => Err(err).with_context(|| format!("Failed to create {:?}", path)),
            }
        }
    }
}

/// Single-Master Envelope Vault:
/// - Only a SINGLE master key (`db_master_key`) is stored in macOS Keychain (or `0600` `master.key`
///   outside macOS / in CI mode) — never serialized inside `secrets.vault.enc`.
/// - All API keys (OpenRouter, PrimaLabs, Anthropic, OpenAI, Gemini, Deepgram, Groq) are stored
///   inside the atomic `0600` AES-256-GCM encrypted `secrets.vault.enc` using HKDF-SHA256 with a
///   per-write random salt and random nonce (with legacy v2 read + auto-migration support).
#[derive(Clone)]
pub struct SecretVault {
    vault_dir: PathBuf,
    backend_name: String,
    #[allow(dead_code)]
    force_file_only: bool,
    state: Arc<Mutex<VaultState>>,
}

impl SecretVault {
    pub fn open(vault_dir: impl AsRef<Path>) -> Self {
        let dir = vault_dir.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&dir);
        let backend_name = Self::detect_backend_name(false);
        Self {
            vault_dir: dir,
            backend_name,
            force_file_only: false,
            state: Arc::new(Mutex::new(VaultState::default())),
        }
    }

    /// Opens a file-only vault (`0600` `master.key` inside `vault_dir`) that never reads or
    /// writes the macOS Keychain — used by isolated `backtext-sync-server` replica databases.
    pub fn open_file_only(vault_dir: impl AsRef<Path>) -> Self {
        let dir = vault_dir.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&dir);
        let backend_name = Self::detect_backend_name(true);
        Self {
            vault_dir: dir,
            backend_name,
            force_file_only: true,
            state: Arc::new(Mutex::new(VaultState::default())),
        }
    }

    pub fn open_ephemeral() -> Self {
        Self {
            vault_dir: PathBuf::from(":memory:"),
            backend_name: "in-memory-ephemeral".to_string(),
            force_file_only: false,
            state: Arc::new(Mutex::new(VaultState {
                cache: HashMap::new(),
                master_key_resolved: true,
                file_cache_loaded: true,
                file_corrupted: false,
            })),
        }
    }

    fn detect_backend_name(file_only: bool) -> String {
        #[cfg(target_os = "macos")]
        {
            if file_only {
                "HKDF AES-256-GCM Local Vault (0600, file-only)".to_string()
            } else if std::env::var("CI").is_ok()
                || std::env::var("BACKTEXT_VAULT_FILE_ONLY").is_ok()
            {
                "AES-256-GCM Local Vault (CI)".to_string()
            } else {
                "macOS Keychain (Single Master Key + HKDF AES-256-GCM Vault)".to_string()
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = file_only;
            "HKDF AES-256-GCM Local Vault (0600)".to_string()
        }
    }

    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    #[cfg(target_os = "macos")]
    fn use_macos_keychain(&self) -> bool {
        !self.force_file_only
            && self.vault_dir != Path::new(":memory:")
            && std::env::var("CI").is_err()
            && std::env::var("BACKTEXT_VAULT_FILE_ONLY").is_err()
    }

    fn lock_vault_dir(&self) -> Option<Arc<Mutex<()>>> {
        if self.vault_dir == Path::new(":memory:") {
            None
        } else {
            Some(vault_dir_mutex(&self.vault_dir))
        }
    }

    fn file_vault_path(&self) -> PathBuf {
        self.vault_dir.join("secrets.vault.enc")
    }

    fn master_key_file_path(&self) -> PathBuf {
        self.vault_dir.join("master.key")
    }

    fn derive_legacy_v2_key(&self) -> [u8; 32] {
        let user = std::env::var("USER").unwrap_or_else(|_| "antigravity".into());
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        let seed = format!(
            "backtext::vault::v2::{user}::{home}::{}",
            self.vault_dir.display()
        );
        Sha256::digest(seed.as_bytes()).into()
    }

    fn derive_legacy_v3_key(&self, master_hex: &str) -> [u8; 32] {
        let seed = format!(
            "backtext::vault::v3::envelope::{master_hex}::{}",
            self.vault_dir.display()
        );
        Sha256::digest(seed.as_bytes()).into()
    }

    fn decrypt_raw_payload(
        raw: &[u8],
        key: &[u8; 32],
        aad: &[u8],
    ) -> Option<HashMap<String, String>> {
        if raw.len() <= VAULT_NONCE_LEN {
            return None;
        }
        let cipher = Aes256Gcm::new_from_slice(key).ok()?;
        let nonce = Nonce::from_slice(&raw[..VAULT_NONCE_LEN]);
        let plain = cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &raw[VAULT_NONCE_LEN..],
                    aad,
                },
            )
            .ok()?;
        serde_json::from_slice(&plain).ok()
    }

    fn backup_corrupted_vault_file(&self, path: &Path) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backup = self
            .vault_dir
            .join(format!("secrets.vault.enc.corrupt.{ts}"));
        if !backup.exists() {
            let _ = std::fs::copy(path, &backup);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o600));
            }
        }
    }

    fn persist_master_key(&self, key_hex: &str) -> Result<()> {
        if self.vault_dir == Path::new(":memory:") {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if self.use_macos_keychain() {
            let entry = keyring::Entry::new("ai.backtext.desktop", KEY_DB_MASTER)
                .map_err(|e| anyhow::anyhow!("Failed to open macOS Keychain entry: {e}"))?;
            entry.set_password(key_hex).map_err(|e| {
                anyhow::anyhow!("Failed to store master key in macOS Keychain: {e}")
            })?;
            return Ok(());
        }
        write_atomic_0600(&self.master_key_file_path(), key_hex.as_bytes())
    }

    fn persist_master_key_if_absent(&self, key_hex: &str) -> Result<String> {
        if self.vault_dir == Path::new(":memory:") {
            return Ok(key_hex.to_string());
        }
        #[cfg(target_os = "macos")]
        if self.use_macos_keychain() {
            let entry = keyring::Entry::new("ai.backtext.desktop", KEY_DB_MASTER)
                .map_err(|e| anyhow::anyhow!("Failed to open macOS Keychain entry: {e}"))?;
            if let Ok(existing) = entry.get_password() {
                let trimmed = existing.trim();
                if !trimmed.is_empty() {
                    return Ok(trimmed.to_string());
                }
            }
            entry.set_password(key_hex).map_err(|e| {
                anyhow::anyhow!("Failed to store master key in macOS Keychain: {e}")
            })?;
            return Ok(key_hex.to_string());
        }
        let mk_path = self.master_key_file_path();
        if write_new_atomic_0600(&mk_path, key_hex.as_bytes())? {
            return Ok(key_hex.to_string());
        }
        let raw = std::fs::read_to_string(&mk_path)
            .with_context(|| format!("Failed to read existing master key at {:?}", mk_path))?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            write_atomic_0600(&mk_path, key_hex.as_bytes())?;
            return Ok(key_hex.to_string());
        }
        Ok(trimmed.to_string())
    }

    fn delete_persisted_master_key(&self) -> Result<()> {
        if self.vault_dir == Path::new(":memory:") {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if self.use_macos_keychain() {
            let entry = keyring::Entry::new("ai.backtext.desktop", KEY_DB_MASTER)
                .map_err(|e| anyhow::anyhow!("Failed to open macOS Keychain entry: {e}"))?;
            if let Err(err) = entry.delete_credential() {
                if !matches!(err, keyring::Error::NoEntry) {
                    return Err(anyhow::anyhow!(
                        "Failed to delete master key from Keychain: {err}"
                    ));
                }
            }
            return Ok(());
        }
        let mk_path = self.master_key_file_path();
        if mk_path.exists() {
            std::fs::remove_file(&mk_path)?;
        }
        Ok(())
    }

    fn resolve_master_once_locked(&self, st: &mut VaultState) {
        if self.vault_dir == Path::new(":memory:") {
            st.master_key_resolved = true;
            return;
        }

        #[cfg(target_os = "macos")]
        if self.use_macos_keychain() {
            if st.master_key_resolved {
                return;
            }
            st.master_key_resolved = true;
            match keyring::Entry::new("ai.backtext.desktop", KEY_DB_MASTER) {
                Ok(entry) => match entry.get_password() {
                    Ok(pwd) => {
                        let trimmed = pwd.trim();
                        if !trimmed.is_empty() {
                            st.cache
                                .insert(KEY_DB_MASTER.to_string(), trimmed.to_string());
                        }
                    }
                    Err(keyring::Error::NoEntry) => {}
                    Err(err) => {
                        eprintln!(
                            "SecretVault: failed to read master key from macOS Keychain: {err}"
                        );
                    }
                },
                Err(err) => {
                    eprintln!("SecretVault: failed to initialize Keychain handle: {err}");
                }
            }
            return;
        }

        if st
            .cache
            .get(KEY_DB_MASTER)
            .map(|s| !s.is_empty())
            .unwrap_or(false)
        {
            st.master_key_resolved = true;
            return;
        }
        let mk_path = self.master_key_file_path();
        if let Ok(raw) = std::fs::read_to_string(&mk_path) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                st.cache
                    .insert(KEY_DB_MASTER.to_string(), trimmed.to_string());
                st.master_key_resolved = true;
            }
        }
    }

    fn load_file_map_locked(&self, st: &mut VaultState) -> Result<(HashMap<String, String>, bool)> {
        if self.vault_dir == Path::new(":memory:") {
            return Ok((HashMap::new(), false));
        }
        let path = self.file_vault_path();
        let raw = match std::fs::read(&path) {
            Ok(b) => b,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((HashMap::new(), false));
            }
            Err(err) => return Err(err).with_context(|| format!("Failed to read {:?}", path)),
        };
        if raw.is_empty() {
            return Ok((HashMap::new(), false));
        }

        let master_hex = st.cache.get(KEY_DB_MASTER).cloned();

        // 1. Current HKDF v3 envelope: BTKV3 || salt(32) || nonce(12) || ciphertext
        if raw.starts_with(VAULT_V3_MAGIC) {
            let min_len = VAULT_V3_MAGIC.len() + VAULT_V3_SALT_LEN + VAULT_NONCE_LEN + 1;
            if raw.len() >= min_len {
                let salt_start = VAULT_V3_MAGIC.len();
                let nonce_start = salt_start + VAULT_V3_SALT_LEN;
                let salt = &raw[salt_start..nonce_start];
                let mut aad = Vec::with_capacity(VAULT_V3_MAGIC.len() + VAULT_V3_SALT_LEN);
                aad.extend_from_slice(VAULT_V3_MAGIC);
                aad.extend_from_slice(salt);
                if let Some(ref mh) = master_hex {
                    if !mh.is_empty() {
                        let key = hkdf_sha256_32(mh.as_bytes(), salt, VAULT_V3_INFO);
                        if let Some(map) =
                            Self::decrypt_raw_payload(&raw[nonce_start..], &key, &aad)
                        {
                            return Ok((map, false));
                        }
                    }
                }
            }
            self.backup_corrupted_vault_file(&path);
            st.file_corrupted = true;
            bail!(
                "Failed to decrypt v3 secrets vault at {:?}; backup preserved",
                path
            );
        }

        // 2. Legacy pre-HKDF v3 envelope
        if let Some(ref mh) = master_hex {
            if !mh.is_empty() {
                let key = self.derive_legacy_v3_key(mh);
                if let Some(map) = Self::decrypt_raw_payload(&raw, &key, &[]) {
                    return Ok((map, true));
                }
            }
        }

        // 3. Legacy v2 deterministic file key fallback (rescue master & API keys for migration)
        let legacy_key = self.derive_legacy_v2_key();
        if let Some(mut map) = Self::decrypt_raw_payload(&raw, &legacy_key, &[]) {
            if let Some(migrated_master) = map.remove(KEY_DB_MASTER) {
                if !migrated_master.is_empty() && !st.cache.contains_key(KEY_DB_MASTER) {
                    match self.persist_master_key_if_absent(&migrated_master) {
                        Ok(persisted) => {
                            st.cache.insert(KEY_DB_MASTER.to_string(), persisted);
                        }
                        Err(err) => {
                            eprintln!("SecretVault: failed to persist migrated master key: {err}");
                            st.cache.insert(KEY_DB_MASTER.to_string(), migrated_master);
                        }
                    }
                }
            }
            return Ok((map, true));
        }

        self.backup_corrupted_vault_file(&path);
        st.file_corrupted = true;
        bail!(
            "Existing secrets vault at {:?} could not be decrypted; backed up and refusing to overwrite",
            path
        );
    }

    fn save_file_map_locked(
        &self,
        st: &mut VaultState,
        map: &HashMap<String, String>,
    ) -> Result<()> {
        if self.vault_dir == Path::new(":memory:") {
            return Ok(());
        }
        if st.file_corrupted {
            bail!(
                "Refusing to overwrite corrupted secrets vault; inspect backup in {:?}",
                self.vault_dir
            );
        }

        // Ensure master key exists outside the encrypted vault file
        self.resolve_master_once_locked(st);
        let master_hex = match st
            .cache
            .get(KEY_DB_MASTER)
            .cloned()
            .filter(|s| !s.is_empty())
        {
            Some(mh) => mh,
            None => {
                let mut raw = [0u8; 32];
                rand::thread_rng().fill_bytes(&mut raw);
                let generated = hex::encode(raw);
                let persisted = self.persist_master_key_if_absent(&generated)?;
                st.master_key_resolved = true;
                st.cache
                    .insert(KEY_DB_MASTER.to_string(), persisted.clone());
                persisted
            }
        };

        // Never store KEY_DB_MASTER inside secrets.vault.enc
        let mut clean_map: HashMap<&String, &String> = HashMap::new();
        for (k, v) in map {
            if k != KEY_DB_MASTER && !v.is_empty() {
                clean_map.insert(k, v);
            }
        }

        let mut salt = [0u8; VAULT_V3_SALT_LEN];
        let mut nonce_bytes = [0u8; VAULT_NONCE_LEN];
        let mut rng = rand::thread_rng();
        rng.fill_bytes(&mut salt);
        rng.fill_bytes(&mut nonce_bytes);

        let key = hkdf_sha256_32(master_hex.as_bytes(), &salt, VAULT_V3_INFO);
        let mut aad = Vec::with_capacity(VAULT_V3_MAGIC.len() + VAULT_V3_SALT_LEN);
        aad.extend_from_slice(VAULT_V3_MAGIC);
        aad.extend_from_slice(&salt);

        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|e| anyhow::anyhow!("Cipher init error: {e}"))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let json = serde_json::to_vec(&clean_map)?;
        let encrypted = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: json.as_slice(),
                    aad: &aad,
                },
            )
            .map_err(|e| anyhow::anyhow!("Vault encrypt error: {e}"))?;

        let mut payload = Vec::with_capacity(
            VAULT_V3_MAGIC.len() + VAULT_V3_SALT_LEN + VAULT_NONCE_LEN + encrypted.len(),
        );
        payload.extend_from_slice(VAULT_V3_MAGIC);
        payload.extend_from_slice(&salt);
        payload.extend_from_slice(&nonce_bytes);
        payload.extend_from_slice(&encrypted);

        write_atomic_0600(&self.file_vault_path(), &payload)?;
        st.file_cache_loaded = true;
        Ok(())
    }

    /// Loads the encrypted local vault file into the in-memory cache once per session.
    fn ensure_loaded_locked(&self, st: &mut VaultState) -> Result<()> {
        self.resolve_master_once_locked(st);
        if st.file_cache_loaded {
            return Ok(());
        }
        let (map, migrated_legacy) = self.load_file_map_locked(st)?;
        if self.file_vault_path().exists() {
            st.file_cache_loaded = true;
        }
        for (k, v) in &map {
            if !v.is_empty() && k != KEY_DB_MASTER {
                st.cache.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if migrated_legacy
            && !st
                .cache
                .get(KEY_DB_MASTER)
                .map(|s| s.is_empty())
                .unwrap_or(true)
        {
            if let Err(err) = self.save_file_map_locked(st, &map) {
                eprintln!("SecretVault: failed to upgrade legacy vault to v3: {err}");
            }
        }
        Ok(())
    }

    pub fn set_secret(&self, name: &str, value: &str) -> Result<()> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return self.delete_secret(name);
        }

        let _dir_lock = self.lock_vault_dir();
        let _dir_guard = _dir_lock.as_ref().map(|m| m.lock());
        let mut st = self.state.lock();
        if name == KEY_DB_MASTER {
            self.persist_master_key(trimmed)?;
            st.master_key_resolved = true;
            st.cache
                .insert(KEY_DB_MASTER.to_string(), trimmed.to_string());
            return Ok(());
        }

        self.ensure_loaded_locked(&mut st)?;
        st.cache.insert(name.to_string(), trimmed.to_string());
        let file_map: HashMap<String, String> = st
            .cache
            .iter()
            .filter(|(k, v)| k.as_str() != KEY_DB_MASTER && !v.is_empty())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.save_file_map_locked(&mut st, &file_map)?;
        Ok(())
    }

    pub fn delete_secret(&self, name: &str) -> Result<()> {
        let _dir_lock = self.lock_vault_dir();
        let _dir_guard = _dir_lock.as_ref().map(|m| m.lock());
        let mut st = self.state.lock();
        if name == KEY_DB_MASTER {
            self.delete_persisted_master_key()?;
            st.cache.remove(KEY_DB_MASTER);
            st.master_key_resolved = false;
            return Ok(());
        }

        self.ensure_loaded_locked(&mut st)?;
        st.cache.remove(name);
        let file_map: HashMap<String, String> = st
            .cache
            .iter()
            .filter(|(k, v)| k.as_str() != KEY_DB_MASTER && !v.is_empty())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.save_file_map_locked(&mut st, &file_map)?;
        Ok(())
    }

    pub fn get_secret(&self, name: &str) -> Option<String> {
        {
            let _dir_lock = self.lock_vault_dir();
            let _dir_guard = _dir_lock.as_ref().map(|m| m.lock());
            let mut st = self.state.lock();
            if let Some(v) = st.cache.get(name) {
                if !v.is_empty() {
                    return Some(v.clone());
                }
            }

            if name == KEY_DB_MASTER {
                self.resolve_master_once_locked(&mut st);
                if let Some(v) = st.cache.get(KEY_DB_MASTER) {
                    if !v.is_empty() {
                        return Some(v.clone());
                    }
                }
                // Check legacy v2 vault in case a pre-upgrade installation stored db_master_key there
                if let Err(err) = self.ensure_loaded_locked(&mut st) {
                    eprintln!("SecretVault load error while resolving master key: {err}");
                }
                if let Some(v) = st.cache.get(KEY_DB_MASTER) {
                    if !v.is_empty() {
                        return Some(v.clone());
                    }
                }
                return None;
            }

            if let Err(err) = self.ensure_loaded_locked(&mut st) {
                eprintln!("SecretVault load error for '{name}': {err}");
            }
            if let Some(v) = st.cache.get(name) {
                if !v.is_empty() {
                    return Some(v.clone());
                }
            }
        }

        // Environment variable fallback for power users & CI
        let env_name = match name {
            KEY_OPENAI => Some("OPENAI_API_KEY"),
            KEY_ANTHROPIC => Some("ANTHROPIC_API_KEY"),
            KEY_GEMINI => Some("GEMINI_API_KEY"),
            KEY_OPENROUTER => Some("OPENROUTER_API_KEY"),
            KEY_PRIMALABS => Some("PRIMALABS_API_KEY"),
            KEY_DEEPGRAM => Some("DEEPGRAM_API_KEY"),
            _ => backtext_core::COMPAT_LLM_PROVIDERS
                .iter()
                .find(|p| p.secret_key() == name)
                .map(|p| p.env_var),
        };
        if let Some(en) = env_name {
            if let Ok(val) = std::env::var(en) {
                if !val.trim().is_empty() {
                    return Some(val.trim().to_string());
                }
            }
        }
        None
    }

    pub fn has_secret(&self, name: &str) -> bool {
        self.get_secret(name).is_some()
    }

    /// Returns a 64-char hex (256-bit) master key for SQLCipher, generating & persisting one on first run.
    /// Accesses macOS Keychain at most ONCE per app session.
    pub fn get_or_create_db_master_key_hex(&self) -> Result<String> {
        let _dir_lock = self.lock_vault_dir();
        let _dir_guard = _dir_lock.as_ref().map(|m| m.lock());
        let mut st = self.state.lock();

        let is_valid_hex = |s: &str| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit());

        if let Some(existing) = st.cache.get(KEY_DB_MASTER).filter(|s| is_valid_hex(s)) {
            return Ok(existing.clone());
        }

        self.resolve_master_once_locked(&mut st);
        if let Some(existing) = st.cache.get(KEY_DB_MASTER).filter(|s| is_valid_hex(s)) {
            return Ok(existing.clone());
        }

        if let Err(err) = self.ensure_loaded_locked(&mut st) {
            eprintln!("SecretVault load error while resolving master key: {err}");
        }
        if let Some(existing) = st.cache.get(KEY_DB_MASTER).filter(|s| is_valid_hex(s)) {
            return Ok(existing.clone());
        }

        if st.file_corrupted {
            bail!("Refusing to generate new master key while vault file is corrupted");
        }

        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        let hex_key = hex::encode(raw);
        let persisted = self.persist_master_key_if_absent(&hex_key)?;
        st.master_key_resolved = true;
        st.cache
            .insert(KEY_DB_MASTER.to_string(), persisted.clone());
        Ok(persisted)
    }

    pub fn get_or_create_secret<F>(&self, name: &str, generate: F) -> Result<String>
    where
        F: FnOnce() -> String,
    {
        if name == KEY_DB_MASTER {
            bail!("Use get_or_create_db_master_key_hex for KEY_DB_MASTER");
        }

        let _dir_lock = self.lock_vault_dir();
        let _dir_guard = _dir_lock.as_ref().map(|m| m.lock());
        let mut st = self.state.lock();

        if let Some(v) = st.cache.get(name) {
            if !v.is_empty() {
                return Ok(v.clone());
            }
        }

        if st.file_corrupted {
            bail!(
                "Refusing to modify corrupted secrets vault; inspect backup in {:?}",
                self.vault_dir
            );
        }

        self.resolve_master_once_locked(&mut st);

        let (map, migrated_legacy) = self.load_file_map_locked(&mut st)?;
        if self.file_vault_path().exists() {
            st.file_cache_loaded = true;
        }
        for (k, v) in &map {
            if !v.is_empty() && k != KEY_DB_MASTER {
                st.cache.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if migrated_legacy
            && !st
                .cache
                .get(KEY_DB_MASTER)
                .map(|s| s.is_empty())
                .unwrap_or(true)
        {
            if let Err(err) = self.save_file_map_locked(&mut st, &map) {
                eprintln!("SecretVault: failed to upgrade legacy vault to v3: {err}");
            }
        }

        if let Some(v) = st.cache.get(name) {
            if !v.is_empty() {
                return Ok(v.clone());
            }
        }

        let candidate = generate();
        let trimmed = candidate.trim().to_string();
        if trimmed.is_empty() {
            bail!("Refusing to persist empty generated secret for '{name}'");
        }

        st.cache.insert(name.to_string(), trimmed.clone());
        let file_map: HashMap<String, String> = st
            .cache
            .iter()
            .filter(|(k, v)| k.as_str() != KEY_DB_MASTER && !v.is_empty())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.save_file_map_locked(&mut st, &file_map)?;
        Ok(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_secret_vault_roundtrips_and_deletes_keys() {
        let tmp =
            std::env::temp_dir().join(format!("backtext_vault_{}", uuid::Uuid::new_v4().simple()));
        let vault = SecretVault::open(&tmp);
        let master = vault.get_or_create_db_master_key_hex().unwrap();
        assert_eq!(master.len(), 64);

        vault.set_secret(KEY_OPENAI, "sk-test-1234567890").unwrap();
        vault.set_secret(KEY_OPENROUTER, "sk-or-v1-test").unwrap();
        assert_eq!(
            vault.get_secret(KEY_OPENAI).as_deref(),
            Some("sk-test-1234567890")
        );
        assert_eq!(
            vault.get_secret(KEY_OPENROUTER).as_deref(),
            Some("sk-or-v1-test")
        );

        let raw_vault = std::fs::read(tmp.join("secrets.vault.enc")).unwrap();
        assert!(raw_vault.starts_with(VAULT_V3_MAGIC));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(tmp.join("secrets.vault.enc"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Reload in a fresh SecretVault instance — all keys must reload cleanly from encrypted file
        let vault2 = SecretVault::open(&tmp);
        assert_eq!(vault2.get_or_create_db_master_key_hex().unwrap(), master);
        assert_eq!(
            vault2.get_secret(KEY_OPENAI).as_deref(),
            Some("sk-test-1234567890")
        );
        assert_eq!(
            vault2.get_secret(KEY_OPENROUTER).as_deref(),
            Some("sk-or-v1-test")
        );

        vault2.delete_secret(KEY_OPENAI).unwrap();
        assert!(!vault2.has_secret(KEY_OPENAI));
        assert!(vault2.has_secret(KEY_OPENROUTER));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn corrupt_vault_file_is_backed_up_and_never_overwritten() {
        let tmp = std::env::temp_dir().join(format!(
            "backtext_vault_corrupt_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let vault = SecretVault::open(&tmp);
        let _ = vault.get_or_create_db_master_key_hex().unwrap();
        vault.set_secret(KEY_OPENAI, "sk-original").unwrap();

        // Corrupt the vault file
        let vpath = tmp.join("secrets.vault.enc");
        std::fs::write(
            &vpath,
            b"BTKV3-tampered-or-corrupt-payload-bytes-12345678901234567890",
        )
        .unwrap();

        let vault2 = SecretVault::open(&tmp);
        assert!(vault2.get_secret(KEY_OPENAI).is_none());
        // Attempting to write another secret MUST fail rather than silently wiping existing file
        assert!(vault2.set_secret(KEY_GROQ, "gsk-new").is_err());

        let has_backup = std::fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("secrets.vault.enc.corrupt.")
            });
        assert!(
            has_backup,
            "Corrupted vault should be backed up before failing"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn legacy_v2_vault_migrates_cleanly_to_v3() {
        let tmp = std::env::temp_dir().join(format!(
            "backtext_vault_v2_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let vault = SecretVault::open(&tmp);
        let legacy_key = vault.derive_legacy_v2_key();
        let master_hex = "a".repeat(64);
        let mut map = HashMap::new();
        map.insert(KEY_DB_MASTER.to_string(), master_hex.clone());
        map.insert(KEY_ANTHROPIC.to_string(), "sk-ant-legacy".to_string());

        let cipher = Aes256Gcm::new_from_slice(&legacy_key).unwrap();
        let nonce_bytes = [7u8; 12];
        let encrypted = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                serde_json::to_vec(&map).unwrap().as_slice(),
            )
            .unwrap();
        let mut legacy_payload = Vec::new();
        legacy_payload.extend_from_slice(&nonce_bytes);
        legacy_payload.extend_from_slice(&encrypted);
        std::fs::write(tmp.join("secrets.vault.enc"), legacy_payload).unwrap();

        assert_eq!(
            vault.get_secret(KEY_DB_MASTER).as_deref(),
            Some(master_hex.as_str())
        );
        assert_eq!(
            vault.get_secret(KEY_ANTHROPIC).as_deref(),
            Some("sk-ant-legacy")
        );

        // Migrated on load to BTKV3 and master key persisted outside file
        let upgraded = std::fs::read(tmp.join("secrets.vault.enc")).unwrap();
        assert!(upgraded.starts_with(VAULT_V3_MAGIC));
        assert_eq!(
            std::fs::read_to_string(tmp.join("master.key"))
                .unwrap()
                .trim(),
            master_hex
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn concurrent_storage_opens_in_shared_dir_never_corrupt_vault() {
        let shared_dir = std::env::temp_dir().join(format!(
            "backtext_vault_concurrent_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&shared_dir).unwrap();

        let n = 8;
        let barrier = Arc::new(std::sync::Barrier::new(n));
        let mut handles = Vec::with_capacity(n);

        for i in 0..n {
            let dir = shared_dir.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                let engine = crate::StorageEngine::open(dir.join(format!("db_{i}.db"))).unwrap();
                let master = engine.secrets().get_or_create_db_master_key_hex().unwrap();
                b.wait();
                let http_token = engine.get_or_create_http_token().unwrap();
                (master, http_token)
            }));
        }

        let results: Vec<(String, String)> = handles
            .into_iter()
            .map(|h| h.join().expect("worker thread panicked"))
            .collect();

        let (first_master, first_token) = &results[0];
        assert_eq!(first_master.len(), 64);
        assert!(first_master.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(first_token.len(), 64);
        assert!(first_token.chars().all(|c| c.is_ascii_hexdigit()));

        for (master, token) in &results[1..] {
            assert_eq!(master, first_master, "master keys diverged across threads");
            assert_eq!(token, first_token, "HTTP tokens diverged across threads");
        }

        let _ = std::fs::remove_dir_all(&shared_dir);
    }
}
