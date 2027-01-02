mod cloud_sync;
mod dictation;
mod dictation_learning;
#[cfg(test)]
mod dictation_learning_tests;
mod favicons;
mod live_assist;
mod media_import;
#[cfg(test)]
mod media_import_tests;
mod recipe_schedules;
mod recording;
mod rpc;
mod tasks;
#[cfg(test)]
mod tests;
mod usage_stats;
mod voice_edit;
#[cfg(test)]
mod voice_edit_tests;

use anyhow::Result;
use backtext_ai::{
    detect_crispasr_binary_path, detect_subscription_cli_path, detect_whisper_cli_path,
    detect_whisper_server_path, list_nemotron_models, list_ollama_models, list_whisper_models,
    HybridAiEngine,
};
use backtext_context::{
    compact_snapshots_to_episode, evaluate_clipboard_capture_with_shield,
    evaluate_context_candidate_with_shield, preview_filter_on_sample_with_shield, FilterDecision,
    RawContextCandidate, ScrubberPreview,
};
use backtext_core::*;
use backtext_mcp::{McpClientConfigSnippets, McpServer};
use backtext_meeting::{
    are_neural_voiceprint_models_cached, extract_best_voiceprint_from_wav,
    preferred_neural_backend_label, ScreenShareDeduplicator, SpeakerAttributionSession,
};
use backtext_platform::{
    default_platform_sensors, fetch_and_parse_ics_url, DictationCaptureSession, PermissionStatus,
    PlatformSensors,
};
use backtext_storage::granola_import::detect_local_granola_cache_path;
use backtext_storage::StorageEngine;
use chrono::{Duration, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

pub use media_import::MEDIA_IMPORT_EXTENSIONS;
pub use voice_edit::{VOICE_EDIT_UNCHANGED_SUFFIX, VOICE_EDIT_WORKING_STATUS};

pub const AI_RUN_CANCELLED_ERR: &str = "AI_RUN_CANCELLED";

/// Max buffered full-meeting PCM (~45 min @ 16 kHz ≈ 172 MB f32) for post-recording neural speaker diarization.
pub(super) const MAX_FULL_DIARIZATION_SAMPLES: usize = 16_000 * 60 * 45;

#[derive(Clone)]
pub(super) struct RawSystemUtterance {
    pub(super) audio_start_ms: u64,
    pub(super) audio_end_ms: u64,
    pub(super) wall_start_ms: u64,
    pub(super) wall_end_ms: u64,
    pub(super) text: String,
    pub(super) confidence: f32,
    pub(super) visual_hint: Option<String>,
    pub(super) voiceprint: Vec<f32>,
    pub(super) voiceprint_model: String,
}

pub(super) struct LiveMeetingRuntime {
    pub(super) attribution: SpeakerAttributionSession,
    pub(super) screenshare_dedup: ScreenShareDeduplicator,
    pub(super) screenshare_saved_count: usize,
    pub(super) sim_step: usize,
    pub(super) started_at: chrono::DateTime<Utc>,
    pub(super) session_offset_ms: u64,
    pub(super) elapsed_ms: u64,
    pub(super) recent_system_texts: Vec<String>,
    pub(super) last_system_tail: String,
    pub(super) last_mic_tail: String,
    pub(super) last_segment: Option<TranscriptSegment>,
    pub(super) sys_pcm_full: Vec<f32>,
    pub(super) sys_sample_rate: u32,
    pub(super) sys_audio_cursor_ms: u64,
    pub(super) raw_system_utterances: Vec<RawSystemUtterance>,
    pub(super) calendar_attendees: Vec<(String, String)>,
}

impl LiveMeetingRuntime {
    pub(super) fn new(
        meeting_id: &str,
        self_name: &str,
        calendar_attendees: Vec<(String, String)>,
        started_at: chrono::DateTime<Utc>,
    ) -> Self {
        Self {
            attribution: SpeakerAttributionSession::new(
                meeting_id,
                self_name,
                calendar_attendees.clone(),
            ),
            screenshare_dedup: ScreenShareDeduplicator::default(),
            screenshare_saved_count: 0,
            sim_step: 0,
            started_at,
            session_offset_ms: 0,
            elapsed_ms: 0,
            recent_system_texts: Vec::new(),
            last_system_tail: String::new(),
            last_mic_tail: String::new(),
            last_segment: None,
            sys_pcm_full: Vec::new(),
            sys_sample_rate: 16_000,
            sys_audio_cursor_ms: 0,
            raw_system_utterances: Vec::new(),
            calendar_attendees,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapPayload {
    pub capture_status: CaptureStatus,
    pub permissions: PermissionStatus,
    pub telemetry: DaemonTelemetry,
    pub profile: UserProfile,
    pub meetings: Vec<Meeting>,
    pub templates: Vec<MeetingTemplate>,
    pub folders: Vec<MeetingFolder>,
    pub dictations: Vec<DictationEntry>,
    pub episodes: Vec<ContextEpisode>,
    pub snapshots: Vec<ContextSnapshot>,
    pub clipboard: Vec<ClipboardItem>,
    pub persons: Vec<Person>,
    pub recipes: Vec<Recipe>,
    pub privacy_rules: Vec<PrivacyRule>,
    pub privacy_shield: PrivacyShieldState,
    pub vocabulary: Vec<VocabularyEntry>,
    pub learned_preferences: Vec<LearnedPreference>,
    pub calendar_feeds: Vec<CalendarFeedConfig>,
    pub whisper_models: Vec<WhisperModelInfo>,
    #[serde(default)]
    pub nemotron_models: Vec<WhisperModelInfo>,
    pub ollama_models: Vec<String>,
    pub mcp_policy: McpGovernancePolicy,
    pub mcp_snippets: McpClientConfigSnippets,
    pub mcp_audit_logs: Vec<McpAuditEntry>,
    pub ai_settings: AiProviderSettings,
    #[serde(default)]
    pub context_diagnostics: Vec<ContextDiagnosticEntry>,
    #[serde(default)]
    pub context_tasks: Vec<ContextTask>,
}

pub(super) struct ActiveDictationState {
    pub(super) mode: String,
    pub(super) target_app: String,
    pub(super) target_pid: Option<i32>,
    pub(super) with_screen_context: bool,
    pub(super) session_polish_override: Option<backtext_ai::DictationPolishOverride>,
    pub(super) radial_page: usize,
    pub(super) radial_wheel_selected: bool,
    pub(super) screen_context_handle:
        Option<tokio::task::JoinHandle<Option<backtext_ai::DictationScreenContext>>>,
    pub(super) smart_context_handle:
        Option<tokio::task::JoinHandle<Option<backtext_ai::DictationSmartContext>>>,
    pub(super) voice_edit_handle: Option<tokio::task::JoinHandle<voice_edit::VoiceEditCheck>>,
    pub(super) audio_duck_handle:
        Option<tokio::task::JoinHandle<Option<backtext_platform::AudioDuckSnapshot>>>,
    pub(super) meeting_mute_handle:
        Option<tokio::task::JoinHandle<Option<backtext_platform::MeetingMuteSnapshot>>>,
    pub(super) meeting_mute_mode: String,
    pub(super) session: DictationCaptureSession,
    pub(super) preview_handle: Option<tokio::task::JoinHandle<()>>,
    pub(super) level_handle: Option<tokio::task::JoinHandle<()>>,
}

pub(super) type ActiveRecorderHandle = (tokio::sync::oneshot::Sender<()>, Arc<AtomicBool>);
pub(super) type ActiveAiRunsMap = HashMap<String, (u64, tokio::sync::watch::Sender<bool>)>;

pub(super) struct AiRunCancelGuard {
    runs: Arc<Mutex<ActiveAiRunsMap>>,
    key: String,
    run_id: u64,
}

impl Drop for AiRunCancelGuard {
    fn drop(&mut self) {
        let mut guard = self.runs.lock();
        if let Some((active_id, _)) = guard.get(&self.key) {
            if *active_id == self.run_id {
                guard.remove(&self.key);
            }
        }
    }
}

#[derive(Clone)]
pub struct AppController {
    pub storage: StorageEngine,
    pub events: EventBus,
    pub ai: HybridAiEngine,
    pub mcp: McpServer,
    pub sensors: Arc<dyn PlatformSensors>,
    http_auth_token: String,
    pub(super) capture_status: Arc<Mutex<CaptureStatus>>,
    pub(super) live_sessions: Arc<Mutex<HashMap<String, LiveMeetingRuntime>>>,
    pub(super) active_recorders: Arc<Mutex<HashMap<String, ActiveRecorderHandle>>>,
    pub(super) active_dictation: Arc<Mutex<Option<ActiveDictationState>>>,
    pub(super) active_auto_learn_handle: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    pub(super) recently_undone_terms: Arc<Mutex<std::collections::HashSet<String>>>,
    pub(super) dictation_started_at: Arc<Mutex<Option<std::time::Instant>>>,
    pub(super) dictation_starting: Arc<AtomicBool>,
    /// Only meaningful while `dictation_starting` is set.
    pub(super) dictation_starting_in_chat: Arc<AtomicBool>,
    pub(super) pending_hold_release: Arc<AtomicBool>,
    pub(super) voice_edit_generation: Arc<voice_edit::VoiceEditGeneration>,
    pub(super) telemetry: Arc<Mutex<DaemonTelemetry>>,
    pub(super) context_diagnostics: Arc<Mutex<std::collections::VecDeque<ContextDiagnosticEntry>>>,
    pub(super) pending_call_decline: Arc<Mutex<bool>>,
    pub(super) last_task_notify_at: Arc<Mutex<Option<chrono::DateTime<Utc>>>>,
    pub(super) daily_task_llm_calls: Arc<Mutex<(chrono::NaiveDate, u32)>>,
    pub(super) cloud_sync_in_flight: Arc<AtomicBool>,
    pub(super) telemetry_probes_refreshed_at: Arc<Mutex<std::time::Instant>>,
    pub(super) ollama_models_cache: Arc<Mutex<Option<CachedOllamaModels>>>,
    pub(super) active_ai_runs: Arc<Mutex<ActiveAiRunsMap>>,
    pub(super) next_ai_run_id: Arc<AtomicU64>,
    pub(super) recent_context_screenshots: Arc<Mutex<std::collections::VecDeque<(String, String)>>>,
    pub(super) favicon_cache: Arc<Mutex<HashMap<String, Option<String>>>>,
    live_assist: Arc<Mutex<live_assist::LiveAssistRuntime>>,
    pub(super) media_import: Arc<Mutex<Option<media_import::ActiveMediaImport>>>,
    #[cfg(test)]
    pub(super) import_fakes: Arc<Mutex<media_import_tests::ImportFakes>>,
}

pub(super) struct CachedOllamaModels {
    pub fetched_at: std::time::Instant,
    pub url: String,
    pub models: Vec<String>,
}

fn is_side_specific_or_fn_modifier_token(tok: &str) -> bool {
    matches!(
        tok,
        "Fn" | "LeftOption"
            | "RightOption"
            | "LeftCommand"
            | "RightCommand"
            | "LeftControl"
            | "RightControl"
            | "LeftShift"
            | "RightShift"
    )
}

fn is_valid_modifier_token(tok: &str) -> bool {
    matches!(
        tok,
        "Fn" | "Option"
            | "Alt"
            | "LeftOption"
            | "RightOption"
            | "Command"
            | "Super"
            | "Cmd"
            | "CommandOrControl"
            | "LeftCommand"
            | "RightCommand"
            | "Control"
            | "Ctrl"
            | "LeftControl"
            | "RightControl"
            | "Shift"
            | "LeftShift"
            | "RightShift"
    )
}

fn is_valid_extended_key_token(tok: &str) -> bool {
    if tok.len() == 1 && tok.chars().all(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    if let Some(rest) = tok.strip_prefix('F') {
        if let Ok(num) = rest.parse::<u8>() {
            return (1..=20).contains(&num);
        }
    }
    matches!(
        tok,
        "Space"
            | "Tab"
            | "Enter"
            | "Backspace"
            | "Delete"
            | "Up"
            | "Down"
            | "Left"
            | "Right"
            | "ArrowUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
            | "Minus"
            | "Equal"
            | "BracketLeft"
            | "BracketRight"
            | "Backslash"
            | "Semicolon"
            | "Quote"
            | "Comma"
            | "Period"
            | "Slash"
            | "Backquote"
    )
}

fn format_modifier_token_display(tok: &str) -> Option<&'static str> {
    match tok {
        "Fn" => Some("Fn"),
        "Option" | "Alt" => Some("⌥ Option"),
        "LeftOption" => Some("Linke ⌥"),
        "RightOption" => Some("Rechte ⌥"),
        "Command" | "Super" | "Cmd" | "CommandOrControl" => Some("⌘ Command"),
        "LeftCommand" => Some("Linke ⌘"),
        "RightCommand" => Some("Rechte ⌘"),
        "Control" | "Ctrl" => Some("⌃ Control"),
        "LeftControl" => Some("Linke ⌃"),
        "RightControl" => Some("Rechte ⌃"),
        "Shift" => Some("⇧ Shift"),
        "LeftShift" => Some("Linke ⇧"),
        "RightShift" => Some("Rechte ⇧"),
        _ => None,
    }
}

/// Returns `true` when `shortcut` must be handled by our native macOS `CGEventTap` hotkey watcher
/// (`DoubleTap:*`, `Modifier:*` single or multi-modifier chords, or key combos using `Fn`,
/// Left/Right side-specific modifiers, or `F13`–`F20`) rather than Carbon `RegisterEventHotKey`.
pub fn is_modifier_only_shortcut(shortcut: &str) -> bool {
    let s = shortcut.trim();
    if s.starts_with("DoubleTap:") || s.starts_with("Modifier:") {
        return true;
    }
    if let Some(rest) = s.strip_prefix('F') {
        if let Ok(num) = rest.parse::<u8>() {
            if (13..=20).contains(&num) {
                return true;
            }
        }
    }
    s.split('+')
        .map(str::trim)
        .any(is_side_specific_or_fn_modifier_token)
}

/// Validates canonical specs handled by the native macOS hotkey watcher:
/// - `DoubleTap:<Modifier>` (e.g. `DoubleTap:Fn`, `DoubleTap:RightOption`, `DoubleTap:Option`)
/// - `Modifier:<Mod1>[+<Mod2>...]` (e.g. `Modifier:RightOption`, `Modifier:Fn+Option`, `Modifier:Fn+RightOption`)
/// - Extended key combos containing `Fn` / Left/Right modifiers (e.g. `Fn+Space`, `RightOption+D`) or `F13`–`F20`.
pub fn is_valid_modifier_only_shortcut(shortcut: &str) -> bool {
    let s = shortcut.trim();
    if let Some(rest) = s.strip_prefix("DoubleTap:") {
        return is_valid_modifier_token(rest.trim());
    }
    if let Some(rest) = s.strip_prefix("Modifier:") {
        let tokens: Vec<&str> = rest
            .split('+')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.is_empty() || tokens.len() > 5 {
            return false;
        }
        let mut seen = std::collections::HashSet::new();
        for tok in &tokens {
            if !is_valid_modifier_token(tok) || !seen.insert(*tok) {
                return false;
            }
        }
        return true;
    }
    // Extended key combo or standalone F13..F20 handled by native watcher
    let parts: Vec<&str> = s
        .split('+')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    if parts.is_empty() {
        return false;
    }
    if parts.len() == 1 {
        if let Some(rest) = parts[0].strip_prefix('F') {
            if let Ok(num) = rest.parse::<u8>() {
                return (13..=20).contains(&num);
            }
        }
        return false;
    }
    let (key, mods) = match parts.split_last() {
        Some((k, m)) => (*k, m),
        None => return false,
    };
    if mods.is_empty() || !is_valid_extended_key_token(key) {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    let mut has_native_mod = false;
    for m in mods {
        if !is_valid_modifier_token(m) || !seen.insert(*m) {
            return false;
        }
        if is_side_specific_or_fn_modifier_token(m) {
            has_native_mod = true;
        }
    }
    has_native_mod
}

pub fn normalize_voice_typing_trigger_mode(mode: &str) -> &'static str {
    if mode.trim().eq_ignore_ascii_case("hold") {
        "hold"
    } else {
        "toggle"
    }
}

pub fn format_shortcut_display(shortcut: &str) -> String {
    let trimmed = shortcut.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(rest) = trimmed.strip_prefix("DoubleTap:") {
        if let Some(label) = format_modifier_token_display(rest.trim()) {
            return format!("2× {label}");
        }
    }
    if let Some(rest) = trimmed.strip_prefix("Modifier:") {
        let labels: Vec<&str> = rest
            .split('+')
            .map(str::trim)
            .filter_map(format_modifier_token_display)
            .collect();
        if !labels.is_empty() {
            return labels.join(" + ");
        }
    }
    match trimmed {
        "Alt+Space" => "⌥ Space".to_string(),
        "CommandOrControl+Shift+Space" => "⌘⇧ Space".to_string(),
        "Alt+Shift+Space" => "⌥⇧ Space".to_string(),
        "CommandOrControl+Shift+B" => "⌘⇧ B".to_string(),
        "CommandOrControl+Shift+K" => "⌘⇧ K".to_string(),
        "Control+Space" => "⌃ Space".to_string(),
        "Alt+Shift+D" => "⌥⇧ D".to_string(),
        "Alt+Shift+C" => "⌥⇧ C".to_string(),
        "CommandOrControl+Shift+D" => "⌘⇧ D".to_string(),
        "Alt+V" => "⌥ V".to_string(),
        other => {
            let parts: Vec<&str> = other
                .split('+')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect();
            let has_named_mod = parts
                .iter()
                .any(|p| is_side_specific_or_fn_modifier_token(p));
            if has_named_mod && parts.len() >= 2 {
                let formatted: Vec<String> = parts
                    .iter()
                    .map(|p| {
                        format_modifier_token_display(p)
                            .map(str::to_string)
                            .unwrap_or_else(|| (*p).to_string())
                    })
                    .collect();
                return formatted.join(" + ");
            }
            let mut mods = String::new();
            let mut key = String::new();
            for part in parts {
                match part {
                    "CommandOrControl" | "Super" | "Meta" | "Command" | "Cmd" => mods.push('⌘'),
                    "Control" | "Ctrl" => mods.push('⌃'),
                    "Alt" | "Option" => mods.push('⌥'),
                    "Shift" => mods.push('⇧'),
                    k if !k.is_empty() => key = k.to_string(),
                    _ => {}
                }
            }
            if !mods.is_empty() && !key.is_empty() {
                format!("{mods} {key}")
            } else {
                other.to_string()
            }
        }
    }
}

impl AppController {
    pub fn open_default() -> Result<Self> {
        let db_path = std::env::var("BACKTEXT_DB_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                PathBuf::from(home)
                    .join(".backtext-data")
                    .join("backtext.db")
            });
        Self::open_at(db_path)
    }

    pub fn open_at(db_path: PathBuf) -> Result<Self> {
        if let Err(err) = StorageEngine::apply_pending_restore(&db_path) {
            tracing::error!("Restoring the backup failed, keeping the current database: {err:#}");
        }
        let storage = StorageEngine::open(db_path)?;
        let http_auth_token = storage.get_or_create_http_token()?;
        let events = EventBus::default();
        let ai = HybridAiEngine::new();
        let mcp = McpServer::new(storage.clone(), events.clone());
        let sensors = default_platform_sensors();
        let demo_present = storage.has_demo_data().unwrap_or(false);
        let saved_ai = storage.get_ai_settings().ok();
        let saved_shortcut = saved_ai
            .as_ref()
            .map(|s| s.hover_shortcut.clone())
            .unwrap_or_else(|| "Alt+Space".into());
        let saved_vt_shortcut = saved_ai
            .as_ref()
            .map(|s| s.voice_typing_shortcut.clone())
            .unwrap_or_else(|| "Alt+Shift+D".into());
        let saved_vt_ctx_shortcut = saved_ai
            .as_ref()
            .map(|s| s.voice_typing_context_shortcut.clone())
            .unwrap_or_else(|| "Alt+Shift+C".into());
        let saved_vt_mode = saved_ai
            .as_ref()
            .map(|s| normalize_voice_typing_trigger_mode(&s.voice_typing_trigger_mode).to_string())
            .unwrap_or_else(|| "toggle".into());

        let initial_telemetry = DaemonTelemetry {
            loop_running: false,
            poll_interval_secs: 4,
            ticks_processed: 0,
            snapshots_accepted: 0,
            snapshots_filtered: 0,
            last_window_app: None,
            last_window_title: None,
            last_tick_at: None,
            meeting_detector_phase: "idle".into(),
            db_encrypted: storage.is_encrypted(),
            keychain_backend: storage.secrets().backend_name().to_string(),
            autostart_enabled: false,
            hide_dock_icon: storage.get_hide_dock_icon().unwrap_or(false),
            global_shortcut: format_shortcut_display(&saved_shortcut),
            voice_typing_shortcut: format_shortcut_display(&saved_vt_shortcut),
            voice_typing_context_shortcut: format_shortcut_display(&saved_vt_ctx_shortcut),
            voice_typing_trigger_mode: saved_vt_mode,
            demo_data_present: demo_present,
            whisper_cli_detected: detect_whisper_cli_path().is_some(),
            whisper_server_detected: detect_whisper_server_path().is_some(),
            crispasr_detected: detect_crispasr_binary_path().is_some(),
            speakrs_detected: true,
            neural_voiceprints_ready: are_neural_voiceprint_models_cached(),
            neural_voiceprint_backend: preferred_neural_backend_label().to_string(),
            persistent_signing_ready: crate::updater::is_persistent_signing_ready(),
            claude_cli_detected: detect_subscription_cli_path("claude").is_some(),
            codex_cli_detected: detect_subscription_cli_path("codex").is_some(),
            antigravity_cli_detected: detect_subscription_cli_path("agy").is_some(),
            local_granola_cache_detected: detect_local_granola_cache_path().is_some(),
        };

        let ctrl = Self {
            storage,
            events,
            ai,
            mcp,
            sensors,
            http_auth_token,
            capture_status: Arc::new(Mutex::new(CaptureStatus::Active)),
            live_sessions: Arc::new(Mutex::new(HashMap::new())),
            active_recorders: Arc::new(Mutex::new(HashMap::new())),
            live_assist: Arc::default(),
            active_dictation: Arc::new(Mutex::new(None)),
            dictation_started_at: Arc::new(Mutex::new(None)),
            dictation_starting: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            dictation_starting_in_chat: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_hold_release: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            voice_edit_generation: Arc::new(tokio::sync::watch::channel(0).0),
            telemetry: Arc::new(Mutex::new(initial_telemetry)),
            context_diagnostics: Arc::new(Mutex::new(std::collections::VecDeque::with_capacity(
                64,
            ))),
            pending_call_decline: Arc::new(Mutex::new(false)),
            last_task_notify_at: Arc::new(Mutex::new(None)),
            daily_task_llm_calls: Arc::new(Mutex::new((Utc::now().date_naive(), 0))),
            cloud_sync_in_flight: Arc::new(AtomicBool::new(false)),
            telemetry_probes_refreshed_at: Arc::new(Mutex::new(std::time::Instant::now())),
            ollama_models_cache: Arc::new(Mutex::new(None)),
            active_ai_runs: Arc::new(Mutex::new(HashMap::new())),
            next_ai_run_id: Arc::new(AtomicU64::new(1)),
            recent_context_screenshots: Arc::new(Mutex::new(
                std::collections::VecDeque::with_capacity(16),
            )),
            active_auto_learn_handle: Arc::new(Mutex::new(None)),
            recently_undone_terms: Arc::new(Mutex::new(std::collections::HashSet::new())),
            favicon_cache: Arc::new(Mutex::new(HashMap::new())),
            media_import: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            import_fakes: Arc::new(Mutex::new(Default::default())),
        };
        ctrl.sync_ocr_custom_words();
        Ok(ctrl)
    }

    pub(super) fn register_ai_run(
        &self,
        key: &str,
    ) -> (AiRunCancelGuard, tokio::sync::watch::Receiver<bool>) {
        let run_id = self.next_ai_run_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = tokio::sync::watch::channel(false);
        {
            let mut guard = self.active_ai_runs.lock();
            if let Some((_, prev_tx)) = guard.insert(key.to_string(), (run_id, tx)) {
                let _ = prev_tx.send(true);
            }
        }
        (
            AiRunCancelGuard {
                runs: self.active_ai_runs.clone(),
                key: key.to_string(),
                run_id,
            },
            rx,
        )
    }

    pub(super) async fn wait_for_ai_cancel(rx: &mut tokio::sync::watch::Receiver<bool>) {
        loop {
            if *rx.borrow() {
                return;
            }
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    pub fn cancel_ai_run(&self, scope: &str, target_id: Option<&str>) -> bool {
        let guard = self.active_ai_runs.lock();
        let mut cancelled_any = false;
        let clean_target = target_id.map(str::trim).filter(|s| !s.is_empty());
        for (key, (_, tx)) in guard.iter() {
            let matches = match (scope, clean_target) {
                ("all", _) => true,
                ("chat", Some(tid)) => key == &format!("chat:{tid}"),
                ("chat", None) => key.starts_with("chat:"),
                ("meeting", Some(mid)) => key == &format!("meeting:{mid}"),
                ("meeting", None) => key.starts_with("meeting:"),
                (other, Some(id)) => key == &format!("{other}:{id}"),
                (other, None) => key.starts_with(&format!("{other}:")),
            };
            if matches {
                let _ = tx.send(true);
                cancelled_any = true;
            }
        }
        cancelled_any
    }

    pub fn cache_recent_context_screenshot(&self, key: &str, data_url: String) {
        let trimmed = data_url.trim();
        let allowed = trimmed.starts_with("data:image/jpeg;base64,")
            || trimmed.starts_with("data:image/png;base64,")
            || trimmed.starts_with("data:image/webp;base64,");
        if !allowed || trimmed.len() > 4 * 1024 * 1024 {
            return;
        }
        let mut cache = self.recent_context_screenshots.lock();
        cache.retain(|(k, _)| k != key);
        if cache.len() >= 16 {
            cache.pop_front();
        }
        cache.push_back((key.to_string(), trimmed.to_string()));
    }

    pub fn get_cached_context_screenshot(&self, key: &str) -> Option<String> {
        self.recent_context_screenshots
            .lock()
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    pub fn clear_recent_context_screenshots(&self) {
        self.recent_context_screenshots.lock().clear();
    }

    pub async fn get_company_favicons(
        &self,
        domains: Vec<String>,
    ) -> HashMap<String, Option<String>> {
        // Fail closed: no readable setting means no request to anyone
        if !self.storage.get_company_logos_enabled().unwrap_or(false) {
            return HashMap::new();
        }
        let cache_dir = self
            .storage
            .db_path()
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("favicons"))
            .unwrap_or_else(|| std::env::temp_dir().join("backtext-favicons"));
        favicons::resolve_company_favicons(
            self.ai.http_client(),
            &self.favicon_cache,
            &cache_dir,
            domains,
        )
        .await
    }

    pub fn sync_ocr_custom_words(&self) {
        let mut words: Vec<String> = Vec::new();
        if let Ok(vocab) = self.storage.list_vocabulary() {
            for entry in vocab {
                let term = entry.term.trim();
                if term.chars().count() >= 2 && !words.iter().any(|w| w.eq_ignore_ascii_case(term))
                {
                    words.push(term.to_string());
                }
            }
        }
        if let Ok(profile) = self.storage.get_user_profile() {
            for term in std::iter::once(profile.organization.as_str())
                .chain(std::iter::once(profile.role.as_str()))
                .chain(profile.active_projects.iter().map(String::as_str))
            {
                let clean = term.trim();
                if clean.chars().count() >= 2
                    && !words.iter().any(|w| w.eq_ignore_ascii_case(clean))
                {
                    words.push(clean.to_string());
                }
            }
        }
        words.truncate(64);
        self.sensors.set_ocr_custom_words(words);
    }

    pub fn http_auth_token(&self) -> &str {
        &self.http_auth_token
    }

    pub fn record_context_diagnostic(&self, entry: ContextDiagnosticEntry) {
        {
            let mut guard = self.context_diagnostics.lock();
            guard.push_front(entry.clone());
            while guard.len() > 60 {
                guard.pop_back();
            }
        }
        self.events
            .publish(BacktextEvent::ContextDiagnosticLogged(entry));
    }

    pub fn list_context_diagnostics(&self) -> Vec<ContextDiagnosticEntry> {
        self.context_diagnostics.lock().iter().cloned().collect()
    }

    pub fn clear_context_diagnostics(&self) {
        self.context_diagnostics.lock().clear();
    }

    /// Current capture status plus whether the user declined the running call since the last read.
    /// Both are read under the status lock, so a decline is never paired with the stale
    /// `RecordingMeeting` status of the recording it ended.
    pub fn take_capture_status_and_decline(&self) -> (CaptureStatus, bool) {
        let status = self.capture_status.lock();
        let declined = std::mem::take(&mut *self.pending_call_decline.lock());
        (status.clone(), declined)
    }

    pub fn update_telemetry<F: FnOnce(&mut DaemonTelemetry)>(&self, f: F) -> DaemonTelemetry {
        let mut guard = self.telemetry.lock();
        f(&mut guard);
        guard.clone()
    }

    pub fn get_telemetry(&self) -> DaemonTelemetry {
        const PROBE_TTL: std::time::Duration = std::time::Duration::from_secs(60);
        let should_refresh_probes = {
            let mut last = self.telemetry_probes_refreshed_at.lock();
            if last.elapsed() >= PROBE_TTL {
                *last = std::time::Instant::now();
                true
            } else {
                false
            }
        };
        let mut guard = self.telemetry.lock();
        if should_refresh_probes {
            guard.demo_data_present = self.storage.has_demo_data().unwrap_or(false);
            guard.whisper_cli_detected = detect_whisper_cli_path().is_some();
            guard.whisper_server_detected = detect_whisper_server_path().is_some();
            guard.crispasr_detected = detect_crispasr_binary_path().is_some();
            guard.speakrs_detected = true;
            guard.neural_voiceprints_ready = are_neural_voiceprint_models_cached();
            guard.neural_voiceprint_backend = preferred_neural_backend_label().to_string();
            guard.persistent_signing_ready = crate::updater::is_persistent_signing_ready();
            guard.claude_cli_detected = detect_subscription_cli_path("claude").is_some();
            guard.codex_cli_detected = detect_subscription_cli_path("codex").is_some();
            guard.antigravity_cli_detected = detect_subscription_cli_path("agy").is_some();
            guard.local_granola_cache_detected = detect_local_granola_cache_path().is_some();
        }
        guard.clone()
    }

    async fn cached_ollama_models(&self, ollama_url: &str) -> Vec<String> {
        const OLLAMA_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(45);
        {
            let guard = self.ollama_models_cache.lock();
            if let Some(ref cached) = *guard {
                if cached.url == ollama_url && cached.fetched_at.elapsed() < OLLAMA_CACHE_TTL {
                    return cached.models.clone();
                }
            }
        }
        let models = list_ollama_models(self.ai.http_client(), ollama_url).await;
        *self.ollama_models_cache.lock() = Some(CachedOllamaModels {
            fetched_at: std::time::Instant::now(),
            url: ollama_url.to_string(),
            models: models.clone(),
        });
        models
    }

    pub async fn bootstrap(&self) -> Result<BootstrapPayload> {
        let permissions = self.sensors.check_permissions().await;
        let status = self.current_capture_status();
        let ai_settings = self.storage.get_ai_settings()?;
        let ollama_models = self.cached_ollama_models(&ai_settings.ollama_url).await;
        let bin_hint = std::env::current_exe().ok().and_then(|p| {
            p.parent()
                .map(|dir| dir.join("backtext-mcp").display().to_string())
        });
        Ok(BootstrapPayload {
            capture_status: status,
            permissions,
            telemetry: self.get_telemetry(),
            profile: self.storage.get_user_profile()?,
            meetings: self.storage.list_meetings()?,
            templates: self.storage.list_meeting_templates()?,
            folders: self.storage.list_meeting_folders()?,
            dictations: self.storage.list_dictation_history(25)?,
            episodes: self.storage.list_context_episodes(25)?,
            snapshots: self.storage.list_recent_snapshots(30)?,
            clipboard: self.storage.list_clipboard_items(20)?,
            persons: self.storage.list_persons()?,
            recipes: self.storage.list_recipes()?,
            privacy_rules: self.storage.list_privacy_rules()?,
            privacy_shield: crate::privacy_shield::build_privacy_shield_state(&self.storage)?,
            vocabulary: self.storage.list_vocabulary()?,
            learned_preferences: self.storage.list_learned_preferences()?,
            calendar_feeds: self.storage.list_calendar_feeds()?,
            whisper_models: list_whisper_models(),
            nemotron_models: list_nemotron_models(),
            ollama_models,
            mcp_policy: self.storage.get_mcp_policy()?,
            mcp_snippets: self.mcp.client_config_snippets(bin_hint.as_deref())?,
            mcp_audit_logs: self.storage.list_mcp_audit_logs(40)?,
            ai_settings,
            context_tasks: self.context_tasks_overview()?,
            context_diagnostics: self.list_context_diagnostics(),
        })
    }

    /// Every list the UI gets comes from here, so that no open task is ever cut off.
    pub(super) fn context_tasks_overview(&self) -> Result<Vec<ContextTask>> {
        self.storage.list_context_tasks_overview(50)
    }

    /// Restoring a backup restarts the app, so it must not cut off a recording or an import.
    pub fn ensure_restore_allowed(&self) -> Result<()> {
        if matches!(
            self.current_capture_status(),
            CaptureStatus::RecordingMeeting { .. }
        ) {
            anyhow::bail!("Bitte zuerst die laufende Aufnahme beenden.");
        }
        if self.get_media_import().is_some() {
            anyhow::bail!("Bitte zuerst den laufenden Datei-Import beenden.");
        }
        Ok(())
    }

    pub fn current_capture_status(&self) -> CaptureStatus {
        let mut guard = self.capture_status.lock();
        if let CaptureStatus::Paused {
            until: Some(until_dt),
            ..
        } = &*guard
        {
            if Utc::now() >= *until_dt {
                *guard = CaptureStatus::Active;
            }
        }
        guard.clone()
    }

    pub fn set_capture_pause(&self, minutes: Option<i64>, reason: Option<String>) -> CaptureStatus {
        let next = match minutes {
            None => CaptureStatus::Active,
            Some(0) => CaptureStatus::Paused {
                until: None,
                reason: reason.or_else(|| Some("Bis zum manuellen Fortsetzen pausiert".into())),
            },
            Some(m) => CaptureStatus::Paused {
                until: Some(Utc::now() + Duration::minutes(m)),
                reason: reason.or_else(|| Some(format!("Für {m} Minuten pausiert"))),
            },
        };
        *self.capture_status.lock() = next.clone();
        self.events
            .publish(BacktextEvent::CaptureStatusChanged(next.clone()));
        next
    }

    /// Synchronizes macOS EventKit calendars + configured external `.ics` feeds into scheduled meetings.
    pub async fn sync_calendars(&self) -> Result<usize> {
        let mut all_events = self
            .sensors
            .upcoming_calendar_events()
            .await
            .unwrap_or_default();

        let mut feeds = self.storage.list_calendar_feeds()?;
        for feed in feeds
            .iter_mut()
            .filter(|f| f.enabled && !f.ics_url.is_empty())
        {
            if let Ok(ics_events) = fetch_and_parse_ics_url(&feed.ics_url).await {
                all_events.extend(ics_events);
                feed.last_synced_at = Some(Utc::now());
            }
        }
        let _ = self.storage.save_calendar_feeds(&feeds);

        let now = Utc::now();
        let profile = self.storage.get_user_profile()?;
        let mut imported = 0_usize;
        let mut llm_prep_queue: Vec<String> = Vec::new();

        for ev in all_events {
            let app_label = match ev.conference_url.as_deref() {
                Some(u) if u.contains("zoom.us") => "Zoom (Kalender)",
                Some(u) if u.contains("meet.google.com") => "Google Meet (Kalender)",
                Some(u) if u.contains("teams.microsoft") => "Microsoft Teams (Kalender)",
                _ => "Kalender-Termin (EventKit / ICS)",
            };
            let attendees: Vec<(String, String)> = ev
                .attendees
                .into_iter()
                .map(|a| (a.name, a.email))
                .collect();

            // Combine calendar notes with non-URL room/location if present
            let raw_desc = match (
                ev.description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                ev.location
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.starts_with("http")),
            ) {
                (Some(d), Some(loc)) if !d.to_lowercase().contains(&loc.to_lowercase()) => {
                    Some(format!("Ort: {loc}\n{d}"))
                }
                (Some(d), _) => Some(d.to_string()),
                (None, Some(loc)) => Some(format!("Ort: {loc}")),
                (None, None) => None,
            };

            let (created, meeting_id) = self
                .storage
                .upsert_calendar_event_meeting_with_description(
                    &ev.event_id,
                    &ev.title,
                    ev.starts_at,
                    Some(ev.ends_at),
                    app_label,
                    &attendees,
                    raw_desc.as_deref(),
                )?;

            if created {
                imported += 1;
            }

            let needs_det_refresh = created
                || self
                    .storage
                    .get_meeting_by_id(&meeting_id)
                    .ok()
                    .flatten()
                    .map(|m| {
                        m.status == MeetingStatus::Scheduled
                            && (m
                                .prep_brief
                                .as_deref()
                                .map(|b| b.trim().is_empty())
                                .unwrap_or(true)
                                || (m.calendar_description.is_some()
                                    && !m.prep_brief.as_deref().unwrap_or("").contains("**Agenda")))
                    })
                    .unwrap_or(false);

            if needs_det_refresh {
                if let Ok(Some(dossier)) =
                    backtext_ai::build_meeting_prep_dossier(&self.storage, &meeting_id)
                {
                    let det = backtext_ai::build_deterministic_meeting_prep_brief(
                        &dossier,
                        profile.preferred_output_language.as_code(),
                    );
                    let _ = self.storage.update_meeting_prep_brief(&meeting_id, &det);
                }
            }

            if created
                && ev.starts_at >= now - Duration::minutes(15)
                && ev.starts_at <= now + Duration::hours(24)
                && llm_prep_queue.len() < 3
            {
                llm_prep_queue.push(meeting_id);
            }
        }
        let _ = self.storage.prune_expired_unrecorded_calendar_meetings(15);

        for mid in llm_prep_queue {
            let storage = self.storage.clone();
            let ai = self.ai.clone();
            let events = self.events.clone();
            tokio::spawn(async move {
                if let Ok(brief) = ai.generate_meeting_prep_brief(&storage, &mid, true).await {
                    events.publish(BacktextEvent::MeetingPrepUpdated {
                        meeting_id: mid,
                        prep_brief: brief,
                    });
                }
            });
        }

        Ok(imported)
    }

    /// Records real microphone audio (5s on macOS / synthetic fallback on Linux), extracts a
    /// genuine 256-dim neural WeSpeaker ResNet34 voiceprint (downloading the CoreML/CPU model
    /// automatically if needed, with DSP fallback offline), and stores it in `user_profile`.
    pub async fn calibrate_real_voiceprint(&self, duration_secs: u64) -> Result<UserProfile> {
        let wav_path = std::env::temp_dir().join(format!(
            "backtext_self_vp_{}.wav",
            uuid::Uuid::new_v4().simple()
        ));
        let recorded = self
            .sensors
            .record_mic_wav(&wav_path.display().to_string(), duration_secs.clamp(3, 15))
            .await
            .unwrap_or(false);

        if recorded && wav_path.exists() {
            let wav_for_extract = wav_path.clone();
            let allow_download = !cfg!(test);
            let extracted = tokio::task::spawn_blocking(move || {
                extract_best_voiceprint_from_wav(&wav_for_extract, allow_download)
            })
            .await
            .ok()
            .and_then(|res| res.ok());
            let _ = std::fs::remove_file(&wav_path);

            if let Some((embedding, model)) = extracted {
                let norm_sq: f32 = embedding.iter().map(|x| x * x).sum();
                if norm_sq > 0.1 {
                    let saved = self
                        .storage
                        .save_self_voiceprint_embedding_with_model(&embedding, model)?;
                    let tel = self.get_telemetry();
                    self.events
                        .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                    return Ok(saved);
                }
            }
        }
        let _ = std::fs::remove_file(&wav_path);
        anyhow::bail!(
            "Stimmkalibrierung fehlgeschlagen: Es wurden keine verwertbaren Sprachdaten vom Mikrofon erfasst."
        )
    }

    pub async fn check_for_updates(&self) -> Result<UpdateCheckResult> {
        let current = env!("CARGO_PKG_VERSION").to_string();
        let resp = self
            .ai
            .http_client()
            .get("https://api.github.com/repos/LukaAsceric/backtext/releases/latest")
            .header("User-Agent", "backtext-desktop")
            .timeout(std::time::Duration::from_secs(6))
            .send()
            .await;

        if let Ok(r) = resp {
            if r.status().is_success() {
                if let Ok(v) = r.json::<serde_json::Value>().await {
                    let latest = v["tag_name"]
                        .as_str()
                        .unwrap_or(&current)
                        .trim_start_matches('v')
                        .to_string();
                    let url = v["html_url"]
                        .as_str()
                        .unwrap_or("https://github.com/LukaAsceric/backtext/releases")
                        .to_string();
                    let notes = v["body"].as_str().unwrap_or("").to_string();
                    let (download_url, asset_name) = v["assets"]
                        .as_array()
                        .and_then(|arr| {
                            arr.iter()
                                .find(|a| {
                                    a["name"]
                                        .as_str()
                                        .map(|n| n.ends_with("_macos_arm64.app.zip"))
                                        .unwrap_or(false)
                                })
                                .or_else(|| {
                                    arr.iter().find(|a| {
                                        a["name"]
                                            .as_str()
                                            .map(|n| n.ends_with(".app.zip"))
                                            .unwrap_or(false)
                                    })
                                })
                                .map(|a| {
                                    (
                                        a["browser_download_url"].as_str().map(|s| s.to_string()),
                                        a["name"].as_str().map(|s| s.to_string()),
                                    )
                                })
                        })
                        .unwrap_or((None, None));
                    let update_available = is_newer_semver(&current, &latest);
                    return Ok(UpdateCheckResult {
                        current_version: current,
                        latest_version: latest,
                        update_available,
                        release_url: url,
                        release_notes: notes,
                        download_url,
                        asset_name,
                    });
                }
            }
        }

        Ok(UpdateCheckResult {
            current_version: current.clone(),
            latest_version: current,
            update_available: false,
            release_url: "https://github.com/LukaAsceric/backtext/releases".into(),
            release_notes: "Aktuell keine Verbindung zu GitHub Releases möglich.".into(),
            download_url: None,
            asset_name: None,
        })
    }

    /// Saves changes to a meeting that was read before. Fails when it was deleted meanwhile.
    pub(super) fn update_existing_meeting(&self, meeting: &Meeting) -> Result<()> {
        if !self.storage.update_meeting(meeting)? {
            anyhow::bail!("Meeting nicht gefunden");
        }
        Ok(())
    }

    pub fn toggle_action_item(&self, meeting_id: &str, action_id: &str) -> Result<MeetingDetail> {
        let mut detail = self
            .storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))?;
        let mut updated_item: Option<ActionItem> = None;
        for item in &mut detail.meeting.action_items {
            if item.id == action_id {
                item.completed = !item.completed;
                if item.completed {
                    item.completed_at = Some(Utc::now());
                    item.completion_source = Some("manual".to_string());
                    item.completion_evidence = None;
                    item.completion_app = None;
                } else {
                    item.completed_at = None;
                    item.completion_source = None;
                    item.completion_evidence = None;
                    item.completion_app = None;
                }
                updated_item = Some(item.clone());
            }
        }
        self.update_existing_meeting(&detail.meeting)?;
        if let Some(ai) = updated_item {
            self.events
                .publish(BacktextEvent::MeetingActionItemUpdated {
                    meeting_id: meeting_id.to_string(),
                    action_item: ai,
                });
        }
        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))
    }

    pub fn delete_action_item(&self, meeting_id: &str, action_id: &str) -> Result<MeetingDetail> {
        let mut detail = self
            .storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))?;
        let before = detail.meeting.action_items.len();
        detail.meeting.action_items.retain(|a| a.id != action_id);
        if detail.meeting.action_items.len() != before {
            self.update_existing_meeting(&detail.meeting)?;
            self.events
                .publish(BacktextEvent::MeetingActionItemDeleted {
                    meeting_id: meeting_id.to_string(),
                    action_id: action_id.to_string(),
                });
        }
        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))
    }

    pub fn auto_complete_meeting_action_item(
        &self,
        meeting_id: &str,
        action_id: &str,
        evidence_quote: &str,
        source_app: &str,
    ) -> Result<Option<ActionItem>> {
        let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? else {
            return Ok(None);
        };
        let mut updated_item: Option<ActionItem> = None;
        for item in &mut detail.meeting.action_items {
            if item.id == action_id && !item.completed {
                item.completed = true;
                item.completed_at = Some(Utc::now());
                item.completion_source = Some("context_auto".to_string());
                item.completion_evidence = Some(evidence_quote.trim().to_string());
                item.completion_app = Some(source_app.trim().to_string());
                updated_item = Some(item.clone());
                break;
            }
        }
        if let Some(ref ai) = updated_item {
            if !self.storage.update_meeting(&detail.meeting)? {
                return Ok(None);
            }
            self.events
                .publish(BacktextEvent::MeetingActionItemUpdated {
                    meeting_id: meeting_id.to_string(),
                    action_item: ai.clone(),
                });
        }
        Ok(updated_item)
    }

    pub fn capture_ambient_sample(
        &self,
        app_name: String,
        window_title: String,
        browser_url: Option<String>,
        visible_text: String,
        clipboard_text: Option<String>,
    ) -> Result<Value> {
        if matches!(self.current_capture_status(), CaptureStatus::Paused { .. }) {
            return Ok(serde_json::json!({
                "decision": "paused",
                "reason": "Hintergrund-Kontexterfassung ist aktuell pausiert."
            }));
        }

        let rules = self.storage.list_privacy_rules()?;
        let profile = self.storage.get_user_profile()?;
        let vocab = self.storage.list_vocabulary()?;
        let prev = self.storage.list_recent_snapshots(1)?.into_iter().next();

        let candidate = RawContextCandidate {
            app_bundle_id: format!("app.{}", app_name.to_lowercase().replace(' ', "")),
            app_name: app_name.clone(),
            window_title,
            browser_url,
            dwell_ms: 18_000,
            dhash_u64: Utc::now().timestamp_millis() as u64,
            visible_text,
            extraction_method: ExtractionMethod::Accessibility,
            is_private_browsing: false,
            is_secure_field_focused: false,
        };

        let shield = self.storage.get_privacy_shield_settings()?;
        let decision = evaluate_context_candidate_with_shield(
            candidate,
            prev.as_ref(),
            &rules,
            &shield,
            &profile,
            &vocab,
        );
        if let FilterDecision::Accepted { ref snapshot } = decision {
            self.storage.insert_context_snapshot(snapshot)?;
            let recent = self.storage.list_recent_snapshots(4)?;
            if let Some(ep) = compact_snapshots_to_episode(&recent) {
                self.storage.upsert_context_episode(&ep)?;
            }
        }

        if let Some(clip) = clipboard_text.filter(|c| !c.trim().is_empty()) {
            let prev_hash = self
                .storage
                .list_clipboard_items(1)?
                .into_iter()
                .next()
                .map(|c| c.content_hash);
            if let Some(item) = evaluate_clipboard_capture_with_shield(
                &app_name,
                &clip,
                false,
                prev_hash.as_deref(),
                &rules,
                &shield,
                &profile,
                &vocab,
            ) {
                self.storage.insert_clipboard_item(&item)?;
            }
        }

        Ok(serde_json::to_value(decision)?)
    }

    pub fn preview_privacy_filter(
        &self,
        app_name: &str,
        window_title: &str,
        browser_url: Option<&str>,
        raw_text: &str,
    ) -> Result<ScrubberPreview> {
        let rules = self.storage.list_privacy_rules()?;
        let shield = self.storage.get_privacy_shield_settings()?;
        let profile = self.storage.get_user_profile()?;
        let vocab = self.storage.list_vocabulary()?;
        Ok(preview_filter_on_sample_with_shield(
            app_name,
            window_title,
            browser_url,
            raw_text,
            &rules,
            &shield,
            &profile,
            &vocab,
        ))
    }

    /// Dictation and file imports use the local STT server; an import may pause between two pieces.
    pub(crate) fn may_stop_idle_stt_server(&self) -> bool {
        !self.is_dictation_active_or_starting() && self.get_media_import().is_none()
    }

    /// Like `is_dictation_active_or_starting`, but only for the dictation that owns the HUD and
    /// the global keys. A dictation into the chat uses neither.
    pub fn is_system_dictation_active_or_starting(&self) -> bool {
        use std::sync::atomic::Ordering;
        // The session is stored before the starting flag is cleared, so check the flag first.
        (self.dictation_starting.load(Ordering::SeqCst)
            && !self.dictation_starting_in_chat.load(Ordering::SeqCst))
            || self
                .active_dictation
                .lock()
                .as_ref()
                .is_some_and(|d| d.mode == "system")
    }

    pub fn is_dictation_active_or_starting(&self) -> bool {
        self.is_dictation_active()
            || self
                .dictation_starting
                .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn process_context_task_inputs(
        &self,
        inputs: Vec<backtext_context::TaskSourceInput>,
        respect_daily_budget: bool,
    ) -> Result<Vec<ContextTask>> {
        let (saved, _) = self
            .process_context_task_inputs_full(inputs, respect_daily_budget)
            .await?;
        Ok(saved)
    }

    pub async fn process_context_task_inputs_full(
        &self,
        inputs: Vec<backtext_context::TaskSourceInput>,
        respect_daily_budget: bool,
    ) -> Result<(Vec<ContextTask>, usize)> {
        let ai_settings = self.storage.get_ai_settings()?;
        if !ai_settings.context_tasks_enabled || inputs.is_empty() {
            return Ok((Vec::new(), 0));
        }
        let profile = self.storage.get_user_profile()?;
        let has_prequalified = inputs.iter().any(|inp| {
            backtext_context::prequalify_context_for_tasks(
                inp,
                &profile,
                &ai_settings.context_tasks_sources,
            )
            .is_some()
        });
        let has_completion_candidate = ai_settings.context_tasks_auto_complete
            && inputs
                .iter()
                .any(|inp| backtext_context::has_completion_signal(&inp.text));
        if !has_prequalified && !has_completion_candidate {
            return Ok((Vec::new(), 0));
        }

        let consume_llm_budget = || {
            if ai_settings.context_tasks_mode != "hybrid" {
                false
            } else if !respect_daily_budget {
                true
            } else {
                let today = Utc::now().date_naive();
                let mut guard = self.daily_task_llm_calls.lock();
                if guard.0 != today {
                    *guard = (today, 0);
                }
                if guard.1 < 30 {
                    guard.1 += 1;
                    true
                } else {
                    false
                }
            }
        };

        let mut saved = Vec::new();
        if has_prequalified {
            let allow_llm = consume_llm_budget();
            saved = self
                .ai
                .derive_context_tasks_hybrid(&self.storage, &inputs, allow_llm)
                .await?;
            for task in &mut saved {
                let cached_img = task
                    .source_snapshot_id
                    .as_deref()
                    .and_then(|sid| self.get_cached_context_screenshot(sid))
                    .or_else(|| {
                        if task.source_kind == "dictation" {
                            inputs
                                .iter()
                                .rev()
                                .find(|inp| inp.source_kind_hint.as_deref() == Some("dictation"))
                                .and_then(|inp| self.get_cached_context_screenshot(&inp.id))
                        } else {
                            None
                        }
                    });
                if let Some(img) = cached_img {
                    if self
                        .storage
                        .set_context_task_screenshot(&task.id, &img)
                        .unwrap_or(false)
                    {
                        task.has_screenshot = true;
                    }
                }
                self.events
                    .publish(BacktextEvent::ContextTaskUpdated(Box::new(task.clone())));
            }
        }

        let mut completed_labels: Vec<(String, String)> = Vec::new();
        if has_completion_candidate {
            let allow_llm = consume_llm_budget();
            let completions = self
                .ai
                .auto_detect_completed_tasks_hybrid(&self.storage, &inputs, allow_llm)
                .await?;
            for prop in completions {
                if let Some(ctx_id) = prop.task_ref.strip_prefix("ctx:") {
                    if let Ok(Some(done)) = self.storage.auto_complete_context_task(
                        ctx_id,
                        &prop.evidence_quote,
                        &prop.source_app,
                    ) {
                        completed_labels.push((done.task.clone(), prop.source_app.clone()));
                        self.events
                            .publish(BacktextEvent::ContextTaskUpdated(Box::new(done)));
                    }
                } else if let Some(rest) = prop.task_ref.strip_prefix("mtg:") {
                    if let Some((meeting_id, action_id)) = rest.split_once(':') {
                        if let Ok(Some(done)) = self.auto_complete_meeting_action_item(
                            meeting_id,
                            action_id,
                            &prop.evidence_quote,
                            &prop.source_app,
                        ) {
                            completed_labels.push((done.task.clone(), prop.source_app.clone()));
                        }
                    }
                }
            }
        }

        let completed_count = completed_labels.len();
        if completed_count > 0
            && ai_settings.context_tasks_notify
            && !matches!(
                self.current_capture_status(),
                CaptureStatus::RecordingMeeting { .. } | CaptureStatus::Paused { .. }
            )
            && !self.is_dictation_active_or_starting()
        {
            let (first_task, first_app) = &completed_labels[0];
            let (title, body) = if completed_count == 1 {
                (
                    format!("Aufgabe automatisch erledigt ({first_app})"),
                    first_task.clone(),
                )
            } else {
                (
                    format!("{completed_count} Aufgaben automatisch erledigt"),
                    format!("{first_task} (+{} weitere)", completed_count - 1),
                )
            };
            self.events
                .publish(BacktextEvent::NativeNotificationRequested {
                    title,
                    body,
                    meeting_id: None,
                    open_route: Some("tasks:completed".into()),
                });
        }

        Ok((saved, completed_count))
    }

    pub fn maybe_dispatch_context_task_notifications(&self, force_bypass_cooldown: bool) {
        let Ok(ai_settings) = self.storage.get_ai_settings() else {
            return;
        };
        if !ai_settings.context_tasks_enabled || !ai_settings.context_tasks_notify {
            return;
        }
        if matches!(
            self.current_capture_status(),
            CaptureStatus::RecordingMeeting { .. } | CaptureStatus::Paused { .. }
        ) || self.is_dictation_active_or_starting()
        {
            return;
        }

        if !force_bypass_cooldown {
            let guard = self.last_task_notify_at.lock();
            if let Some(last) = *guard {
                if Utc::now() - last < Duration::minutes(15) {
                    return;
                }
            }
        }

        let min_conf = if ai_settings.context_tasks_strictness == "balanced" {
            0.85
        } else {
            0.88
        };
        let Ok(tasks) = self.storage.list_unnotified_context_tasks(min_conf, 10) else {
            return;
        };
        if tasks.is_empty() {
            return;
        }

        let first = &tasks[0];
        let (title, body) = if tasks.len() == 1 {
            let title = format!("Neue Aufgabe erkannt ({})", first.source_app);
            let body = first
                .due_hint
                .as_deref()
                .map(|d| format!("{} · Frist: {d}", first.task))
                .unwrap_or_else(|| first.task.clone());
            (title, body)
        } else {
            let title = format!("{} neue Aufgaben erkannt", tasks.len());
            let body = format!("{} (+{} weitere)", first.task, tasks.len() - 1);
            (title, body)
        };

        self.events
            .publish(BacktextEvent::NativeNotificationRequested {
                title,
                body,
                meeting_id: None,
                open_route: Some("tasks:suggestions".into()),
            });

        let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
        let _ = self.storage.mark_context_tasks_notified(&ids);
        *self.last_task_notify_at.lock() = Some(Utc::now());
    }

    pub async fn scan_recent_context_for_tasks_now(&self) -> Result<(Vec<ContextTask>, usize)> {
        let mut inputs: Vec<backtext_context::TaskSourceInput> = self
            .storage
            .list_recent_snapshots(15)?
            .into_iter()
            .map(|snap| backtext_context::TaskSourceInput {
                id: snap.id,
                source_kind_hint: None,
                app_bundle_id: snap.app_bundle_id,
                app_name: snap.app_name,
                window_title: snap.window_title,
                browser_url: snap.browser_url,
                text: snap.extracted_text,
                dwell_ms: snap.dwell_ms,
                captured_at: snap.captured_at,
                project_tag: snap.project_tag,
            })
            .collect();

        for dict in self.storage.list_dictation_history(5)? {
            if dict.cleaned_text.trim().is_empty() {
                continue;
            }
            inputs.push(backtext_context::TaskSourceInput {
                id: dict.id,
                source_kind_hint: Some("dictation".into()),
                app_bundle_id: String::new(),
                app_name: dict.target_app,
                window_title: "Diktat".into(),
                browser_url: None,
                text: dict.cleaned_text,
                dwell_ms: dict.duration_ms.max(8_000),
                captured_at: dict.created_at,
                project_tag: None,
            });
        }

        let (saved, completed_count) = self.process_context_task_inputs_full(inputs, false).await?;
        if !saved.is_empty() {
            self.maybe_dispatch_context_task_notifications(true);
        }
        Ok((saved, completed_count))
    }
}

fn parse_semver_triple(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn is_newer_semver(current: &str, candidate: &str) -> bool {
    match (parse_semver_triple(current), parse_semver_triple(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => !candidate.is_empty() && candidate != current,
    }
}
