use crate::models::{
    ClipboardItem, ContextEpisode, ContextSnapshot, ContextTask, DictationEntry, LearnedPreference,
    McpGovernancePolicy, Meeting, MeetingFolder, Person, Recipe, ScreenShareFrame,
    TranscriptSegment, UserProfile, VocabularyEntry,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Wire-format version for Stage-1 pre-filtered one-way Cloud-Sync snapshots.
pub const CLOUD_SYNC_FORMAT_VERSION: u32 = 1;
pub const MIN_CLOUD_SYNC_INTERVAL_SECS: u64 = 15;
pub const MAX_CLOUD_SYNC_INTERVAL_SECS: u64 = 3_600;
pub const DEFAULT_CLOUD_SYNC_INTERVAL_SECS: u64 = 60;
pub const DEFAULT_CLOUD_SYNC_HISTORY_DAYS: u32 = 90;
pub const MAX_CLOUD_SYNC_HISTORY_DAYS: u32 = 3_650;
pub const MIN_CLOUD_SYNC_TOKEN_LEN: usize = 24;

fn default_true() -> bool {
    true
}

fn default_sync_interval_secs() -> u64 {
    DEFAULT_CLOUD_SYNC_INTERVAL_SECS
}

fn default_history_days() -> u32 {
    DEFAULT_CLOUD_SYNC_HISTORY_DAYS
}

/// Opt-in configuration governing what filtered subset of local data is pushed from the Mac
/// to a self-hosted `backtext-sync-server` (or compatible future optional SaaS endpoint).
///
/// The sync bearer token is NEVER stored here — it lives exclusively in `SecretVault`
/// under `KEY_CLOUD_SYNC_TOKEN`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudSyncSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub allow_insecure_http: bool,
    #[serde(default = "default_sync_interval_secs")]
    pub sync_interval_secs: u64,
    #[serde(default = "default_history_days")]
    pub max_history_days: u32,
    #[serde(default)]
    pub device_name: String,
    #[serde(default = "default_true")]
    pub include_meetings: bool,
    #[serde(default)]
    pub include_transcripts: bool,
    #[serde(default)]
    pub include_screenshare_ocr: bool,
    #[serde(default = "default_true")]
    pub include_tasks: bool,
    #[serde(default = "default_true")]
    pub include_persons: bool,
    #[serde(default = "default_true")]
    pub include_profile: bool,
    #[serde(default = "default_true")]
    pub include_recipes: bool,
    #[serde(default)]
    pub include_dictations: bool,
    #[serde(default)]
    pub include_context_snapshots: bool,
    #[serde(default)]
    pub include_clipboard: bool,
}

impl Default for CloudSyncSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            server_url: String::new(),
            allow_insecure_http: false,
            sync_interval_secs: DEFAULT_CLOUD_SYNC_INTERVAL_SECS,
            max_history_days: DEFAULT_CLOUD_SYNC_HISTORY_DAYS,
            device_name: String::new(),
            include_meetings: true,
            include_transcripts: false,
            include_screenshare_ocr: false,
            include_tasks: true,
            include_persons: true,
            include_profile: true,
            include_recipes: true,
            include_dictations: false,
            include_context_snapshots: false,
            include_clipboard: false,
        }
    }
}

impl CloudSyncSettings {
    pub fn fail_closed() -> Self {
        Self {
            enabled: false,
            server_url: String::new(),
            allow_insecure_http: false,
            sync_interval_secs: DEFAULT_CLOUD_SYNC_INTERVAL_SECS,
            max_history_days: DEFAULT_CLOUD_SYNC_HISTORY_DAYS,
            device_name: String::new(),
            include_meetings: false,
            include_transcripts: false,
            include_screenshare_ocr: false,
            include_tasks: false,
            include_persons: false,
            include_profile: false,
            include_recipes: false,
            include_dictations: false,
            include_context_snapshots: false,
            include_clipboard: false,
        }
    }

    pub fn normalized(&self) -> Self {
        let mut next = self.clone();
        next.server_url = next.server_url.trim().trim_end_matches('/').to_string();
        next.device_name = next.device_name.trim().chars().take(80).collect();
        next.sync_interval_secs = next
            .sync_interval_secs
            .clamp(MIN_CLOUD_SYNC_INTERVAL_SECS, MAX_CLOUD_SYNC_INTERVAL_SECS);
        next.max_history_days = next.max_history_days.min(MAX_CLOUD_SYNC_HISTORY_DAYS);
        if !next.include_meetings {
            next.include_transcripts = false;
            next.include_screenshare_ocr = false;
        }
        next
    }

    pub fn policy_projection(&self) -> CloudSyncPolicyProjection {
        let n = self.normalized();
        CloudSyncPolicyProjection {
            max_history_days: n.max_history_days,
            include_meetings: n.include_meetings,
            include_transcripts: n.include_meetings && n.include_transcripts,
            include_screenshare_ocr: n.include_meetings && n.include_screenshare_ocr,
            include_tasks: n.include_tasks,
            include_persons: n.include_persons,
            include_profile: n.include_profile,
            include_recipes: n.include_recipes,
            include_dictations: n.include_dictations,
            include_context_snapshots: n.include_context_snapshots,
            include_clipboard: n.include_clipboard,
        }
    }

    pub fn to_replica_mcp_policy(&self) -> McpGovernancePolicy {
        self.policy_projection().to_replica_mcp_policy()
    }
}

/// Exact policy flags attached to each pushed snapshot so the replica enforces matching
/// MCP governance limits (with `allow_agent_writeback` strictly disabled in Stage 1).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CloudSyncPolicyProjection {
    pub max_history_days: u32,
    pub include_meetings: bool,
    pub include_transcripts: bool,
    pub include_screenshare_ocr: bool,
    pub include_tasks: bool,
    pub include_persons: bool,
    pub include_profile: bool,
    pub include_recipes: bool,
    pub include_dictations: bool,
    pub include_context_snapshots: bool,
    pub include_clipboard: bool,
}

impl CloudSyncPolicyProjection {
    pub fn to_replica_mcp_policy(&self) -> McpGovernancePolicy {
        McpGovernancePolicy {
            enabled: true,
            http_port: 39421,
            allow_live_context: self.include_context_snapshots,
            allow_raw_transcripts: self.include_meetings && self.include_transcripts,
            allow_screenshare_ocr: self.include_meetings && self.include_screenshare_ocr,
            allow_clipboard: self.include_clipboard,
            // Stage 1 is a one-way replica (Mac -> server). Disabling writeback prevents
            // offline agent insights from being silently overwritten on the next push.
            allow_agent_writeback: false,
            max_history_days: self.max_history_days,
        }
    }
}

/// Safe empty MCP policy applied to a fresh or purged Stage-1 replica before the first push.
pub fn empty_replica_mcp_policy() -> McpGovernancePolicy {
    McpGovernancePolicy {
        enabled: true,
        http_port: 39421,
        allow_live_context: false,
        allow_raw_transcripts: false,
        allow_screenshare_ocr: false,
        allow_clipboard: false,
        allow_agent_writeback: false,
        max_history_days: DEFAULT_CLOUD_SYNC_HISTORY_DAYS,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CloudSyncCounts {
    pub meetings: usize,
    pub transcript_segments: usize,
    pub screenshare_frames: usize,
    pub context_tasks: usize,
    pub persons: usize,
    pub dictations: usize,
    pub context_snapshots: usize,
    pub context_episodes: usize,
    pub clipboard_items: usize,
    pub recipes: usize,
    pub folders: usize,
    pub vocabulary: usize,
    pub learned_preferences: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSyncMeeting {
    pub meeting: Meeting,
    #[serde(default)]
    pub transcript: Vec<TranscriptSegment>,
    #[serde(default)]
    pub screenshares: Vec<ScreenShareFrame>,
}

/// Canonical, deterministically sorted projection of syncable entities.
/// Excludes secrets, voiceprints, raw screenshots, inline data images, chats, and privacy rules.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CloudSyncPayload {
    pub profile: Option<UserProfile>,
    #[serde(default)]
    pub vocabulary: Vec<VocabularyEntry>,
    #[serde(default)]
    pub learned_preferences: Vec<LearnedPreference>,
    #[serde(default)]
    pub persons: Vec<Person>,
    #[serde(default)]
    pub folders: Vec<MeetingFolder>,
    #[serde(default)]
    pub meetings: Vec<CloudSyncMeeting>,
    #[serde(default)]
    pub context_tasks: Vec<ContextTask>,
    #[serde(default)]
    pub dictations: Vec<DictationEntry>,
    #[serde(default)]
    pub context_snapshots: Vec<ContextSnapshot>,
    #[serde(default)]
    pub context_episodes: Vec<ContextEpisode>,
    #[serde(default)]
    pub clipboard_items: Vec<ClipboardItem>,
    #[serde(default)]
    pub recipes: Vec<Recipe>,
}

impl CloudSyncPayload {
    pub fn counts(&self) -> CloudSyncCounts {
        CloudSyncCounts {
            meetings: self.meetings.len(),
            transcript_segments: self.meetings.iter().map(|m| m.transcript.len()).sum(),
            screenshare_frames: self.meetings.iter().map(|m| m.screenshares.len()).sum(),
            context_tasks: self.context_tasks.len(),
            persons: self.persons.len(),
            dictations: self.dictations.len(),
            context_snapshots: self.context_snapshots.len(),
            context_episodes: self.context_episodes.len(),
            clipboard_items: self.clipboard_items.len(),
            recipes: self.recipes.len(),
            folders: self.folders.len(),
            vocabulary: self.vocabulary.len(),
            learned_preferences: self.learned_preferences.len(),
        }
    }
}

/// Top-level payload accepted by `POST /sync/push`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSyncSnapshot {
    pub format_version: u32,
    pub app_version: String,
    pub exported_at: DateTime<Utc>,
    pub device_name: String,
    pub content_hash: String,
    pub policy: CloudSyncPolicyProjection,
    pub counts: CloudSyncCounts,
    pub payload: CloudSyncPayload,
}

/// Metadata persisted inside the server's replica DB (`kv_settings['cloud_sync_replica_meta']`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudSyncReplicaMeta {
    pub last_synced_at: DateTime<Utc>,
    pub last_checked_at: DateTime<Utc>,
    pub device_name: String,
    pub app_version: String,
    pub content_hash: String,
    pub counts: CloudSyncCounts,
    pub policy: CloudSyncPolicyProjection,
}

/// Last known sync outcome persisted on the desktop client (`kv_settings['cloud_sync_status']`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudSyncStatus {
    pub state: String,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub last_attempt_at: Option<DateTime<Utc>>,
    pub last_content_hash: Option<String>,
    pub last_server_url: Option<String>,
    pub last_payload_bytes: u64,
    pub last_counts: Option<CloudSyncCounts>,
    pub last_error: Option<String>,
}

impl Default for CloudSyncStatus {
    fn default() -> Self {
        Self {
            state: "disabled".to_string(),
            last_synced_at: None,
            last_attempt_at: None,
            last_content_hash: None,
            last_server_url: None,
            last_payload_bytes: 0,
            last_counts: None,
            last_error: None,
        }
    }
}

/// Combined state returned to the desktop UI (never contains the raw sync token).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSyncStateResponse {
    pub settings: CloudSyncSettings,
    pub has_sync_token: bool,
    pub status: CloudSyncStatus,
    pub preview_counts: CloudSyncCounts,
    pub hermes_config_yaml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSyncTestResult {
    pub ok: bool,
    pub message: String,
    pub server_version: Option<String>,
    pub has_replica: bool,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSyncRunResult {
    pub ok: bool,
    pub skipped: bool,
    pub unchanged: bool,
    pub compressed_bytes: u64,
    pub raw_bytes: u64,
    pub counts: CloudSyncCounts,
    pub state: CloudSyncStateResponse,
}

fn is_loopback_authority(authority: &str) -> bool {
    let lower = authority.trim().to_ascii_lowercase();
    if let Some(after_bracket) = lower.strip_prefix('[') {
        if let Some((ip_part, rest)) = after_bracket.split_once(']') {
            return ip_part == "::1" && (rest.is_empty() || rest.starts_with(':'));
        }
        return false;
    }
    let host = lower.split_once(':').map(|(h, _)| h).unwrap_or(&lower);
    matches!(host, "127.0.0.1" | "localhost")
}

/// Validates and normalizes the base URL of a `backtext-sync-server` instance.
///
/// Enforces `https://` for non-loopback hosts unless `allow_insecure_http` is explicitly set,
/// strips trailing slashes (and a pasted `/mcp` or `/sync/push` suffix), and rejects embedded
/// credentials, query strings, and URL fragments.
pub fn normalize_cloud_sync_server_url(
    raw: &str,
    allow_insecure_http: bool,
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Bitte eine Server-URL angeben.".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Die Server-URL darf keine Leer- oder Steuerzeichen enthalten.".to_string());
    }
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err("Die Server-URL darf keine Query-Parameter oder Fragmente enthalten.".into());
    }

    let (scheme, rest) = if let Some(r) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("HTTPS://"))
    {
        ("https", r)
    } else if let Some(r) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("HTTP://"))
    {
        ("http", r)
    } else {
        return Err("Die Server-URL muss mit https:// (oder lokal http://) beginnen.".into());
    };

    let (authority, path_raw) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err("Die Server-URL enthält keinen Hostnamen.".to_string());
    }
    if authority.contains('@') {
        return Err("Die Server-URL darf keine eingebetteten Zugangsdaten enthalten.".into());
    }

    if scheme == "http" && !is_loopback_authority(authority) && !allow_insecure_http {
        return Err(
            "Für nicht-lokale Server ist https:// erforderlich (oder aktiviere explizit „Unsicheres HTTP erlauben“)."
                .into(),
        );
    }

    let mut path = path_raw.trim_end_matches('/').to_string();
    for suffix in [
        "/sync/push",
        "/sync/status",
        "/sync/data",
        "/mcp",
        "/health",
    ] {
        if let Some(stripped) = path.strip_suffix(suffix) {
            path = stripped.trim_end_matches('/').to_string();
            break;
        }
    }

    Ok(format!("{scheme}://{authority}{path}"))
}

/// Renders a copy-ready `~/.hermes/config.yaml` snippet for connecting Hermes Agent
/// to the configured remote `backtext-sync-server` MCP endpoint.
pub fn render_hermes_mcp_snippet(server_url: &str) -> String {
    let base = server_url.trim().trim_end_matches('/');
    let mcp_url = if base.is_empty() {
        "http://127.0.0.1:8787/mcp".to_string()
    } else {
        format!("{base}/mcp")
    };
    format!(
        "mcp_servers:\n  backtext:\n    url: \"{mcp_url}\"\n    headers:\n      Authorization: \"Bearer ${{BACKTEXT_MCP_TOKEN}}\"\n      X-MCP-Client-Name: \"hermes-agent\"\n    connect_timeout: 15\n    timeout: 60\n    sampling:\n      enabled: false"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_enforces_https_and_strips_known_suffixes() {
        assert_eq!(
            normalize_cloud_sync_server_url("https://sync.example.com/", false).unwrap(),
            "https://sync.example.com"
        );
        assert_eq!(
            normalize_cloud_sync_server_url("https://sync.example.com/backtext/mcp/", false)
                .unwrap(),
            "https://sync.example.com/backtext"
        );
        assert_eq!(
            normalize_cloud_sync_server_url("http://127.0.0.1:8787/sync/push", false).unwrap(),
            "http://127.0.0.1:8787"
        );
        assert_eq!(
            normalize_cloud_sync_server_url("http://localhost:8787", false).unwrap(),
            "http://localhost:8787"
        );
        assert_eq!(
            normalize_cloud_sync_server_url("http://[::1]:8787", false).unwrap(),
            "http://[::1]:8787"
        );
        assert!(normalize_cloud_sync_server_url("http://100.64.0.1:8787", false).is_err());
        assert_eq!(
            normalize_cloud_sync_server_url("http://100.64.0.1:8787/", true).unwrap(),
            "http://100.64.0.1:8787"
        );
        assert!(
            normalize_cloud_sync_server_url("https://user:pass@sync.example.com", false).is_err()
        );
        assert!(normalize_cloud_sync_server_url("https://sync.example.com?a=1", false).is_err());
        assert!(normalize_cloud_sync_server_url("ftp://sync.example.com", false).is_err());
        assert!(normalize_cloud_sync_server_url("   ", false).is_err());
    }

    #[test]
    fn settings_defaults_are_opt_in_and_replica_policy_disables_writeback() {
        let def = CloudSyncSettings::default();
        assert!(!def.enabled);
        assert!(!def.include_transcripts);
        assert!(!def.include_screenshare_ocr);
        assert!(!def.include_context_snapshots);
        assert!(!def.include_clipboard);
        assert!(!def.include_dictations);
        assert!(def.include_meetings);
        assert!(def.include_tasks);

        let clamped = CloudSyncSettings {
            sync_interval_secs: 2,
            max_history_days: 99_999,
            include_meetings: false,
            include_transcripts: true,
            include_screenshare_ocr: true,
            include_context_snapshots: true,
            include_clipboard: true,
            ..def
        }
        .normalized();
        assert_eq!(clamped.sync_interval_secs, MIN_CLOUD_SYNC_INTERVAL_SECS);
        assert_eq!(clamped.max_history_days, MAX_CLOUD_SYNC_HISTORY_DAYS);
        assert!(!clamped.include_transcripts);
        assert!(!clamped.include_screenshare_ocr);

        let policy = clamped.to_replica_mcp_policy();
        assert!(policy.enabled);
        assert!(!policy.allow_agent_writeback);
        assert!(!policy.allow_raw_transcripts);
        assert!(!policy.allow_screenshare_ocr);
        assert!(policy.allow_live_context);
        assert!(policy.allow_clipboard);
    }

    #[test]
    fn hermes_snippet_uses_env_placeholder_and_mcp_path() {
        let yaml = render_hermes_mcp_snippet("https://mac.tailnet.ts.net:8443/");
        assert!(yaml.contains("url: \"https://mac.tailnet.ts.net:8443/mcp\""));
        assert!(yaml.contains("${BACKTEXT_MCP_TOKEN}"));
        assert!(yaml.contains("X-MCP-Client-Name: \"hermes-agent\""));
        assert!(yaml.contains("enabled: false"));
    }
}
