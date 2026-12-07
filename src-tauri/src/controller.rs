use anyhow::Result;
use backtext_ai::{
    detect_crispasr_binary_path, detect_subscription_cli_path, detect_whisper_cli_path,
    detect_whisper_server_path, download_nemotron_model, download_whisper_model,
    list_nemotron_models, list_ollama_models, list_provider_models, list_whisper_models,
    stop_crispasr_server, stop_whisper_server, stt_readiness_status, test_provider_connection,
    transcribe_wav_file, EnhancedMeetingResult, HybridAiEngine,
};
#[cfg(test)]
use backtext_ai::TranscribedUtterance;
use backtext_context::{
    compact_snapshots_to_episode, evaluate_clipboard_capture_with_shield,
    evaluate_context_candidate_with_shield, preview_filter_on_sample_with_shield, FilterDecision,
    RawContextCandidate, ScrubberPreview,
};
use backtext_core::*;
use backtext_mcp::{McpClientConfigSnippets, McpServer};
use backtext_meeting::{
    are_neural_voiceprint_models_cached, assign_windows_to_turns_with_ids,
    extract_best_voiceprint_256, extract_best_voiceprint_for_window,
    extract_best_voiceprint_from_wav, neural_voiceprint_model_status,
    preferred_neural_backend_label, read_wav_and_spans, recluster_windows_session_normalized,
    run_inprocess_neural_diarization, run_speakrs_diarization, scheduled_meeting_matches_time,
    suppress_speaker_echo_in_mic, warm_neural_embedding_model, write_wav_pcm16,
    DiarizationWindow, ScreenShareDeduplicator, SpeakerAttributionSession,
};
use backtext_platform::{
    default_platform_sensors, fetch_and_parse_ics_url, DictationCaptureSession,
    DictationPreviewEvent, DualAudioStreamEvent, PermissionStatus, PlatformSensors,
};
use backtext_storage::granola_import::detect_local_granola_cache_path;
use backtext_storage::secrets::{
    KEY_ANTHROPIC, KEY_DEEPGRAM, KEY_GEMINI, KEY_GROQ, KEY_OPENAI, KEY_OPENROUTER, KEY_PRIMALABS,
};
use backtext_storage::StorageEngine;
use chrono::{Duration, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Max buffered full-meeting PCM (~45 min @ 16 kHz ≈ 172 MB f32) for post-recording neural speaker diarization.
const MAX_FULL_DIARIZATION_SAMPLES: usize = 16_000 * 60 * 45;

#[derive(Clone)]
struct RawSystemUtterance {
    audio_start_ms: u64,
    audio_end_ms: u64,
    wall_start_ms: u64,
    wall_end_ms: u64,
    text: String,
    confidence: f32,
    visual_hint: Option<String>,
    voiceprint: Vec<f32>,
    voiceprint_model: String,
}

struct LiveMeetingRuntime {
    attribution: SpeakerAttributionSession,
    screenshare_dedup: ScreenShareDeduplicator,
    screenshare_saved_count: usize,
    sim_step: usize,
    started_at: chrono::DateTime<Utc>,
    session_offset_ms: u64,
    elapsed_ms: u64,
    recent_system_texts: Vec<String>,
    last_system_tail: String,
    last_mic_tail: String,
    last_segment: Option<TranscriptSegment>,
    sys_pcm_full: Vec<f32>,
    sys_sample_rate: u32,
    sys_audio_cursor_ms: u64,
    raw_system_utterances: Vec<RawSystemUtterance>,
    calendar_attendees: Vec<(String, String)>,
}

impl LiveMeetingRuntime {
    fn new(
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

fn build_rolling_stt_prompt(vocab_prompt: &str, recent_tail: &str) -> String {
    let tail = recent_tail.trim();
    if tail.is_empty() {
        return vocab_prompt.to_string();
    }
    // Keep trailing ~140 chars of previous utterance on this channel for Whisper sentence continuity
    let chars: Vec<char> = tail.chars().collect();
    let snippet: String = if chars.len() > 140 {
        chars[chars.len() - 140..].iter().collect()
    } else {
        tail.to_string()
    };
    if vocab_prompt.trim().is_empty() {
        snippet
    } else {
        format!("{vocab_prompt} {snippet}")
    }
}

fn append_rolling_tail(current: &mut String, next: &str) {
    let clean = next.trim();
    if clean.is_empty() {
        return;
    }
    if !current.is_empty() {
        current.push(' ');
    }
    current.push_str(clean);
    let chars: Vec<char> = current.chars().collect();
    if chars.len() > 180 {
        *current = chars[chars.len() - 180..].iter().collect();
    }
}

fn merge_utterance_text(prev: &str, next: &str) -> String {
    let a = prev.trim();
    let b = next.trim();
    if a.is_empty() {
        return b.to_string();
    }
    if b.is_empty() {
        return a.to_string();
    }
    // If next starts with punctuation, attach without inserting a stray space
    if b.starts_with([',', '.', '!', '?', ';', ':', '…']) {
        return format!("{a}{b}");
    }
    // Avoid duplicating exact overlapping boundary words across chunks
    let a_words: Vec<&str> = a.split_whitespace().collect();
    let b_words: Vec<&str> = b.split_whitespace().collect();
    let max_overlap = a_words.len().min(b_words.len()).min(3);
    for overlap in (1..=max_overlap).rev() {
        let a_tail = &a_words[a_words.len() - overlap..];
        let b_head = &b_words[..overlap];
        if a_tail
            .iter()
            .zip(b_head.iter())
            .all(|(x, y)| {
                x.trim_matches(|c: char| !c.is_alphanumeric())
                    .eq_ignore_ascii_case(y.trim_matches(|c: char| !c.is_alphanumeric()))
            })
        {
            let rest = b_words[overlap..].join(" ");
            return if rest.is_empty() {
                a.to_string()
            } else {
                format!("{a} {rest}")
            };
        }
    }
    format!("{a} {b}")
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
}

struct ActiveDictationState {
    mode: String,
    target_app: String,
    target_pid: Option<i32>,
    session: DictationCaptureSession,
    preview_handle: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Clone)]
pub struct AppController {
    pub storage: StorageEngine,
    pub events: EventBus,
    pub ai: HybridAiEngine,
    pub mcp: McpServer,
    pub sensors: Arc<dyn PlatformSensors>,
    http_auth_token: String,
    capture_status: Arc<Mutex<CaptureStatus>>,
    live_sessions: Arc<Mutex<HashMap<String, LiveMeetingRuntime>>>,
    active_recorders: Arc<Mutex<HashMap<String, (tokio::sync::oneshot::Sender<()>, Arc<AtomicBool>)>>>,
    active_dictation: Arc<Mutex<Option<ActiveDictationState>>>,
    dictation_started_at: Arc<Mutex<Option<std::time::Instant>>>,
    telemetry: Arc<Mutex<DaemonTelemetry>>,
    pending_manual_stop: Arc<Mutex<bool>>,
}

/// Returns `true` when `shortcut` is a modifier-only or double-tap trigger handled by our native
/// macOS CGEvent/NSEvent hotkey watcher rather than Carbon `RegisterEventHotKey`.
pub fn is_modifier_only_shortcut(shortcut: &str) -> bool {
    let s = shortcut.trim();
    s.starts_with("DoubleTap:") || s.starts_with("Modifier:")
}

/// Validates canonical modifier-only shortcut specs (`DoubleTap:Option`, `Modifier:Option`,
/// `Modifier:Fn`, etc.).
pub fn is_valid_modifier_only_shortcut(shortcut: &str) -> bool {
    matches!(
        shortcut.trim(),
        "DoubleTap:Option"
            | "DoubleTap:Command"
            | "DoubleTap:Control"
            | "DoubleTap:Shift"
            | "Modifier:Option"
            | "Modifier:Command"
            | "Modifier:Control"
            | "Modifier:Shift"
            | "Modifier:Fn"
    )
}

pub fn normalize_voice_typing_trigger_mode(mode: &str) -> &'static str {
    if mode.trim().eq_ignore_ascii_case("hold") {
        "hold"
    } else {
        "toggle"
    }
}

pub fn format_shortcut_display(shortcut: &str) -> String {
    match shortcut.trim() {
        "DoubleTap:Option" => "2× ⌥ Option".to_string(),
        "DoubleTap:Command" => "2× ⌘ Command".to_string(),
        "DoubleTap:Control" => "2× ⌃ Control".to_string(),
        "DoubleTap:Shift" => "2× ⇧ Shift".to_string(),
        "Modifier:Option" => "⌥ Option".to_string(),
        "Modifier:Command" => "⌘ Command".to_string(),
        "Modifier:Control" => "⌃ Control".to_string(),
        "Modifier:Shift" => "⇧ Shift".to_string(),
        "Modifier:Fn" => "Fn".to_string(),
        "Alt+Space" => "⌥ Space".to_string(),
        "CommandOrControl+Shift+Space" => "⌘⇧ Space".to_string(),
        "Alt+Shift+Space" => "⌥⇧ Space".to_string(),
        "CommandOrControl+Shift+B" => "⌘⇧ B".to_string(),
        "CommandOrControl+Shift+K" => "⌘⇧ K".to_string(),
        "Control+Space" => "⌃ Space".to_string(),
        "Alt+Shift+D" => "⌥⇧ D".to_string(),
        "CommandOrControl+Shift+D" => "⌘⇧ D".to_string(),
        "Alt+V" => "⌥ V".to_string(),
        other => {
            let mut mods = String::new();
            let mut key = String::new();
            for part in other.split('+') {
                match part.trim() {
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
                PathBuf::from(home).join(".backtext-data").join("backtext.db")
            });
        Self::open_at(db_path)
    }

    pub fn open_at(db_path: PathBuf) -> Result<Self> {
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
            global_shortcut: format_shortcut_display(&saved_shortcut),
            voice_typing_shortcut: format_shortcut_display(&saved_vt_shortcut),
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

        Ok(Self {
            storage,
            events,
            ai,
            mcp,
            sensors,
            http_auth_token,
            capture_status: Arc::new(Mutex::new(CaptureStatus::Active)),
            live_sessions: Arc::new(Mutex::new(HashMap::new())),
            active_recorders: Arc::new(Mutex::new(HashMap::new())),
            active_dictation: Arc::new(Mutex::new(None)),
            dictation_started_at: Arc::new(Mutex::new(None)),
            telemetry: Arc::new(Mutex::new(initial_telemetry)),
            pending_manual_stop: Arc::new(Mutex::new(false)),
        })
    }

    pub fn http_auth_token(&self) -> &str {
        &self.http_auth_token
    }

    pub fn take_manual_stop_flag(&self) -> bool {
        let mut guard = self.pending_manual_stop.lock();
        let was = *guard;
        *guard = false;
        was
    }

    pub fn update_telemetry<F: FnOnce(&mut DaemonTelemetry)>(&self, f: F) -> DaemonTelemetry {
        let mut guard = self.telemetry.lock();
        f(&mut guard);
        guard.demo_data_present = self.storage.has_demo_data().unwrap_or(false);
        guard.clone()
    }

    pub fn get_telemetry(&self) -> DaemonTelemetry {
        let mut guard = self.telemetry.lock();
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
        guard.clone()
    }

    pub async fn bootstrap(&self) -> Result<BootstrapPayload> {
        let permissions = self.sensors.check_permissions().await;
        let status = self.current_capture_status();
        let ai_settings = self.storage.get_ai_settings()?;
        let ollama_models =
            list_ollama_models(self.ai.http_client(), &ai_settings.ollama_url).await;
        let bin_hint = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join("backtext-mcp").display().to_string()));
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
        })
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
        self.events.publish(BacktextEvent::CaptureStatusChanged(next.clone()));
        next
    }

    /// Finds a scheduled (`MeetingStatus::Scheduled`, unrecorded) meeting in storage ONLY if its
    /// date and start time strictly match `now` within the `[-10 min, +15 min]` tolerance window
    /// (and the meeting has not already ended and is not an all-day / >6h calendar blocker).
    pub fn find_matching_scheduled_meeting(
        &self,
        now: chrono::DateTime<Utc>,
        calendar_event_id: Option<&str>,
        detected_title: Option<&str>,
    ) -> Option<Meeting> {
        let meetings = self.storage.list_meetings().ok()?;
        let cal_id = calendar_event_id.map(str::trim).filter(|s| !s.is_empty());
        let title_low = detected_title.unwrap_or("").trim().to_lowercase();

        meetings
            .into_iter()
            .filter(|m| {
                m.status == MeetingStatus::Scheduled
                    && m.transcript_count == 0
                    && scheduled_meeting_matches_time(now, m.started_at, m.ended_at)
            })
            .min_by_key(|m| {
                let cal_rank: u8 = match (cal_id, m.calendar_event_id.as_deref()) {
                    (Some(a), Some(b)) if a == b => 0,
                    _ => 1,
                };
                let title_rank: u8 = if !title_low.is_empty()
                    && !m.title.trim().is_empty()
                    && (title_low.contains(&m.title.trim().to_lowercase())
                        || m.title.trim().to_lowercase().contains(&title_low))
                {
                    0
                } else {
                    1
                };
                let delta_secs = (m.started_at - now).num_seconds().abs();
                (cal_rank, title_rank, delta_secs)
            })
    }

    pub fn start_live_meeting(
        &self,
        existing_meeting_id: Option<String>,
        title: Option<String>,
        detected_app: Option<String>,
    ) -> Result<MeetingDetail> {
        let profile = self.storage.get_user_profile()?;
        let default_template_id = self
            .storage
            .get_ai_settings()
            .ok()
            .map(|s| s.default_meeting_template_id)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "general".into());
        let now = Utc::now();

        let mut resume_offset_ms = 0u64;
        let mut prior_system_tail = String::new();
        let mut prior_mic_tail = String::new();

        let mut meeting = if let Some(ref mid) = existing_meeting_id {
            if let Some(detail) = self.storage.get_meeting_detail(mid)? {
                let has_prior_transcript = !detail.transcript.is_empty();
                if let Some(max_end_ms) = detail.transcript.iter().map(|s| s.end_ms).max() {
                    if max_end_ms > 0 {
                        resume_offset_ms = max_end_ms.saturating_add(1_500);
                    }
                }
                if let Some(last_sys) = detail
                    .transcript
                    .iter()
                    .rev()
                    .find(|s| s.channel == AudioChannel::System)
                {
                    append_rolling_tail(&mut prior_system_tail, &last_sys.text);
                }
                if let Some(last_mic) = detail
                    .transcript
                    .iter()
                    .rev()
                    .find(|s| s.channel == AudioChannel::Microphone)
                {
                    append_rolling_tail(&mut prior_mic_tail, &last_mic.text);
                }
                let mut m = detail.meeting;
                let was_scheduled = m.status == MeetingStatus::Scheduled;
                m.status = MeetingStatus::Live;
                m.ended_at = None;
                if was_scheduled {
                    if let Some(app_name) = detected_app
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        m.detected_app = app_name.to_string();
                    }
                }
                // Only update started_at when recording a scheduled/empty meeting for the first time;
                // when resuming an already-transcribed meeting, preserve its original start timestamp.
                if !has_prior_transcript {
                    m.started_at = now;
                }
                m
            } else {
                anyhow::bail!("Meeting '{mid}' not found");
            }
        } else {
            let new_id = format!("mtg_{}", uuid::Uuid::new_v4().simple());
            let title_val = title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Live Produkt- & Agenten-Sync".to_string());
            let series_key = compute_series_key(&title_val);
            Meeting {
                id: new_id,
                title: title_val,
                calendar_event_id: None,
                detected_app: detected_app.unwrap_or_else(|| "Zoom (Auto-Erkennung ohne Bot)".into()),
                project_tag: profile.active_projects.first().cloned(),
                started_at: now,
                ended_at: None,
                status: MeetingStatus::Live,
                template_id: default_template_id,
                prep_brief: Some("Bot-freie Dual-Channel-Aufnahme aktiv (Kanal 0: Eigenes Mikrofon · Kanal 1: ScreenCaptureKit System-Audio).".into()),
                raw_user_notes: String::new(),
                executive_summary: String::new(),
                enhanced_markdown: String::new(),
                action_items: vec![],
                participants: vec![MeetingParticipant {
                    speaker_label: "SELF".into(),
                    display_name: format!("{} (Ich)", profile.display_name),
                    person_id: None,
                    email: None,
                    is_self: true,
                    identification_source: IdentificationSource::MicSelf,
                    confidence: 1.0,
                    talk_time_ms: 0,
                }],
                transcript_count: 0,
                screenshare_count: 0,
                duration_ms: None,
                folder_ids: vec![],
                series_key,
            }
        };

        if !meeting.participants.iter().any(|p| p.is_self) {
            meeting.participants.insert(
                0,
                MeetingParticipant {
                    speaker_label: "SELF".into(),
                    display_name: format!("{} (Ich)", profile.display_name),
                    person_id: None,
                    email: None,
                    is_self: true,
                    identification_source: IdentificationSource::MicSelf,
                    confidence: 1.0,
                    talk_time_ms: 0,
                },
            );
        }

        self.storage.save_meeting(&meeting)?;

        // Only treat genuine calendar/email attendees as calendar priors so anonymous prior-session
        // clusters (`Sprecher 1`) never force 1:1 clustering on a resumed multi-speaker recording.
        let cal_attendees: Vec<(String, String)> = meeting
            .participants
            .iter()
            .filter(|p| {
                !p.is_self
                    && (p.identification_source == IdentificationSource::CalendarPrior
                        || p.email.is_some())
            })
            .map(|p| {
                (
                    p.display_name.clone(),
                    p.email.clone().unwrap_or_else(|| "invitee@company.io".into()),
                )
            })
            .collect();

        let mut rt = LiveMeetingRuntime::new(&meeting.id, &profile.display_name, cal_attendees, now);
        rt.session_offset_ms = resume_offset_ms;
        rt.elapsed_ms = resume_offset_ms;
        rt.last_system_tail = prior_system_tail;
        rt.last_mic_tail = prior_mic_tail;
        rt.attribution.seed_existing_talk_times(&meeting.participants);

        self.live_sessions.lock().insert(meeting.id.clone(), rt);

        let status = CaptureStatus::RecordingMeeting {
            meeting_id: meeting.id.clone(),
            meeting_title: meeting.title.clone(),
            started_at: now,
        };
        *self.capture_status.lock() = status.clone();
        self.events.publish(BacktextEvent::CaptureStatusChanged(status));

        // Immediately start continuous dual-channel audio recording (Mic + ScreenCaptureKit System Audio)
        self.start_continuous_recorder_for_meeting(&meeting.id);

        self.storage
            .get_meeting_detail(&meeting.id)?
            .ok_or_else(|| anyhow::anyhow!("Failed to load started meeting"))
    }

    pub fn stop_recorder_for_meeting(&self, meeting_id: &str) -> Option<Arc<AtomicBool>> {
        if let Some((tx, done)) = self.active_recorders.lock().remove(meeting_id) {
            let _ = tx.send(());
            return Some(done);
        }
        None
    }

    fn stop_all_recorders(&self) {
        let drains: Vec<tokio::sync::oneshot::Sender<()>> = self
            .active_recorders
            .lock()
            .drain()
            .map(|(_, (tx, _))| tx)
            .collect();
        for tx in drains {
            let _ = tx.send(());
        }
    }

    fn meeting_recordings_dir(&self, meeting_id: &str) -> PathBuf {
        let base = std::env::var("HOME")
            .map(|h| PathBuf::from(h).join(".backtext-data").join("recordings"))
            .unwrap_or_else(|_| std::env::temp_dir().join("backtext-recordings"));
        base.join(meeting_id)
    }

    /// Spawns a persistent background dual-audio recording & live transcription task for `meeting_id`.
    /// Streams real-time audio levels every 500ms and flushes WAV chunks with natural sentence-pause detection.
    pub fn start_continuous_recorder_for_meeting(&self, meeting_id: &str) {
        self.stop_all_recorders();
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        let finished = Arc::new(AtomicBool::new(false));
        self.active_recorders
            .lock()
            .insert(meeting_id.to_string(), (stop_tx, finished.clone()));

        let ctrl = self.clone();
        let mid = meeting_id.to_string();
        let session_offset_secs = self
            .live_sessions
            .lock()
            .get(meeting_id)
            .map(|r| r.session_offset_ms / 1000)
            .unwrap_or(0);
        rt.spawn(async move {
            // Isolate each recording/resume session in its own subdir so WAV chunk files never collide
            let rec_dir = ctrl
                .meeting_recordings_dir(&mid)
                .join(format!("session_{}", Utc::now().timestamp_millis()));
            let _ = std::fs::create_dir_all(&rec_dir);
            let chunk_secs = ctrl
                .storage
                .get_ai_settings()
                .map(|s| s.stt_max_chunk_secs.clamp(6, 20) as u64)
                .unwrap_or(12);

            let mut session = match ctrl
                .sensors
                .start_dual_audio_stream(&rec_dir.display().to_string(), chunk_secs)
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    ctrl.events.publish(BacktextEvent::RecordingAudioLevel {
                        meeting_id: mid.clone(),
                        mic_level: 0.0,
                        system_level: 0.0,
                        mic_active: false,
                        system_active: false,
                        elapsed_secs: session_offset_secs,
                        stt_ready: false,
                        stt_status: "Audio-Aufnahme konnte nicht gestartet werden".into(),
                        warning: Some(err.to_string()),
                    });
                    ctrl.active_recorders.lock().remove(&mid);
                    finished.store(true, Ordering::Release);
                    return;
                }
            };

            let mut tick_idx: u64 = 0;
            let mut cached_stt = (false, String::new());
            let mut last_stt_error: Option<String> = None;

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        session.stop();
                        // Drain final flushed chunk if emitted during graceful shutdown
                        let _ = tokio::time::timeout(std::time::Duration::from_millis(3200), async {
                            while let Some(ev) = session.rx.recv().await {
                                if let DualAudioStreamEvent::Chunk { mic_wav_path, system_wav_path, .. } = ev {
                                    let _ = ctrl.process_recorded_audio_pair(&mid, mic_wav_path, system_wav_path).await;
                                }
                            }
                        }).await;
                        break;
                    }
                    maybe_ev = session.rx.recv() => {
                        let Some(ev) = maybe_ev else {
                            break;
                        };
                        match ev {
                            DualAudioStreamEvent::Level {
                                mic_rms,
                                system_rms,
                                mic_active,
                                system_active,
                                elapsed_secs,
                                error,
                            } => {
                                if tick_idx % 8 == 0 {
                                    if let Ok(ai_cfg) = ctrl.storage.get_ai_settings() {
                                        cached_stt = stt_readiness_status(&ai_cfg, ctrl.storage.secrets());
                                    }
                                }
                                tick_idx += 1;
                                ctrl.events.publish(BacktextEvent::RecordingAudioLevel {
                                    meeting_id: mid.clone(),
                                    mic_level: mic_rms,
                                    system_level: system_rms,
                                    mic_active,
                                    system_active,
                                    elapsed_secs: elapsed_secs.saturating_add(session_offset_secs),
                                    stt_ready: cached_stt.0,
                                    stt_status: cached_stt.1.clone(),
                                    warning: error.or_else(|| last_stt_error.clone()),
                                });
                            }
                            DualAudioStreamEvent::Chunk {
                                mic_wav_path,
                                system_wav_path,
                                ..
                            } => {
                                match ctrl
                                    .process_recorded_audio_pair(&mid, mic_wav_path, system_wav_path)
                                    .await
                                {
                                    Ok(_) => {
                                        last_stt_error = None;
                                    }
                                    Err(err) => {
                                        last_stt_error = Some(format!("Transkription: {err}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            ctrl.active_recorders.lock().remove(&mid);
            finished.store(true, Ordering::Release);
        });
    }

    /// Captures a targeted macOS ScreenCaptureKit screenshot of the active meeting window
    /// (Teams Desktop, Teams Browser/PWA, Zoom, Meet, or frontmost presentation) during a live
    /// meeting, deduplicates via `ScreenShareDeduplicator`, runs Apple Vision OCR, and persists
    /// new Screen-Captures with accurate meeting timestamps.
    pub async fn capture_live_screenshare_if_changed(
        &self,
        meeting_id: &str,
        preferred_app: Option<&str>,
        force: bool,
    ) -> Result<bool> {
        const MAX_AUTO_SCREENSHARES_PER_MEETING: usize = 120;
        const MAX_MANUAL_SCREENSHARES_PER_MEETING: usize = 200;

        let shot = self
            .sensors
            .capture_meeting_screenshot_ocr(true, preferred_app)
            .await?;
        if !shot.ok
            || shot.dhash_u64 == 0
            || (shot.image_data_url.is_none() && shot.ocr_text.trim().len() < 6)
        {
            return Ok(false);
        }

        let elapsed_ms = {
            let mut sessions = self.live_sessions.lock();
            let Some(rt) = sessions.get_mut(meeting_id) else {
                return Ok(false);
            };
            let max_frames = if force {
                MAX_MANUAL_SCREENSHARES_PER_MEETING
            } else {
                MAX_AUTO_SCREENSHARES_PER_MEETING
            };
            if rt.screenshare_saved_count >= max_frames {
                return Ok(false);
            }
            let wall_ms = (Utc::now() - rt.started_at).num_milliseconds().max(0) as u64;
            let real_elapsed_ms = rt.session_offset_ms.saturating_add(wall_ms);
            if !force
                && !rt
                    .screenshare_dedup
                    .should_capture_periodic_frame(shot.dhash_u64, real_elapsed_ms, 6_000)
            {
                return Ok(false);
            }
            rt.screenshare_saved_count += 1;
            real_elapsed_ms
        };

        let presenter_banner = shot.ocr_text.lines().map(|l| l.trim()).find(|l| {
            let low = l.to_lowercase();
            l.len() >= 6
                && l.len() <= 96
                && (low.contains("teilt den bildschirm")
                    || low.contains("präsentiert")
                    || low.contains("is sharing")
                    || low.contains("is presenting"))
        });

        let first_ocr_line = shot
            .ocr_text
            .lines()
            .map(|l| l.trim())
            .find(|l| l.chars().count() >= 4 && Some(*l) != presenter_banner);

        let slide_title = first_ocr_line
            .or_else(|| {
                shot.window_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("Geteilter Bildschirm")
            .chars()
            .take(72)
            .collect::<String>();

        let source_label = if let Some(banner) = presenter_banner {
            banner.to_string()
        } else {
            match (
                shot.app_name.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                shot.window_title.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            ) {
                (Some(app), Some(win)) => {
                    let short_win: String = win.chars().take(48).collect();
                    format!("{app} — {short_win}")
                }
                (Some(app), None) => app.to_string(),
                (None, Some(win)) => win.chars().take(56).collect(),
                (None, None) => "Screen-Capture (macOS Vision OCR)".into(),
            }
        };

        let frame = ScreenShareFrame {
            id: format!("frame_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: meeting_id.to_string(),
            captured_at_ms: elapsed_ms,
            presenter_name: Some(source_label),
            dhash_hex: shot.dhash_hex,
            image_data_url: shot.image_data_url,
            ocr_text: shot.ocr_text,
            slide_title,
        };
        self.storage.insert_screenshare_frame(&frame)?;
        self.events.publish(BacktextEvent::ScreenShareCaptured(frame));
        Ok(true)
    }

    async fn process_recorded_audio_pair(
        &self,
        meeting_id: &str,
        mic_wav_path: Option<String>,
        system_wav_path: Option<String>,
    ) -> Result<usize> {
        let profile = self.storage.get_user_profile()?;
        let profile_lang = profile.preferred_output_language.as_code().to_string();
        let vocab = self.storage.list_vocabulary()?;
        let ai_settings = self.storage.get_ai_settings()?;
        let attendee_names: Vec<String> = self
            .storage
            .get_meeting_detail(meeting_id)?
            .map(|d| d.meeting.participants.into_iter().map(|p| p.display_name).collect())
            .unwrap_or_default();
        let vocab_prompt = build_stt_vocabulary_prompt(&profile, &vocab, &attendee_names);

        let visual_speaker_hint = self
            .sensors
            .observe_active_window()
            .await
            .ok()
            .and_then(|w| w.detected_active_speaker_tile);

        // Preload both WAV tracks so we can suppress loudspeaker bleed from the mic track BEFORE STT
        let sys_loaded = system_wav_path
            .as_ref()
            .and_then(|p| read_wav_and_spans(&PathBuf::from(p)).ok().map(|d| (PathBuf::from(p), d)));
        let mic_loaded = mic_wav_path
            .as_ref()
            .and_then(|p| read_wav_and_spans(&PathBuf::from(p)).ok().map(|d| (PathBuf::from(p), d)));

        let mut added = 0usize;
        // Seed with recent System utterances + rolling Whisper tails for continuity across chunks
        let (mut system_utterance_texts, sys_tail_snapshot, mic_tail_snapshot) = {
            let sessions = self.live_sessions.lock();
            sessions
                .get(meeting_id)
                .map(|rt| {
                    (
                        rt.recent_system_texts.clone(),
                        rt.last_system_tail.clone(),
                        rt.last_mic_tail.clone(),
                    )
                })
                .unwrap_or_default()
        };

        // Helper to coalesce consecutive segments from the exact same speaker/channel cleanly.
        // Avoids chopping mid-sentence: once a segment passes ~360 chars or ~26s, wait until
        // the previous text finishes a sentence (`. ! ? …`) before starting a new citation anchor,
        // up to a hard safety ceiling of 820 chars / 55s.
        let coalesce_or_commit = |rt: &mut LiveMeetingRuntime, seg: TranscriptSegment| -> (TranscriptSegment, bool) {
            if let Some(prev) = rt.last_segment.as_mut() {
                let gap_ms = seg.start_ms.saturating_sub(prev.end_ms);
                let combined_chars = prev.text.chars().count() + seg.text.chars().count();
                let combined_span_ms = seg.end_ms.saturating_sub(prev.start_ms);
                let prev_ends_sentence = prev
                    .text
                    .trim_end()
                    .ends_with(['.', '!', '?', '…']);
                let below_soft_cap = combined_chars <= 380 && combined_span_ms <= 26_000;
                let continue_mid_sentence =
                    !prev_ends_sentence && combined_chars <= 820 && combined_span_ms <= 55_000;
                if prev.speaker_label == seg.speaker_label
                    && prev.channel == seg.channel
                    && gap_ms <= 6_500
                    && (below_soft_cap || continue_mid_sentence)
                {
                    prev.text = merge_utterance_text(&prev.text, &seg.text);
                    prev.end_ms = prev.end_ms.max(seg.end_ms);
                    return (prev.clone(), true);
                }
            }
            rt.last_segment = Some(seg.clone());
            (seg, false)
        };

        // 1. Always transcribe System Audio FIRST so we can deduplicate residual loudspeaker echo on the mic channel
        if let Some((sys_path, (sr, samples, spans))) = sys_loaded.as_ref() {
            let chunk_dur_ms =
                ((samples.len() as u64).saturating_mul(1000)) / ((*sr).max(1) as u64);

            // Always append raw system PCM into the continuous recording buffer (even quiet chunks)
            // so post-recording neural diarization (`speakrs` / CMVN) aligns 1:1 with utterance offsets.
            let chunk_audio_offset_ms = {
                let mut sessions = self.live_sessions.lock();
                let rt = sessions
                    .entry(meeting_id.to_string())
                    .or_insert_with(|| {
                        LiveMeetingRuntime::new(meeting_id, &profile.display_name, vec![], Utc::now())
                    });
                let offset_ms = rt.sys_audio_cursor_ms;
                if *sr > 0 && !samples.is_empty() {
                    if rt.sys_pcm_full.is_empty() {
                        rt.sys_sample_rate = *sr;
                    }
                    if rt.sys_sample_rate == *sr
                        && rt.sys_pcm_full.len() + samples.len() <= MAX_FULL_DIARIZATION_SAMPLES
                    {
                        rt.sys_pcm_full.extend_from_slice(samples);
                        rt.sys_audio_cursor_ms =
                            ((rt.sys_pcm_full.len() as u64).saturating_mul(1000))
                                / (rt.sys_sample_rate.max(1) as u64);
                    }
                }
                offset_ms
            };

            if !spans.is_empty() {
                let (chunk_vp, chunk_vp_model) = extract_best_voiceprint_256(samples, *sr, false);
                let sys_prompt = build_rolling_stt_prompt(&vocab_prompt, &sys_tail_snapshot);
                let utterances = transcribe_wav_file(
                    self.ai.http_client(),
                    sys_path,
                    &sys_prompt,
                    &profile_lang,
                    &ai_settings,
                    self.storage.secrets(),
                )
                .await?;

                let chunk_base_ms = {
                    let mut sessions = self.live_sessions.lock();
                    let rt = sessions
                        .entry(meeting_id.to_string())
                        .or_insert_with(|| {
                            LiveMeetingRuntime::new(
                                meeting_id,
                                &profile.display_name,
                                vec![],
                                Utc::now(),
                            )
                        });
                    rt.attribution.begin_audio_chunk();
                    let wall_ms = (Utc::now() - rt.started_at).num_milliseconds().max(0) as u64;
                    rt.session_offset_ms
                        .saturating_add(wall_ms.saturating_sub(chunk_dur_ms))
                        .max(rt.elapsed_ms.saturating_sub(1500))
                        .max(rt.session_offset_ms)
                };

                for utt in utterances {
                    if !utt.text.trim().is_empty() {
                        system_utterance_texts.push(utt.text.clone());
                    }
                    let (seg_vp, seg_vp_model) = extract_best_voiceprint_for_window(
                        samples,
                        *sr,
                        utt.start_ms,
                        utt.end_ms,
                        false,
                    )
                    .unwrap_or_else(|| (chunk_vp.clone(), chunk_vp_model));

                    let mut sessions = self.live_sessions.lock();
                    let rt = sessions
                        .entry(meeting_id.to_string())
                        .or_insert_with(|| {
                            LiveMeetingRuntime::new(
                                meeting_id,
                                &profile.display_name,
                                vec![],
                                Utc::now(),
                            )
                        });
                    if !utt.text.trim().is_empty() {
                        rt.recent_system_texts.push(utt.text.clone());
                        if rt.recent_system_texts.len() > 5 {
                            let excess = rt.recent_system_texts.len() - 5;
                            rt.recent_system_texts.drain(0..excess);
                        }
                        append_rolling_tail(&mut rt.last_system_tail, &utt.text);
                    }

                    let start_ms = chunk_base_ms + utt.start_ms;
                    let end_ms = chunk_base_ms + utt.end_ms.max(utt.start_ms + 800);
                    rt.elapsed_ms = rt.elapsed_ms.max(end_ms);

                    if !utt.text.trim().is_empty() {
                        let audio_start = chunk_audio_offset_ms + utt.start_ms;
                        let audio_end =
                            chunk_audio_offset_ms + utt.end_ms.max(utt.start_ms + 400);
                        rt.raw_system_utterances.push(RawSystemUtterance {
                            audio_start_ms: audio_start,
                            audio_end_ms: audio_end,
                            wall_start_ms: start_ms,
                            wall_end_ms: end_ms,
                            text: utt.text.clone(),
                            confidence: utt.confidence,
                            visual_hint: visual_speaker_hint.clone(),
                            voiceprint: seg_vp.clone(),
                            voiceprint_model: seg_vp_model.to_string(),
                        });
                    }

                    let hint = utt.speaker_hint.as_deref().or(visual_speaker_hint.as_deref());
                    let (seg, participant) = rt.attribution.attribute_segment_with_model(
                        &self.storage,
                        AudioChannel::System,
                        start_ms,
                        end_ms,
                        &utt.text,
                        &seg_vp,
                        seg_vp_model,
                        hint,
                    )?;
                    let cluster_centroid = rt
                        .attribution
                        .cluster_centroid_with_model_for_label(&participant.speaker_label);
                    let (final_seg, is_update) = coalesce_or_commit(rt, seg);
                    drop(sessions);

                    self.storage.insert_transcript_segment(&final_seg)?;
                    if is_update {
                        self.events
                            .publish(BacktextEvent::TranscriptSegmentUpdated(final_seg));
                    } else {
                        self.events
                            .publish(BacktextEvent::TranscriptSegmentAdded(final_seg));
                    }
                    added += 1;
                    if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                        upsert_participant_vec(&mut detail.meeting.participants, participant.clone());
                        self.storage.save_meeting(&detail.meeting)?;
                        if let Some((ref cent, ref cent_model)) = cluster_centroid {
                            let _ = self.storage.save_meeting_participant_voiceprint_with_model(
                                meeting_id,
                                &participant.speaker_label,
                                cent,
                                cent_model,
                            );
                        }
                        self.events.publish(BacktextEvent::ParticipantUpdated {
                            meeting_id: meeting_id.to_string(),
                            participant,
                        });
                    }
                }
            }
        }

        // 2. Transcribe Microphone channel AFTER Layer 2 Dual-Channel Echo Gate & Layer 3 Post-STT Echo Dedup
        if let Some((mic_path, (sr, mic_samples, mic_spans))) = mic_loaded {
            if !mic_spans.is_empty() {
                let mut temp_clean_path: Option<PathBuf> = None;
                let (effective_wav_path, effective_samples, should_transcribe_mic) =
                    if let Some((_, (_, sys_samples, _))) = sys_loaded.as_ref() {
                        if !sys_samples.is_empty() {
                            let (cleaned, has_self_speech) =
                                suppress_speaker_echo_in_mic(&mic_samples, sys_samples, sr);
                            if !has_self_speech {
                                // Entire mic chunk was loudspeaker bleed -> skip STT completely (cuts heat & kills false "Ich"!)
                                (mic_path.clone(), cleaned, false)
                            } else {
                                let clean_p = mic_path.with_extension("clean.wav");
                                if write_wav_pcm16(&clean_p, sr, &cleaned).is_ok() {
                                    temp_clean_path = Some(clean_p.clone());
                                    (clean_p, cleaned, true)
                                } else {
                                    (mic_path.clone(), mic_samples, true)
                                }
                            }
                        } else {
                            (mic_path.clone(), mic_samples, true)
                        }
                    } else {
                        (mic_path.clone(), mic_samples, true)
                    };

                if should_transcribe_mic {
                    let (chunk_vp, chunk_vp_model) =
                        extract_best_voiceprint_256(&effective_samples, sr, false);
                    let mic_prompt = build_rolling_stt_prompt(&vocab_prompt, &mic_tail_snapshot);
                    let utterances = transcribe_wav_file(
                        self.ai.http_client(),
                        &effective_wav_path,
                        &mic_prompt,
                        &profile_lang,
                        &ai_settings,
                        self.storage.secrets(),
                    )
                    .await;
                    if let Some(p) = temp_clean_path {
                        let _ = std::fs::remove_file(p);
                    }
                    let utterances = utterances?;

                    let chunk_dur_ms =
                        ((effective_samples.len() as u64).saturating_mul(1000)) / (sr.max(1) as u64);
                    let chunk_base_ms = {
                        let mut sessions = self.live_sessions.lock();
                        let rt = sessions
                            .entry(meeting_id.to_string())
                            .or_insert_with(|| {
                                LiveMeetingRuntime::new(
                                    meeting_id,
                                    &profile.display_name,
                                    vec![],
                                    Utc::now(),
                                )
                            });
                        let wall_ms = (Utc::now() - rt.started_at).num_milliseconds().max(0) as u64;
                        rt.session_offset_ms
                            .saturating_add(wall_ms.saturating_sub(chunk_dur_ms))
                            .max(rt.elapsed_ms.saturating_sub(1500))
                            .max(rt.session_offset_ms)
                    };

                    for utt in utterances {
                        // Layer 3: Drop residual loudspeaker bleed duplicated from System Audio (current or previous chunk)
                        if is_echo_duplicate_of_system(&utt.text, &system_utterance_texts) {
                            continue;
                        }
                        let (seg_vp, seg_vp_model) = extract_best_voiceprint_for_window(
                            &effective_samples,
                            sr,
                            utt.start_ms,
                            utt.end_ms,
                            false,
                        )
                        .unwrap_or_else(|| (chunk_vp.clone(), chunk_vp_model));

                        let mut sessions = self.live_sessions.lock();
                        let rt = sessions
                            .entry(meeting_id.to_string())
                            .or_insert_with(|| {
                                LiveMeetingRuntime::new(
                                    meeting_id,
                                    &profile.display_name,
                                    vec![],
                                    Utc::now(),
                                )
                            });
                        append_rolling_tail(&mut rt.last_mic_tail, &utt.text);

                        let start_ms = chunk_base_ms + utt.start_ms;
                        let end_ms = chunk_base_ms + utt.end_ms.max(utt.start_ms + 800);
                        rt.elapsed_ms = rt.elapsed_ms.max(end_ms);

                        let hint = utt.speaker_hint.as_deref().or(visual_speaker_hint.as_deref());
                        let (seg, participant) = rt.attribution.attribute_segment_with_model(
                            &self.storage,
                            AudioChannel::Microphone,
                            start_ms,
                            end_ms,
                            &utt.text,
                            &seg_vp,
                            seg_vp_model,
                            hint,
                        )?;
                        let (final_seg, is_update) = coalesce_or_commit(rt, seg);
                        drop(sessions);

                        self.storage.insert_transcript_segment(&final_seg)?;
                        if is_update {
                            self.events
                                .publish(BacktextEvent::TranscriptSegmentUpdated(final_seg));
                        } else {
                            self.events
                                .publish(BacktextEvent::TranscriptSegmentAdded(final_seg));
                        }
                        added += 1;
                        if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                            upsert_participant_vec(
                                &mut detail.meeting.participants,
                                participant.clone(),
                            );
                            self.storage.save_meeting(&detail.meeting)?;
                            self.events.publish(BacktextEvent::ParticipantUpdated {
                                meeting_id: meeting_id.to_string(),
                                participant,
                            });
                        }
                    }
                } else if let Some(p) = temp_clean_path {
                    let _ = std::fs::remove_file(p);
                }
            }
        }

        Ok(added)
    }

    /// Records a single dual-channel audio turn (Mic + ScreenCaptureKit System Audio),
    /// extracts 256-dim acoustic MFCC/pitch voiceprints, runs configured STT,
    /// and attributes speakers into the live meeting transcript.
    pub async fn capture_real_dual_audio_turn(
        &self,
        meeting_id: &str,
        duration_secs: u64,
    ) -> Result<MeetingDetail> {
        let chunk_dir = std::env::temp_dir().join(format!(
            "backtext_chunk_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let capture = self
            .sensors
            .record_dual_audio_chunk(&chunk_dir.display().to_string(), duration_secs.clamp(3, 15))
            .await?;

        let _ = self
            .process_recorded_audio_pair(meeting_id, capture.mic_wav_path, capture.system_wav_path)
            .await;

        let _ = std::fs::remove_dir_all(&chunk_dir);
        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))
    }

    /// Starts continuous Voice Typing dictation (either system-wide paste or in-app chat mic)
    /// and streams live transcription previews to the Design B Floating Caption Card.
    pub async fn start_dictation(&self, mode: &str) -> Result<bool> {
        let mode_clean = if mode == "chat" { "chat" } else { "system" }.to_string();

        // Start microphone capture FIRST so the audio tap is live in tens of milliseconds
        // without blocking on slow active-window AX/AppleScript inspection.
        let wav_path = std::env::temp_dir().join(format!(
            "backtext_dictation_{}.wav",
            uuid::Uuid::new_v4().simple()
        ));
        let mut session = self
            .sensors
            .start_dictation_capture(&wav_path.display().to_string())
            .await?;

        let sensor_target_app = session
            .target_app()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let target_pid = if mode_clean == "system" {
            let own_pid = std::process::id() as i32;
            session.target_pid().filter(|&pid| pid > 0 && pid != own_pid)
        } else {
            None
        };
        let needs_async_app_lookup = mode_clean != "chat" && sensor_target_app.is_none();
        let target_app = if mode_clean == "chat" {
            "backtext Chat".to_string()
        } else {
            sensor_target_app.unwrap_or_else(|| "Aktive App".to_string())
        };

        let preview_rx_opt = session.take_preview_rx();
        {
            let mut guard = self.active_dictation.lock();
            if let Some(old) = guard.take() {
                if let Some(old_handle) = old.preview_handle {
                    old_handle.abort();
                }
            }
            *guard = Some(ActiveDictationState {
                mode: mode_clean.clone(),
                target_app: target_app.clone(),
                target_pid,
                session,
                preview_handle: None,
            });
            *self.dictation_started_at.lock() = Some(std::time::Instant::now());
        }

        // If the sensor didn't immediately report the frontmost app (non-macOS / fallback path),
        // resolve it asynchronously without delaying microphone start.
        if needs_async_app_lookup {
            let ctrl = self.clone();
            let mode_bg = mode_clean.clone();
            tokio::spawn(async move {
                if let Ok(win) = ctrl.sensors.observe_active_window().await {
                    let resolved = win.app_name.trim().to_string();
                    if !resolved.is_empty() {
                        let mut updated = false;
                        {
                            let mut guard = ctrl.active_dictation.lock();
                            if let Some(ref mut st) = *guard {
                                if st.target_app == "Aktive App" {
                                    st.target_app = resolved.clone();
                                    updated = true;
                                }
                            }
                        }
                        if updated {
                            ctrl.events.publish(BacktextEvent::VoiceTypingStateChanged {
                                active: true,
                                mode: mode_bg,
                                status: format!("Diktat · {resolved}"),
                                text: None,
                                target_app: Some(resolved),
                            });
                        }
                    }
                }
            });
        }

        if let Some(mut preview_rx) = preview_rx_opt {
            let ctrl = self.clone();
            let mode_bg = mode_clean.clone();
            let preview_handle = tokio::spawn(async move {
                let profile = ctrl.storage.get_user_profile().unwrap_or_default();
                let profile_lang = profile.preferred_output_language.as_code().to_string();
                let vocab = ctrl.storage.list_vocabulary().unwrap_or_default();
                let ai_settings = ctrl.storage.get_ai_settings().unwrap_or_default();
                let vocab_prompt = build_stt_vocabulary_prompt(&profile, &vocab, &[]);

                while let Some(mut ev) = preview_rx.recv().await {
                    // Always skip stale queued snapshots so live preview stays crisp and real-time
                    while let Ok(newer) = preview_rx.try_recv() {
                        ev = newer;
                    }
                    if ctrl.active_dictation.lock().is_none() {
                        break;
                    }

                    let maybe_text = match ev {
                        DictationPreviewEvent::SimulatedPartial { text, .. } => Some(text),
                        DictationPreviewEvent::AudioSnapshot { wav_path, .. } => {
                            let src = PathBuf::from(&wav_path);
                            let snap_copy = std::env::temp_dir().join(format!(
                                "backtext_dict_preview_{}.wav",
                                uuid::Uuid::new_v4().simple()
                            ));
                            if std::fs::copy(&src, &snap_copy).is_ok() {
                                let res = transcribe_wav_file(
                                    ctrl.ai.http_client(),
                                    &snap_copy,
                                    &vocab_prompt,
                                    &profile_lang,
                                    &ai_settings,
                                    ctrl.storage.secrets(),
                                )
                                .await;
                                let _ = std::fs::remove_file(&snap_copy);
                                match res {
                                    Ok(utts) => Some(
                                        utts.into_iter()
                                            .map(|u| u.text)
                                            .collect::<Vec<_>>()
                                            .join(" ")
                                            .trim()
                                            .to_string(),
                                    ),
                                    Err(err) => {
                                        tracing::debug!("Dictation live preview STT error: {err}");
                                        None
                                    }
                                }
                            } else {
                                None
                            }
                        }
                    };

                    let current_app = {
                        let guard = ctrl.active_dictation.lock();
                        match guard.as_ref() {
                            Some(st) => st.target_app.clone(),
                            None => break,
                        }
                    };
                    if let Some(live_text) = maybe_text {
                        if !live_text.is_empty() {
                            ctrl.events.publish(BacktextEvent::VoiceTypingStateChanged {
                                active: true,
                                mode: mode_bg.clone(),
                                status: format!("Diktat · {current_app}"),
                                text: Some(live_text),
                                target_app: Some(current_app),
                            });
                        }
                    }
                }
            });
            let mut guard = self.active_dictation.lock();
            if let Some(ref mut st) = *guard {
                st.preview_handle = Some(preview_handle);
            } else {
                preview_handle.abort();
            }
        }

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: true,
            mode: mode_clean,
            status: format!("Diktat · {target_app}"),
            text: None,
            target_app: Some(target_app),
        });
        Ok(true)
    }

    /// Cancels an active Voice Typing session without transcribing or pasting anything.
    pub async fn cancel_dictation(&self) -> Result<bool> {
        let taken = {
            *self.dictation_started_at.lock() = None;
            self.active_dictation.lock().take()
        };
        let Some(ActiveDictationState {
            mode,
            target_app,
            target_pid,
            session,
            preview_handle,
        }) = taken
        else {
            return Ok(false);
        };
        if let Some(handle) = preview_handle {
            handle.abort();
        }
        let capture = session.stop_and_finish().await;
        if let Some(wav_path) = capture.wav_path {
            let _ = std::fs::remove_file(wav_path);
        }
        if mode == "system" {
            if let Some(pid) = target_pid {
                let _ = self.sensors.restore_app_focus(pid).await;
            }
        }
        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode,
            status: "Abgebrochen".into(),
            text: None,
            target_app: Some(target_app),
        });
        Ok(true)
    }

    /// Stops active Voice Typing, transcribes + polishes with custom vocabulary,
    /// pastes at cursor when in `system` mode, and stores a `DictationEntry`.
    pub async fn stop_dictation(&self) -> Result<DictationEntry> {
        let taken = {
            *self.dictation_started_at.lock() = None;
            self.active_dictation.lock().take()
        };
        let Some(ActiveDictationState {
            mode,
            target_app,
            target_pid,
            session,
            preview_handle,
        }) = taken
        else {
            anyhow::bail!("Keine aktive Diktat-Aufnahme gefunden.");
        };
        if let Some(handle) = preview_handle {
            handle.abort();
        }

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode: mode.clone(),
            status: "Transkribiert & bereinigt…".into(),
            text: None,
            target_app: Some(target_app.clone()),
        });

        let capture = session.stop_and_finish().await;
        let profile = self.storage.get_user_profile()?;
        let vocab = self.storage.list_vocabulary()?;
        let ai_settings = self.storage.get_ai_settings()?;
        let vocab_prompt = build_stt_vocabulary_prompt(&profile, &vocab, &[]);

        let raw_text = if let Some(sim) = capture.simulated_text {
            sim
        } else if let Some(ref wav_path_str) = capture.wav_path {
            let wav_path = PathBuf::from(wav_path_str);
            let res = transcribe_wav_file(
                self.ai.http_client(),
                &wav_path,
                &vocab_prompt,
                profile.preferred_output_language.as_code(),
                &ai_settings,
                self.storage.secrets(),
            )
            .await;
            let _ = std::fs::remove_file(&wav_path);
            match res {
                Ok(utts) => utts
                    .into_iter()
                    .map(|u| u.text)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .trim()
                    .to_string(),
                Err(err) => {
                    self.events.publish(BacktextEvent::VoiceTypingStateChanged {
                        active: false,
                        mode,
                        status: format!("STT-Fehler: {err}"),
                        text: None,
                        target_app: Some(target_app),
                    });
                    anyhow::bail!("Voice Typing Transkription fehlgeschlagen: {err}");
                }
            }
        } else {
            let err_msg = capture
                .error
                .unwrap_or_else(|| "Keine Sprache im Mikrofon erkannt.".into());
            self.events.publish(BacktextEvent::VoiceTypingStateChanged {
                active: false,
                mode,
                status: err_msg.clone(),
                text: None,
                target_app: Some(target_app),
            });
            anyhow::bail!(err_msg);
        };

        let cleaned_text = if raw_text.trim().is_empty() {
            String::new()
        } else {
            self.ai
                .polish_dictation_text(&self.storage, &raw_text, &target_app)
                .await
                .unwrap_or_else(|_| raw_text.clone())
        };

        let pasted = if mode == "system" && !cleaned_text.is_empty() {
            // Guarantee the originally chosen target app holds keyboard focus before Cmd+V.
            // Fast-path no-op (<0.1ms) when the target app already stayed frontmost.
            if let Some(pid) = target_pid {
                if self.sensors.restore_app_focus(pid).await.unwrap_or(false) {
                    tokio::time::sleep(std::time::Duration::from_millis(85)).await;
                }
            }
            self.sensors
                .paste_text_at_cursor(&cleaned_text)
                .await
                .unwrap_or(false)
        } else {
            false
        };

        let entry = DictationEntry {
            id: format!("dict_{}", uuid::Uuid::new_v4().simple()),
            raw_text,
            cleaned_text: cleaned_text.clone(),
            target_app: target_app.clone(),
            duration_ms: capture.duration_ms,
            pasted,
            created_at: Utc::now(),
        };
        if !entry.cleaned_text.is_empty() {
            self.storage.insert_dictation_entry(&entry)?;
        }

        let status_label = if cleaned_text.is_empty() {
            "Keine Sprache erkannt".to_string()
        } else if pasted {
            format!("In {target_app} eingefügt")
        } else if mode == "system" {
            "Bedienungshilfen für Auto-Einfügen prüfen · Text im Diktat-Verlauf".to_string()
        } else {
            "Transkribiert".to_string()
        };

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode,
            status: status_label,
            text: Some(cleaned_text),
            target_app: Some(target_app),
        });

        Ok(entry)
    }

    pub async fn toggle_voice_typing(&self, mode: &str) -> Result<Value> {
        let is_active = self.active_dictation.lock().is_some();
        if is_active {
            let entry = self.stop_dictation().await?;
            let dictations = self.storage.list_dictation_history(25)?;
            Ok(serde_json::json!({
                "active": false,
                "entry": entry,
                "dictations": dictations
            }))
        } else {
            self.start_dictation(mode).await?;
            Ok(serde_json::json!({
                "active": true
            }))
        }
    }

    pub fn is_dictation_active(&self) -> bool {
        self.active_dictation.lock().is_some()
    }

    /// Starts Push-to-Talk dictation on key press (no-op if already recording).
    pub async fn start_voice_typing_hold(&self, mode: &str) -> Result<bool> {
        if self.is_dictation_active() {
            return Ok(false);
        }
        self.start_dictation(mode).await
    }

    /// Finishes Push-to-Talk dictation on key release (cancels silently if held < 160ms).
    pub async fn finish_voice_typing_hold(&self) -> Result<()> {
        if !self.is_dictation_active() {
            return Ok(());
        }
        let elapsed_ms = self
            .dictation_started_at
            .lock()
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(500);
        if elapsed_ms < 160 {
            let _ = self.cancel_dictation().await;
            return Ok(());
        }
        let _ = self.stop_dictation().await?;
        Ok(())
    }

    /// Feeds a realistic multi-modal simulation step (Mic Self, Voiceprint Recognition,
    /// Visual Active-Speaker Recognition, and Screen-Share OCR Slide).
    pub fn simulate_live_meeting_activity(&self, meeting_id: &str) -> Result<MeetingDetail> {
        let profile = self.storage.get_user_profile()?;
        let mut sessions = self.live_sessions.lock();
        let rt = sessions
            .entry(meeting_id.to_string())
            .or_insert_with(|| {
                LiveMeetingRuntime::new(
                    meeting_id,
                    &profile.display_name,
                    vec![("Clara Novak".into(), "clara.novak@velox-ai.com".into())],
                    Utc::now(),
                )
            });

        let step = rt.sim_step % 4;
        rt.sim_step += 1;
        let start_ms = rt.elapsed_ms + 2_000;
        let end_ms = start_ms + 14_000;
        rt.elapsed_ms = end_ms;

        let (channel, text, emb, visual_hint, maybe_slide) = match step {
            0 => (
                AudioChannel::Microphone,
                "Willkommen! Lass uns kurz auf die Live-Integration unseres MCP-Servers mit deinen Coding-Agenten schauen.",
                vec![0.0; EMBEDDING_DIM],
                None,
                None,
            ),
            1 => (
                AudioChannel::System,
                "Sehr gerne! Ich teile kurz meinen Bildschirm mit den Messwerten aus Cursor: Wenn get_live_context aktiv ist, sparen wir uns jedes manuelle Kopieren von Tickets und Meeting-Notizen.",
                embed_text_local_256("voiceprint::clara_novak_clear_mezzo_en_de_210hz"),
                None,
                Some((
                    0x91A2_F00D_77CC_1011_u64,
                    "Cursor + backtext MCP Workflow",
                    vec![
                        "Zero-Prompt Backstory: Agent liest aktive Episode & letztes Meeting automatisch".to_string(),
                        "Durchschnittliche Zeitersparnis pro Feature-Ticket: ~11 Minuten".to_string(),
                        "Datenschutz: API-Keys & 1Password wurden zu 100% lokal herausgefiltert".to_string(),
                    ],
                    Some("Clara Novak".to_string()),
                )),
            ),
            2 => (
                AudioChannel::System,
                "Und von meiner Seite aus dem Security-Team: Super, dass wir über das Audit-Log jederzeit sehen, welcher Client auf Transkripte zugreift. Ich schicke bis Freitag die Freigabe-Checkliste.",
                embed_text_local_256("voiceprint::jan_berger_new_security_lead_140hz"),
                Some("Jan Berger"),
                None,
            ),
            _ => (
                AudioChannel::Microphone,
                "Klasse, danke euch beiden! Ich übernehme bis morgen die erweiterte `/agent-handoff` Recipe-Vorlage und stelle das Update bereit.",
                vec![0.0; EMBEDDING_DIM],
                None,
                Some((
                    0x22EE_8811_00AA_55FF_u64,
                    "Vereinbarte Roadmap & Rollout",
                    vec![
                        "Luka: /agent-handoff Recipe mit Clipboard-Filter bis morgen ausrollen".to_string(),
                        "Jan Berger: Security-Freigabe-Checkliste bis Freitag senden".to_string(),
                        "Clara Novak: Multi-Meeting-Test über 10 Kunden-Calls starten".to_string(),
                    ],
                    Some("Clara Novak".to_string()),
                )),
            ),
        };

        if let Some((dhash, slide_title, ocr_lines, presenter)) = maybe_slide {
            let _ = rt.screenshare_dedup.should_capture_frame(dhash, start_ms);
            if rt
                .screenshare_dedup
                .should_capture_frame(dhash, start_ms + 1_800)
            {
                let frame = ScreenShareDeduplicator::build_screenshare_frame(
                    meeting_id,
                    start_ms + 1_800,
                    presenter,
                    dhash,
                    slide_title,
                    &ocr_lines,
                );
                self.storage.insert_screenshare_frame(&frame)?;
                self.events.publish(BacktextEvent::ScreenShareCaptured(frame));
            }
        }

        let (seg, participant) = rt.attribution.attribute_segment(
            &self.storage,
            channel,
            start_ms,
            end_ms,
            text,
            &emb,
            visual_hint,
        )?;
        if let Some(vh) = visual_hint {
            let (_, promoted_part) = rt.attribution.attribute_segment(
                &self.storage,
                channel,
                end_ms,
                end_ms + 100,
                text,
                &emb,
                Some(vh),
            )?;
            let mut seg_final = seg;
            seg_final.speaker_name = promoted_part.display_name.clone();
            seg_final.person_id = promoted_part.person_id.clone();
            self.storage.insert_transcript_segment(&seg_final)?;
            if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                upsert_participant_vec(&mut detail.meeting.participants, promoted_part);
                self.storage.save_meeting(&detail.meeting)?;
            }
        } else {
            self.storage.insert_transcript_segment(&seg)?;
            if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                upsert_participant_vec(&mut detail.meeting.participants, participant);
                self.storage.save_meeting(&detail.meeting)?;
            }
        }

        drop(sessions);
        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))
    }

    pub async fn stop_and_summarize_meeting(&self, meeting_id: &str) -> Result<MeetingDetail> {
        self.stop_and_summarize_meeting_internal(meeting_id, true)
            .await
    }

    pub async fn stop_and_summarize_meeting_internal(
        &self,
        meeting_id: &str,
        manual: bool,
    ) -> Result<MeetingDetail> {
        if manual {
            *self.pending_manual_stop.lock() = true;
        }
        // Stop continuous audio stream and wait for the final flushed chunk to finish transcribing
        if let Some(done_flag) = self.stop_recorder_for_meeting(meeting_id) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(3_800);
            while !done_flag.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            }
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        // Release warm local Metal STT servers immediately once live transcription ends
        stop_whisper_server().await;
        stop_crispasr_server().await;

        let finished_runtime = self.live_sessions.lock().remove(meeting_id);

        // Recording-wide neural speaker diarization (`speakrs` CoreML/CPU -> CMVN fallback)
        // BEFORE optional LLM transcript correction and AI summarization!
        if let Some(rt) = finished_runtime {
            if rt.raw_system_utterances.len() >= 2
                && rt.sys_pcm_full.len() >= (rt.sys_sample_rate as usize * 2)
            {
                let storage_clone = self.storage.clone();
                let rec_dir = self.meeting_recordings_dir(meeting_id);
                let mid = meeting_id.to_string();
                let _ = tokio::task::spawn_blocking(move || {
                    finalize_recording_wide_diarization(
                        &storage_clone,
                        &rec_dir,
                        &mid,
                        rt,
                        false,
                    )
                })
                .await;
                let tel = self.get_telemetry();
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
            }
        }

        if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
            detail.meeting.status = MeetingStatus::Completed;
            detail.meeting.ended_at = Some(Utc::now());
            self.storage.save_meeting(&detail.meeting)?;
        }

        *self.capture_status.lock() = CaptureStatus::Active;
        self.events
            .publish(BacktextEvent::CaptureStatusChanged(CaptureStatus::Active));

        // Optional provider-agnostic LLM Transcript Polish (uses the user's configured standard
        // LLM + custom glossary + participant names — zero audio upload, independent of OpenRouter).
        let ai_settings = self.storage.get_ai_settings().unwrap_or_default();
        if ai_settings.llm_transcript_polish {
            match self.ai.polish_meeting_transcript(&self.storage, meeting_id).await {
                Ok(updated) if updated > 0 => {
                    tracing::info!(
                        "LLM transcript polish refined {updated} segments for meeting {meeting_id}"
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("LLM transcript polish skipped for {meeting_id}: {e}");
                }
            }
        }

        let res = self.ai.enhance_meeting_summary(&self.storage, meeting_id).await?;
        self.events.publish(BacktextEvent::MeetingSummarized {
            meeting_id: meeting_id.to_string(),
            executive_summary: res.executive_summary,
            updated_title: Some(res.title),
        });

        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found after summary"))
    }

    pub fn delete_meeting(&self, meeting_id: &str) -> Result<bool> {
        self.stop_recorder_for_meeting(meeting_id);
        self.live_sessions.lock().remove(meeting_id);
        let was_active = matches!(
            &*self.capture_status.lock(),
            CaptureStatus::RecordingMeeting { meeting_id: active_id, .. } if active_id == meeting_id
        );
        if was_active {
            *self.capture_status.lock() = CaptureStatus::Active;
            self.events
                .publish(BacktextEvent::CaptureStatusChanged(CaptureStatus::Active));
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async {
                    stop_whisper_server().await;
                    stop_crispasr_server().await;
                });
            }
        }
        let rec_dir = self.meeting_recordings_dir(meeting_id);
        if rec_dir.exists() {
            std::thread::spawn(move || {
                let _ = std::fs::remove_dir_all(&rec_dir);
            });
        }
        self.storage.delete_meeting(meeting_id)
    }

    pub async fn enhance_meeting(&self, meeting_id: &str) -> Result<EnhancedMeetingResult> {
        let res = self.ai.enhance_meeting_summary(&self.storage, meeting_id).await?;
        self.events.publish(BacktextEvent::MeetingSummarized {
            meeting_id: meeting_id.to_string(),
            executive_summary: res.executive_summary.clone(),
            updated_title: Some(res.title.clone()),
        });
        Ok(res)
    }

    /// Synchronizes macOS EventKit calendars + configured external `.ics` feeds into scheduled meetings.
    pub async fn sync_calendars(&self) -> Result<usize> {
        let mut all_events = self
            .sensors
            .upcoming_calendar_events()
            .await
            .unwrap_or_default();

        let mut feeds = self.storage.list_calendar_feeds()?;
        for feed in feeds.iter_mut().filter(|f| f.enabled && !f.ics_url.is_empty()) {
            if let Ok(ics_events) = fetch_and_parse_ics_url(&feed.ics_url).await {
                all_events.extend(ics_events);
                feed.last_synced_at = Some(Utc::now());
            }
        }
        let _ = self.storage.save_calendar_feeds(&feeds);

        let mut imported = 0_usize;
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
            if self.storage.upsert_calendar_event_meeting(
                &ev.event_id,
                &ev.title,
                ev.starts_at,
                Some(ev.ends_at),
                app_label,
                &attendees,
            )? {
                imported += 1;
            }
        }
        let _ = self.storage.prune_expired_unrecorded_calendar_meetings(15);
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

    pub fn toggle_action_item(&self, meeting_id: &str, action_id: &str) -> Result<MeetingDetail> {
        let mut detail = self
            .storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))?;
        for item in &mut detail.meeting.action_items {
            if item.id == action_id {
                item.completed = !item.completed;
            }
        }
        self.storage.save_meeting(&detail.meeting)?;
        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))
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

    /// Dispatches a named command from either Tauri IPC or the HTTP JSON bridge.
    pub async fn dispatch_rpc(&self, cmd: &str, args: Value) -> Result<Value> {
        match cmd {
            "get_bootstrap" => Ok(serde_json::to_value(self.bootstrap().await?)?),
            "get_daemon_telemetry" => Ok(serde_json::to_value(self.get_telemetry())?),
            "check_permissions" => Ok(serde_json::to_value(self.sensors.check_permissions().await)?),
            "request_permission" => {
                let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("screen");
                Ok(serde_json::to_value(self.sensors.request_permission(kind).await?)?)
            }
            "open_permission_settings" => {
                let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("screen");
                self.sensors.open_permission_settings(kind).await?;
                Ok(serde_json::json!({ "ok": true }))
            }
            "clear_demo_data" => {
                let removed = self.storage.clear_demo_data()?;
                self.update_telemetry(|t| t.demo_data_present = false);
                Ok(serde_json::json!({ "removed": removed }))
            }
            "set_capture_pause" => {
                let minutes = args.get("minutes").and_then(|v| v.as_i64());
                let reason = args.get("reason").and_then(|v| v.as_str()).map(|s| s.to_string());
                Ok(serde_json::to_value(self.set_capture_pause(minutes, reason))?)
            }
            "get_meeting_detail" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.storage.get_meeting_detail(id)?)?)
            }
            "start_live_meeting" => {
                let existing = args
                    .get("existingMeetingId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let title = args.get("title").and_then(|v| v.as_str()).map(|s| s.to_string());
                let app = args
                    .get("detectedApp")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                Ok(serde_json::to_value(
                    self.start_live_meeting(existing, title, app)?,
                )?)
            }
            "simulate_live_meeting_activity" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.simulate_live_meeting_activity(id)?)?)
            }
            "capture_real_dual_audio_turn" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let secs = args.get("durationSecs").and_then(|v| v.as_u64()).unwrap_or(6);
                Ok(serde_json::to_value(
                    self.capture_real_dual_audio_turn(id, secs).await?,
                )?)
            }
            "stop_and_summarize_meeting" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.stop_and_summarize_meeting(id).await?)?)
            }
            "update_meeting_notes" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let notes = args.get("rawNotes").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.update_meeting_user_notes(id, notes)?;
                Ok(serde_json::json!({ "ok": true }))
            }
            "update_meeting_enhanced_notes" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let md = args
                    .get("enhancedMarkdown")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail = self.storage.update_meeting_enhanced_markdown(id, md)?;
                self.events.publish(BacktextEvent::MeetingNotesUpdated {
                    meeting_id: id.to_string(),
                    enhanced_markdown: md.to_string(),
                });
                Ok(serde_json::to_value(detail)?)
            }
            "restore_meeting_note_revision" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let rev_id = args
                    .get("revisionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail = self.storage.restore_meeting_note_revision(id, rev_id)?;
                if let Some(ref d) = detail {
                    self.events.publish(BacktextEvent::MeetingNotesUpdated {
                        meeting_id: id.to_string(),
                        enhanced_markdown: d.meeting.enhanced_markdown.clone(),
                    });
                }
                Ok(serde_json::to_value(detail)?)
            }
            "set_meeting_template" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let template_id = args
                    .get("templateId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("general");
                let regenerate = args
                    .get("regenerate")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                self.storage.update_meeting_template_id(id, template_id)?;
                if regenerate {
                    let res = self.enhance_meeting(id).await?;
                    self.events.publish(BacktextEvent::MeetingNotesUpdated {
                        meeting_id: id.to_string(),
                        enhanced_markdown: res.enhanced_markdown,
                    });
                }
                let detail = self.storage.get_meeting_detail(id)?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "rewrite_meeting_notes" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let instruction = args
                    .get("instruction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Strukturiere die Notizen prägnanter.");
                let _ = self
                    .ai
                    .rewrite_meeting_notes(&self.storage, Some(&self.events), id, instruction)
                    .await?;
                Ok(serde_json::to_value(self.storage.get_meeting_detail(id)?)?)
            }
            "save_meeting_template" => {
                let tpl_val = args.get("template").cloned().unwrap_or_default();
                let id = tpl_val
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("tpl_{}", uuid::Uuid::new_v4().simple()));
                let name_de = tpl_val
                    .get("name_de")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name_de.is_empty() {
                    anyhow::bail!("Template-Name darf nicht leer sein.");
                }
                let name_en = tpl_val
                    .get("name_en")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&name_de)
                    .to_string();
                let description_de = tpl_val
                    .get("description_de")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let description_en = tpl_val
                    .get("description_en")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&description_de)
                    .to_string();
                let icon_key = tpl_val
                    .get("icon_key")
                    .and_then(|v| v.as_str())
                    .unwrap_or("sparkles")
                    .to_string();
                let sections_prompt = tpl_val
                    .get("sections_prompt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("### Zusammenfassung\n### Entscheidungen\n### Action Items")
                    .trim()
                    .to_string();
                let existing = self.storage.get_meeting_template(&id)?;
                let tpl = MeetingTemplate {
                    id,
                    name_de,
                    name_en,
                    description_de,
                    description_en,
                    icon_key,
                    sections_prompt,
                    is_builtin: existing.as_ref().map(|t| t.is_builtin).unwrap_or(false),
                    created_at: existing.map(|t| t.created_at).unwrap_or_else(Utc::now),
                };
                self.storage.upsert_meeting_template(&tpl)?;
                Ok(serde_json::to_value(self.storage.list_meeting_templates()?)?)
            }
            "delete_meeting_template" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_meeting_template(id)?;
                Ok(serde_json::to_value(self.storage.list_meeting_templates()?)?)
            }
            "reset_meeting_template" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.reset_meeting_template(id)?;
                Ok(serde_json::to_value(self.storage.list_meeting_templates()?)?)
            }
            "save_meeting_folder" => {
                let fld_val = args.get("folder").cloned().unwrap_or_default();
                let id = fld_val
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("fld_{}", uuid::Uuid::new_v4().simple()));
                let name = fld_val
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name.is_empty() {
                    anyhow::bail!("Ordnername darf nicht leer sein.");
                }
                let color = fld_val
                    .get("color")
                    .and_then(|v| v.as_str())
                    .unwrap_or("#B85838")
                    .to_string();
                let description = fld_val
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let existing = self
                    .storage
                    .list_meeting_folders()?
                    .into_iter()
                    .find(|f| f.id == id);
                let auto_series_keys = fld_val
                    .get("auto_series_keys")
                    .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
                    .or_else(|| existing.as_ref().map(|f| f.auto_series_keys.clone()))
                    .unwrap_or_default();
                let folder = MeetingFolder {
                    id,
                    name,
                    color,
                    description,
                    auto_series_keys,
                    created_at: existing.map(|f| f.created_at).unwrap_or_else(Utc::now),
                    meeting_count: 0,
                };
                self.storage.upsert_meeting_folder(&folder)?;
                Ok(serde_json::to_value(self.storage.list_meeting_folders()?)?)
            }
            "delete_meeting_folder" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_meeting_folder(id)?;
                Ok(serde_json::json!({
                    "folders": self.storage.list_meeting_folders()?,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "set_meeting_folders" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let folder_ids: Vec<String> = args
                    .get("folderIds")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                self.storage.set_meeting_folders(mid, &folder_ids)?;
                Ok(serde_json::json!({
                    "detail": self.storage.get_meeting_detail(mid)?,
                    "folders": self.storage.list_meeting_folders()?,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "add_meetings_to_folder" => {
                let meeting_ids: Vec<String> = args
                    .get("meetingIds")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let folder_id = args.get("folderId").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.add_meetings_to_folder(&meeting_ids, folder_id)?;
                Ok(serde_json::json!({
                    "folders": self.storage.list_meeting_folders()?,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "add_series_auto_folder" => {
                let folder_id = args.get("folderId").and_then(|v| v.as_str()).unwrap_or("");
                let series_key = args.get("seriesKey").and_then(|v| v.as_str()).unwrap_or("");
                let folders = self.storage.add_series_auto_folder(folder_id, series_key)?;
                Ok(serde_json::json!({
                    "folders": folders,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "update_meeting_title" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.update_meeting_title(id, title)?;
                Ok(serde_json::to_value(self.storage.get_meeting_detail(id)?)?)
            }
            "delete_meeting" => {
                let id = args
                    .get("meetingId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let ctrl = self.clone();
                let (deleted, meetings) = tokio::task::spawn_blocking(move || {
                    let deleted = ctrl.delete_meeting(&id)?;
                    let meetings = ctrl.storage.list_meetings()?;
                    Ok::<_, anyhow::Error>((deleted, meetings))
                })
                .await
                .map_err(|e| anyhow::anyhow!("Meeting-Löschen fehlgeschlagen: {e}"))??;
                Ok(serde_json::json!({
                    "deleted": deleted,
                    "meetings": meetings
                }))
            }
            "enhance_meeting" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let res = self.enhance_meeting(id).await?;
                Ok(serde_json::to_value(res)?)
            }
            "toggle_action_item" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let aid = args.get("actionId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.toggle_action_item(mid, aid)?)?)
            }
            "assign_speaker" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let label = args.get("speakerLabel").and_then(|v| v.as_str()).unwrap_or("");
                let name = args.get("personName").and_then(|v| v.as_str()).unwrap_or("");
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let live_vp = {
                    let sessions = self.live_sessions.lock();
                    sessions
                        .get(mid)
                        .and_then(|rt| rt.attribution.cluster_centroid_with_model_for_label(label))
                };
                let mut person = self.storage.assign_speaker_identity_with_model(
                    mid,
                    label,
                    name,
                    email,
                    live_vp
                        .as_ref()
                        .map(|(vec, model)| (vec.as_slice(), model.as_str())),
                )?;
                if let Some(comp) = company {
                    if person.company.is_none() {
                        person.company = Some(comp.to_string());
                        let _ = self.storage.upsert_person(&person);
                    }
                }
                {
                    let mut sessions = self.live_sessions.lock();
                    if let Some(rt) = sessions.get_mut(mid) {
                        rt.attribution.mark_cluster_resolved(
                            label,
                            Some(person.id.clone()),
                            person.full_name.clone(),
                            person.email.clone(),
                        );
                    }
                }
                Ok(serde_json::to_value(self.storage.get_meeting_detail(mid)?)?)
            }
            "merge_meeting_speakers" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let source_label = args
                    .get("sourceSpeakerLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let target_label = args
                    .get("targetSpeakerLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail = self
                    .storage
                    .merge_meeting_speakers(mid, source_label, target_label)?;
                {
                    let mut sessions = self.live_sessions.lock();
                    if let Some(rt) = sessions.get_mut(mid) {
                        rt.attribution.merge_clusters(source_label, target_label);
                    }
                }
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "undo_speaker_merge" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let merge_id = args.get("mergeId").and_then(|v| v.as_str()).unwrap_or("");
                let detail = self.storage.undo_speaker_merge(mid, merge_id)?;
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "reassign_transcript_segments_speaker" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let segment_ids: Vec<String> = args
                    .get("segmentIds")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let person_name = args
                    .get("personName")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let target_speaker_label = args
                    .get("targetSpeakerLabel")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let detail = self.storage.reassign_transcript_segments_speaker(
                    mid,
                    &segment_ids,
                    person_name,
                    email,
                    company,
                    target_speaker_label,
                )?;
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "capture_meeting_screenshare" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let preferred_app = args
                    .get("preferredApp")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let captured = self
                    .capture_live_screenshare_if_changed(mid, preferred_app, true)
                    .await?;
                let detail = self.storage.get_meeting_detail(mid)?;
                Ok(serde_json::json!({
                    "captured": captured,
                    "detail": detail
                }))
            }
            "add_meeting_participant" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let name = args
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let person_id = args
                    .get("personId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let detail = self
                    .storage
                    .add_meeting_participant(mid, name, email, company, person_id)?;
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "remove_meeting_participant" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let label = args
                    .get("speakerLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail = self.storage.remove_meeting_participant(mid, label)?;
                Ok(serde_json::to_value(detail)?)
            }
            "upsert_person" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("per_{}", uuid::Uuid::new_v4().simple()));
                let full_name = args
                    .get("fullName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if full_name.is_empty() {
                    anyhow::bail!("Name darf nicht leer sein.");
                }
                let existing = self
                    .storage
                    .list_persons()?
                    .into_iter()
                    .find(|p| p.id == id);
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let role_notes = args
                    .get("roleNotes")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let person = Person {
                    id,
                    full_name,
                    email,
                    company,
                    role_notes,
                    voiceprint_samples: existing.as_ref().map(|p| p.voiceprint_samples).unwrap_or(0),
                    voiceprint_confidence: existing
                        .as_ref()
                        .map(|p| p.voiceprint_confidence)
                        .unwrap_or(0.0),
                    voiceprint_model: existing
                        .as_ref()
                        .map(|p| p.voiceprint_model.clone())
                        .unwrap_or_else(default_voiceprint_model),
                    meeting_count: existing.as_ref().map(|p| p.meeting_count).unwrap_or(0),
                    open_commitments: existing
                        .as_ref()
                        .map(|p| p.open_commitments.clone())
                        .unwrap_or_default(),
                    last_seen_at: existing
                        .as_ref()
                        .and_then(|p| p.last_seen_at)
                        .or_else(|| Some(Utc::now())),
                };
                self.storage.upsert_person(&person)?;
                Ok(serde_json::to_value(self.storage.list_persons()?)?)
            }
            "reset_person_voiceprint" => {
                let pid = args.get("personId").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.reset_person_voiceprint(pid)?;
                Ok(serde_json::to_value(self.storage.list_persons()?)?)
            }
            "delete_person" => {
                let pid = args.get("personId").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_person(pid)?;
                Ok(serde_json::to_value(self.storage.list_persons()?)?)
            }
            "run_chat_or_recipe" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
                let input = args.get("input").and_then(|v| v.as_str()).unwrap_or("");
                let slug = args.get("recipeSlug").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
                let thread_id = args.get("threadId").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
                let scope: Option<ChatScope> = args
                    .get("scope")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                let reply = self
                    .ai
                    .run_chat_or_recipe_with_thread_streaming(
                        &self.storage,
                        Some(&self.events),
                        mid,
                        input,
                        slug,
                        scope,
                        thread_id,
                    )
                    .await?;
                Ok(serde_json::to_value(reply)?)
            }
            "toggle_voice_typing" => {
                let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("system");
                self.toggle_voice_typing(mode).await
            }
            "cancel_dictation" => Ok(serde_json::json!({
                "cancelled": self.cancel_dictation().await?
            })),
            "get_ai_settings" => Ok(serde_json::to_value(self.storage.get_ai_settings()?)?),
            "get_chat_messages" => {
                let thread_id = args
                    .get("threadId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("global:workspace");
                Ok(serde_json::to_value(
                    self.storage.list_chat_messages(thread_id)?,
                )?)
            }
            "list_chat_threads" => {
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(24) as usize;
                Ok(serde_json::to_value(
                    self.storage.list_chat_threads(limit)?,
                )?)
            }
            "delete_chat_thread" => {
                let thread_id = args
                    .get("threadId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !thread_id.is_empty() {
                    self.storage.delete_chat_thread(thread_id)?;
                }
                Ok(serde_json::to_value(
                    self.storage.list_chat_threads(24)?,
                )?)
            }
            "save_recipe" => {
                let rec: Recipe = serde_json::from_value(args.get("recipe").cloned().unwrap_or_default())?;
                self.storage.upsert_recipe(&rec)?;
                Ok(serde_json::to_value(self.storage.list_recipes()?)?)
            }
            "delete_recipe" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_recipe(id)?;
                Ok(serde_json::to_value(self.storage.list_recipes()?)?)
            }
            "search_memory" => {
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let kind = args.get("sourceKind").and_then(|v| v.as_str());
                let proj = args.get("project").and_then(|v| v.as_str());
                Ok(serde_json::to_value(
                    self.storage.search_hybrid(q, 20, kind, proj, None)?,
                )?)
            }
            "capture_ambient_sample" => {
                let app = args.get("appName").and_then(|v| v.as_str()).unwrap_or("Arc Browser").to_string();
                let title = args.get("windowTitle").and_then(|v| v.as_str()).unwrap_or("Dokumentation").to_string();
                let url = args.get("browserUrl").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
                let text = args.get("visibleText").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let clip = args.get("clipboardText").and_then(|v| v.as_str()).map(|s| s.to_string());
                self.capture_ambient_sample(app, title, url, text, clip)
            }
            "preview_privacy_filter" => {
                let app = args.get("appName").and_then(|v| v.as_str()).unwrap_or("Cursor");
                let title = args.get("windowTitle").and_then(|v| v.as_str()).unwrap_or("Workspace");
                let url = args.get("browserUrl").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
                let raw = args.get("rawText").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(
                    self.preview_privacy_filter(app, title, url, raw)?,
                )?)
            }
            "purge_recent_context" => {
                let mins = args.get("minutes").and_then(|v| v.as_i64()).unwrap_or(15);
                let deleted = self.storage.purge_recent_context(mins)?;
                Ok(serde_json::json!({ "deleted": deleted }))
            }
            "save_user_profile" => {
                let prof: UserProfile =
                    serde_json::from_value(args.get("profile").cloned().unwrap_or_default())?;
                self.storage.save_user_profile(&prof)?;
                Ok(serde_json::to_value(self.storage.get_user_profile()?)?)
            }
            "enroll_self_voiceprint" => {
                let secs = args.get("durationSecs").and_then(|v| v.as_u64()).unwrap_or(5);
                Ok(serde_json::to_value(
                    self.calibrate_real_voiceprint(secs).await?,
                )?)
            }
            "get_neural_voiceprint_status" => {
                Ok(serde_json::to_value(neural_voiceprint_model_status())?)
            }
            "download_neural_voiceprint_models" => {
                let status = tokio::task::spawn_blocking(|| warm_neural_embedding_model(true))
                    .await
                    .map_err(|e| anyhow::anyhow!("Neural model download task panicked: {e}"))??;
                let tel = self.update_telemetry(|t| {
                    t.speakrs_detected = true;
                    t.neural_voiceprints_ready = status.installed;
                    t.neural_voiceprint_backend = status.backend.clone();
                });
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::to_value(status)?)
            }
            "set_api_key" => {
                let provider = args.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                let value = args.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
                let key_name = match provider {
                    "openai" => KEY_OPENAI,
                    "anthropic" => KEY_ANTHROPIC,
                    "gemini" => KEY_GEMINI,
                    "openrouter" => KEY_OPENROUTER,
                    "primalabs" => KEY_PRIMALABS,
                    "deepgram" => KEY_DEEPGRAM,
                    "groq" => KEY_GROQ,
                    _ => anyhow::bail!("Unknown API key provider: {provider}"),
                };
                self.storage.secrets().set_secret(key_name, value)?;
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "delete_api_key" => {
                let provider = args.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                let key_name = match provider {
                    "openai" => KEY_OPENAI,
                    "anthropic" => KEY_ANTHROPIC,
                    "gemini" => KEY_GEMINI,
                    "openrouter" => KEY_OPENROUTER,
                    "primalabs" => KEY_PRIMALABS,
                    "deepgram" => KEY_DEEPGRAM,
                    "groq" => KEY_GROQ,
                    _ => anyhow::bail!("Unknown API key provider: {provider}"),
                };
                self.storage.secrets().delete_secret(key_name)?;
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "test_provider_connection" => {
                let provider = args.get("provider").and_then(|v| v.as_str()).unwrap_or("ollama");
                let settings = self.storage.get_ai_settings()?;
                let res = test_provider_connection(
                    self.ai.http_client(),
                    provider,
                    &settings,
                    self.storage.secrets(),
                )
                .await;
                Ok(serde_json::to_value(res)?)
            }
            "list_provider_models" => {
                let provider = args
                    .get("provider")
                    .and_then(|v| v.as_str())
                    .unwrap_or("primalabs");
                let settings = self.storage.get_ai_settings()?;
                let models = list_provider_models(
                    self.ai.http_client(),
                    provider,
                    &settings,
                    self.storage.secrets(),
                )
                .await;
                Ok(serde_json::to_value(models)?)
            }
            "set_hover_shortcut" => {
                let shortcut = args
                    .get("shortcut")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Alt+Space")
                    .trim()
                    .to_string();
                let mut settings = self.storage.get_ai_settings()?;
                settings.hover_shortcut = shortcut.clone();
                self.storage.save_ai_settings(&settings)?;
                let display = format_shortcut_display(&shortcut);
                let tel = self.update_telemetry(|t| t.global_shortcut = display.clone());
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "shortcut": shortcut, "display": display }))
            }
            "set_voice_typing_shortcut" => {
                let shortcut = args
                    .get("shortcut")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Alt+Shift+D")
                    .trim()
                    .to_string();
                let mut settings = self.storage.get_ai_settings()?;
                settings.voice_typing_shortcut = shortcut.clone();
                self.storage.save_ai_settings(&settings)?;
                let display = format_shortcut_display(&shortcut);
                let tel = self.update_telemetry(|t| t.voice_typing_shortcut = display.clone());
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "shortcut": shortcut, "display": display }))
            }
            "set_voice_typing_trigger_mode" => {
                let raw_mode = args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("toggle");
                let mode = normalize_voice_typing_trigger_mode(raw_mode).to_string();
                let mut settings = self.storage.get_ai_settings()?;
                settings.voice_typing_trigger_mode = mode.clone();
                self.storage.save_ai_settings(&settings)?;
                let tel = self.update_telemetry(|t| t.voice_typing_trigger_mode = mode.clone());
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "mode": mode }))
            }
            "list_ollama_models" => {
                let settings = self.storage.get_ai_settings()?;
                let models = list_ollama_models(self.ai.http_client(), &settings.ollama_url).await;
                Ok(serde_json::to_value(models)?)
            }
            "list_whisper_models" => Ok(serde_json::to_value(list_whisper_models())?),
            "download_whisper_model" => {
                let model_id = args
                    .get("modelId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ggml-base");
                let info =
                    download_whisper_model(self.ai.http_client(), model_id, &self.events).await?;
                Ok(serde_json::to_value(info)?)
            }
            "list_nemotron_models" => Ok(serde_json::to_value(list_nemotron_models())?),
            "download_nemotron_model" => {
                let model_id = args
                    .get("modelId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("nemotron-3.5-asr-streaming-0.6b-f16");
                let info =
                    download_nemotron_model(self.ai.http_client(), model_id, &self.events).await?;
                Ok(serde_json::to_value(info)?)
            }
            "sync_calendars" => {
                let imported = self.sync_calendars().await?;
                Ok(serde_json::json!({
                    "imported": imported,
                    "meetings": self.storage.list_meetings()?,
                    "feeds": self.storage.list_calendar_feeds()?
                }))
            }
            "add_calendar_feed" => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("Mein Kalender");
                let ics_url = args.get("icsUrl").and_then(|v| v.as_str()).unwrap_or("").trim();
                if !ics_url.is_empty() {
                    let validated = backtext_platform::ics::validate_ics_url(ics_url)?;
                    let mut feeds = self.storage.list_calendar_feeds()?;
                    feeds.push(CalendarFeedConfig {
                        id: format!("calfeed_{}", uuid::Uuid::new_v4().simple()),
                        name: name.to_string(),
                        ics_url: validated.to_string(),
                        enabled: true,
                        last_synced_at: None,
                    });
                    self.storage.save_calendar_feeds(&feeds)?;
                }
                let _ = self.sync_calendars().await;
                Ok(serde_json::to_value(self.storage.list_calendar_feeds()?)?)
            }
            "delete_calendar_feed" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let mut feeds = self.storage.list_calendar_feeds()?;
                feeds.retain(|f| f.id != id);
                self.storage.save_calendar_feeds(&feeds)?;
                Ok(serde_json::to_value(feeds)?)
            }
            "check_for_updates" => Ok(serde_json::to_value(self.check_for_updates().await?)?),
            "install_update" => {
                let download_url = args
                    .get("downloadUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let asset_name = args.get("assetName").and_then(|v| v.as_str());
                let res = crate::updater::download_and_install_update(
                    self.ai.http_client(),
                    &self.events,
                    download_url,
                    asset_name,
                )
                .await?;
                Ok(res)
            }
            "setup_persistent_signing" => {
                let res = crate::updater::ensure_persistent_signing_cert_and_sign_current().await?;
                let ready = crate::updater::is_persistent_signing_ready();
                let tel = self.update_telemetry(|t| t.persistent_signing_ready = ready);
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel.clone()));
                Ok(serde_json::json!({
                    "result": res,
                    "telemetry": tel
                }))
            }
            "upsert_vocabulary" => {
                let term = args.get("term").and_then(|v| v.as_str()).unwrap_or("").trim();
                let hint = args.get("phoneticHint").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
                let cat = args.get("category").and_then(|v| v.as_str()).unwrap_or("Fachbegriff");
                let proj = args.get("projectTag").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
                if !term.is_empty() {
                    self.storage.upsert_vocabulary(&VocabularyEntry {
                        id: format!("voc_{}", uuid::Uuid::new_v4().simple()),
                        term: term.to_string(),
                        phonetic_hint: hint,
                        category: cat.to_string(),
                        project_tag: proj,
                        created_at: Utc::now(),
                    })?;
                }
                Ok(serde_json::to_value(self.storage.list_vocabulary()?)?)
            }
            "delete_vocabulary" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_vocabulary(id)?;
                Ok(serde_json::to_value(self.storage.list_vocabulary()?)?)
            }
            "toggle_learned_preference" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let active = args.get("isActive").and_then(|v| v.as_bool()).unwrap_or(true);
                self.storage.toggle_learned_preference(id, active)?;
                Ok(serde_json::to_value(
                    self.storage.list_learned_preferences()?,
                )?)
            }
            "add_learned_preference" => {
                let category = args
                    .get("category")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Arbeitsweise")
                    .trim();
                let fact_text = args
                    .get("factText")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if !fact_text.is_empty() {
                    self.storage.upsert_learned_preference(&LearnedPreference {
                        id: format!("lp_{}", uuid::Uuid::new_v4().simple()),
                        category: if category.is_empty() {
                            "Arbeitsweise".to_string()
                        } else {
                            category.to_string()
                        },
                        fact_text: fact_text.to_string(),
                        confidence: 1.0,
                        source_ref: Some("Manuell".to_string()),
                        is_active: true,
                        created_at: Utc::now(),
                    })?;
                }
                Ok(serde_json::to_value(
                    self.storage.list_learned_preferences()?,
                )?)
            }
            "delete_learned_preference" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_learned_preference(id)?;
                Ok(serde_json::to_value(
                    self.storage.list_learned_preferences()?,
                )?)
            }
            "prune_expired_calendar_meetings" => {
                let grace = args.get("graceMinutes").and_then(|v| v.as_i64()).unwrap_or(15);
                let pruned = self.storage.prune_expired_unrecorded_calendar_meetings(grace)?;
                Ok(serde_json::json!({
                    "pruned": pruned,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "toggle_privacy_rule" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let enabled = args.get("isEnabled").and_then(|v| v.as_bool()).unwrap_or(true);
                self.storage.toggle_privacy_rule(id, enabled)?;
                Ok(serde_json::to_value(self.storage.list_privacy_rules()?)?)
            }
            "upsert_privacy_rule" => {
                let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("app_bundle");
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
                let desc = args.get("description").and_then(|v| v.as_str()).unwrap_or("Benutzerdefinierte Regel");
                if !pattern.trim().is_empty() {
                    self.storage.upsert_privacy_rule(&PrivacyRule {
                        id: format!("priv_{}", uuid::Uuid::new_v4().simple()),
                        kind: kind.to_string(),
                        pattern: pattern.trim().to_string(),
                        description: desc.to_string(),
                        is_enabled: true,
                        is_builtin: false,
                    })?;
                }
                Ok(serde_json::to_value(self.storage.list_privacy_rules()?)?)
            }
            "delete_privacy_rule" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_privacy_rule(id)?;
                Ok(serde_json::to_value(self.storage.list_privacy_rules()?)?)
            }
            "get_privacy_shield_state" => Ok(serde_json::to_value(
                crate::privacy_shield::build_privacy_shield_state(&self.storage)?,
            )?),
            "save_privacy_shield_settings" => {
                let mut current = self.storage.get_privacy_shield_settings()?;
                if let Some(mode) = args.get("captureMode").and_then(|v| v.as_str()) {
                    current.capture_mode = if mode == "only_included" {
                        "only_included".to_string()
                    } else {
                        "all_except_excluded".to_string()
                    };
                }
                if let Some(scrub) = args.get("scrubSecretsEnabled").and_then(|v| v.as_bool()) {
                    current.scrub_secrets_enabled = scrub;
                }
                self.storage.save_privacy_shield_settings(&current)?;
                let shield = crate::privacy_shield::build_privacy_shield_state(&self.storage)?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "set_privacy_app_included" => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let bundle_id = args.get("bundleId").and_then(|v| v.as_str()).unwrap_or("");
                let included = args.get("included").and_then(|v| v.as_bool()).unwrap_or(true);
                let shield = crate::privacy_shield::set_privacy_app_included(
                    &self.storage,
                    name,
                    bundle_id,
                    included,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "set_privacy_website_included" => {
                let domain = args.get("domain").and_then(|v| v.as_str()).unwrap_or("");
                let included = args.get("included").and_then(|v| v.as_bool()).unwrap_or(true);
                let shield = crate::privacy_shield::set_privacy_website_included(
                    &self.storage,
                    domain,
                    included,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "add_privacy_app" => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let bundle_id = args.get("bundleId").and_then(|v| v.as_str());
                let included = args.get("included").and_then(|v| v.as_bool()).unwrap_or(false);
                let shield = crate::privacy_shield::add_privacy_app(
                    &self.storage,
                    name,
                    bundle_id,
                    included,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "add_privacy_website" => {
                let domain = args.get("domain").and_then(|v| v.as_str()).unwrap_or("");
                let included = args.get("included").and_then(|v| v.as_bool()).unwrap_or(false);
                let shield = crate::privacy_shield::add_privacy_website(
                    &self.storage,
                    domain,
                    included,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "remove_privacy_custom_item" => {
                let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("app");
                let rule_id = args.get("ruleId").and_then(|v| v.as_str());
                let identifier = args.get("identifier").and_then(|v| v.as_str()).unwrap_or("");
                let shield = crate::privacy_shield::remove_privacy_custom_item(
                    &self.storage,
                    kind,
                    rule_id,
                    identifier,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "import_granola_files" => {
                let files: Vec<GranolaImportFile> =
                    serde_json::from_value(args.get("files").cloned().unwrap_or(serde_json::json!([])))?;
                let target_folder_id = args
                    .get("targetFolderId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string());
                let storage = self.storage.clone();
                let events = self.events.clone();
                events.publish(BacktextEvent::GranolaImportProgress {
                    stage: "preparing".into(),
                    current_meeting: 0,
                    total_meetings: 0,
                    imported_meetings: 0,
                    skipped_duplicates: 0,
                    imported_segments: 0,
                    current_title: None,
                    progress_pct: 2,
                    message: format!("Analysiere {} Datei(en)…", files.len()),
                });
                let (result, meetings, folders, persons) = tokio::task::spawn_blocking(move || {
                    let result = storage.import_granola_files_with_progress(
                        &files,
                        target_folder_id.as_deref(),
                        |u| {
                            events.publish(BacktextEvent::GranolaImportProgress {
                                stage: u.stage,
                                current_meeting: u.current_meeting,
                                total_meetings: u.total_meetings,
                                imported_meetings: u.imported_meetings,
                                skipped_duplicates: u.skipped_duplicates,
                                imported_segments: u.imported_segments,
                                current_title: u.current_title,
                                progress_pct: u.progress_pct,
                                message: u.message,
                            });
                        },
                    )?;
                    let meetings = storage.list_meetings()?;
                    let folders = storage.list_meeting_folders()?;
                    let persons = storage.list_persons()?;
                    Ok::<_, anyhow::Error>((result, meetings, folders, persons))
                })
                .await
                .map_err(|e| anyhow::anyhow!("Granola-Import-Task fehlgeschlagen: {e}"))??;
                Ok(serde_json::json!({
                    "result": result,
                    "meetings": meetings,
                    "folders": folders,
                    "persons": persons
                }))
            }
            "import_local_granola_cache" => {
                let Some(cache_path) = detect_local_granola_cache_path() else {
                    anyhow::bail!(
                        "Kein lokaler Granola-Cache unter ~/Library/Application Support/Granola gefunden."
                    );
                };
                let target_folder_id = args
                    .get("targetFolderId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string());
                let storage = self.storage.clone();
                let events = self.events.clone();
                events.publish(BacktextEvent::GranolaImportProgress {
                    stage: "reading_cache".into(),
                    current_meeting: 0,
                    total_meetings: 0,
                    imported_meetings: 0,
                    skipped_duplicates: 0,
                    imported_segments: 0,
                    current_title: None,
                    progress_pct: 2,
                    message: "Lese lokalen Granola-Cache…".into(),
                });
                let (result, meetings, folders, persons) = tokio::task::spawn_blocking(move || {
                    let content = std::fs::read_to_string(&cache_path)?;
                    let file = GranolaImportFile {
                        name: cache_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("cache-v3.json")
                            .to_string(),
                        content_utf8: Some(content),
                        content_base64: None,
                    };
                    let result = storage.import_granola_files_with_progress(
                        &[file],
                        target_folder_id.as_deref(),
                        |u| {
                            events.publish(BacktextEvent::GranolaImportProgress {
                                stage: u.stage,
                                current_meeting: u.current_meeting,
                                total_meetings: u.total_meetings,
                                imported_meetings: u.imported_meetings,
                                skipped_duplicates: u.skipped_duplicates,
                                imported_segments: u.imported_segments,
                                current_title: u.current_title,
                                progress_pct: u.progress_pct,
                                message: u.message,
                            });
                        },
                    )?;
                    let meetings = storage.list_meetings()?;
                    let folders = storage.list_meeting_folders()?;
                    let persons = storage.list_persons()?;
                    Ok::<_, anyhow::Error>((result, meetings, folders, persons))
                })
                .await
                .map_err(|e| anyhow::anyhow!("Granola-Cache-Import fehlgeschlagen: {e}"))??;
                Ok(serde_json::json!({
                    "result": result,
                    "meetings": meetings,
                    "folders": folders,
                    "persons": persons
                }))
            }
            "save_mcp_policy" => {
                let pol: McpGovernancePolicy =
                    serde_json::from_value(args.get("policy").cloned().unwrap_or_default())?;
                self.storage.save_mcp_policy(&pol)?;
                Ok(serde_json::to_value(self.storage.get_mcp_policy()?)?)
            }
            "save_ai_settings" => {
                let prev = self.storage.get_ai_settings().ok();
                let mut settings: AiProviderSettings =
                    serde_json::from_value(args.get("settings").cloned().unwrap_or_default())?;
                if settings.stt_provider == "local_whisper" {
                    settings.stt_provider = "local_nemotron".to_string();
                }
                settings.voice_typing_trigger_mode =
                    normalize_voice_typing_trigger_mode(&settings.voice_typing_trigger_mode)
                        .to_string();
                self.storage.save_ai_settings(&settings)?;
                let mode_str = settings.voice_typing_trigger_mode.clone();
                self.update_telemetry(|t| t.voice_typing_trigger_mode = mode_str);
                stop_whisper_server().await;
                if settings.stt_provider != "local_nemotron"
                    || prev
                        .as_ref()
                        .map(|p| {
                            p.nemotron_model_id != settings.nemotron_model_id
                                || p.stt_language != settings.stt_language
                        })
                        .unwrap_or(false)
                {
                    stop_crispasr_server().await;
                }
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "set_voice_typing_polish" => {
                let mut settings = self.storage.get_ai_settings()?;
                if let Some(mode) = args.get("mode").and_then(|v| v.as_str()) {
                    let norm_mode = match mode.trim() {
                        "off" => "off",
                        "local_ollama" => "local_ollama",
                        _ => "router",
                    };
                    settings.voice_typing_polish_mode = norm_mode.to_string();
                    settings.voice_typing_ai_polish = norm_mode != "off";
                }
                if let Some(style) = args.get("style").and_then(|v| v.as_str()) {
                    let norm_style = match style.trim() {
                        "clean" => "clean",
                        "bullets" => "bullets",
                        "custom" => "custom",
                        _ => "minimal",
                    };
                    settings.voice_typing_polish_style = norm_style.to_string();
                    // Selecting an active style while polish was turned off automatically re-enables polish
                    if args.get("mode").is_none()
                        && (!settings.voice_typing_ai_polish
                            || settings.voice_typing_polish_mode == "off")
                    {
                        settings.voice_typing_ai_polish = true;
                        settings.voice_typing_polish_mode = "router".to_string();
                    }
                }
                self.storage.save_ai_settings(&settings)?;
                let active_target_pid = {
                    let guard = self.active_dictation.lock();
                    guard.as_ref().and_then(|st| {
                        if st.mode == "system" {
                            st.target_pid
                        } else {
                            None
                        }
                    })
                };
                if let Some(pid) = active_target_pid {
                    let _ = self.sensors.restore_app_focus(pid).await;
                }
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "invoke_mcp_inspector" => {
                let tool_name = args
                    .get("toolName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("get_live_context");
                let tool_args = args
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let client = args
                    .get("clientName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("backtext-inspector");
                let result = self
                    .mcp
                    .execute_tool(tool_name, &tool_args, client, "inspector-http")?;
                let audits = self.storage.list_mcp_audit_logs(30)?;
                Ok(serde_json::json!({
                    "result": result,
                    "audit_logs": audits
                }))
            }
            _ => anyhow::bail!("Unknown RPC command: {cmd}"),
        }
    }
}

fn upsert_participant_vec(list: &mut Vec<MeetingParticipant>, next: MeetingParticipant) {
    if let Some(existing) = list
        .iter_mut()
        .find(|p| p.speaker_label == next.speaker_label)
    {
        let keep_existing_identity = matches!(
            existing.identification_source,
            IdentificationSource::Manual
                | IdentificationSource::Voiceprint
                | IdentificationSource::CalendarPrior
                | IdentificationSource::VisualActiveSpeaker
        ) && next.identification_source == IdentificationSource::UnidentifiedCluster;

        if keep_existing_identity {
            existing.talk_time_ms = existing.talk_time_ms.max(next.talk_time_ms);
            existing.confidence = existing.confidence.max(next.confidence);
        } else {
            let prev_talk = existing.talk_time_ms;
            *existing = next;
            existing.talk_time_ms = existing.talk_time_ms.max(prev_talk);
        }
    } else {
        list.push(next);
    }
}

fn tokenize_echo_words(text: &str) -> std::collections::HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| w.to_string())
        .collect()
}

/// Layer 3 Post-STT Echo Deduplicator: detects when a Microphone utterance in the same
/// chunk is a loudspeaker echo duplicate of a System Audio utterance (token overlap >= 0.55).
fn is_echo_duplicate_of_system(mic_text: &str, system_texts: &[String]) -> bool {
    if system_texts.is_empty() {
        return false;
    }
    let mic_tokens = tokenize_echo_words(mic_text);
    if mic_tokens.is_empty() {
        return false;
    }
    for sys_text in system_texts {
        let sys_tokens = tokenize_echo_words(sys_text);
        if sys_tokens.is_empty() {
            continue;
        }
        let overlap = mic_tokens.intersection(&sys_tokens).count();
        let min_len = mic_tokens.len().min(sys_tokens.len());
        let union_len = mic_tokens.union(&sys_tokens).count();
        let containment = overlap as f32 / min_len.max(1) as f32;
        let jaccard = overlap as f32 / union_len.max(1) as f32;
        if jaccard >= 0.55 || (min_len >= 2 && containment >= 0.70) {
            return true;
        }
    }
    false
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

/// Rebuilds [`RawSystemUtterance`] entries from post-recording OpenRouter Nemotron 3.5 Transcribe
/// output, re-extracting neural/DSP voiceprint windows over the continuous PCM buffer and carrying
/// forward overlapping visual active-speaker hints from live capture.
#[cfg(test)]
fn rebuild_raw_system_utterances_from_post_stt(
    sys_pcm: &[f32],
    sample_rate: u32,
    session_offset_ms: u64,
    prior_raw: &[RawSystemUtterance],
    refined: Vec<TranscribedUtterance>,
) -> Vec<RawSystemUtterance> {
    let mut out = Vec::with_capacity(refined.len());
    for utt in refined {
        let text = utt.text.trim();
        if text.is_empty() {
            continue;
        }
        let audio_start = utt.start_ms;
        let audio_end = utt.end_ms.max(audio_start + 350);
        let (vp, vp_model) =
            extract_best_voiceprint_for_window(sys_pcm, sample_rate, audio_start, audio_end, false)
                .unwrap_or_else(|| (Vec::new(), VOICEPRINT_MODEL_DSP));

        // Carry forward visual active-speaker hint from whichever live utterance overlapped most
        let visual_hint = prior_raw
            .iter()
            .filter_map(|p| {
                let hint = p.visual_hint.as_ref()?;
                let ov_start = audio_start.max(p.audio_start_ms);
                let ov_end = audio_end.min(p.audio_end_ms);
                if ov_end > ov_start {
                    Some((ov_end - ov_start, hint.clone()))
                } else {
                    None
                }
            })
            .max_by_key(|(ov, _)| *ov)
            .map(|(_, h)| h);

        out.push(RawSystemUtterance {
            audio_start_ms: audio_start,
            audio_end_ms: audio_end,
            wall_start_ms: session_offset_ms.saturating_add(audio_start),
            wall_end_ms: session_offset_ms.saturating_add(audio_end),
            text: text.to_string(),
            confidence: utt.confidence,
            visual_hint,
            voiceprint: vp,
            voiceprint_model: vp_model.to_string(),
        });
    }
    out
}

fn finalize_recording_wide_diarization(
    storage: &StorageEngine,
    rec_dir: &std::path::Path,
    meeting_id: &str,
    rt: LiveMeetingRuntime,
    force_rewrite: bool,
) -> Result<usize> {
    let min_utts = if force_rewrite { 1 } else { 2 };
    if rt.raw_system_utterances.len() < min_utts || rt.sys_pcm_full.is_empty() {
        return Ok(0);
    }

    let windows: Vec<DiarizationWindow> = rt
        .raw_system_utterances
        .iter()
        .map(|u| DiarizationWindow {
            audio_start_ms: u.audio_start_ms,
            audio_end_ms: u.audio_end_ms,
        })
        .collect();

    // 1. Primary: Native in-process `speakrs` v0.8.1 (CoreML on macOS, native Rust CPU elsewhere)
    //    Produces BOTH exact speaker turns AND genuine 256-dim WeSpeaker ResNet34 neural centroids!
    let mut used_neural = false;
    let mut neural_centroids: HashMap<usize, Vec<f32>> = HashMap::new();
    let mut neural_assignments: Option<Vec<usize>> = None;

    if let Ok(diar_out) =
        run_inprocess_neural_diarization(&rt.sys_pcm_full, rt.sys_sample_rate, !cfg!(test))
    {
        if !diar_out.turns.is_empty() {
            let (assigned, ordered_raw_ids) =
                assign_windows_to_turns_with_ids(&windows, &diar_out.turns);
            for (spk_idx, raw_id) in ordered_raw_ids.iter().enumerate() {
                if let Some(cent) = diar_out.centroids.get(raw_id) {
                    neural_centroids.insert(spk_idx, cent.clone());
                }
            }
            used_neural = true;
            neural_assignments = Some(assigned);
        }
    }

    // 2. Secondary: external `speakrs` CLI fallback if present and in-process was unavailable
    if neural_assignments.is_none() {
        let _ = std::fs::create_dir_all(rec_dir);
        let full_wav = rec_dir.join("system_full.wav");
        if write_wav_pcm16(&full_wav, rt.sys_sample_rate, &rt.sys_pcm_full).is_ok() {
            let res = run_speakrs_diarization(&full_wav);
            // Privacy: remove full temporary audio immediately after diarization completes
            let _ = std::fs::remove_file(&full_wav);
            if let Ok(turns) = res {
                if !turns.is_empty() {
                    used_neural = true;
                    neural_assignments =
                        Some(assign_windows_to_turns_with_ids(&windows, &turns).0);
                }
            }
        }
    }

    let speaker_indices: Vec<usize> = if let Some(assigned) = neural_assignments {
        assigned
    } else {
        let max_speakers = if rt.calendar_attendees.len() == 1 {
            1usize
        } else {
            6usize
        };
        recluster_windows_session_normalized(
            &rt.sys_pcm_full,
            rt.sys_sample_rate,
            &windows,
            max_speakers,
        )
    };

    if speaker_indices.len() != rt.raw_system_utterances.len() {
        return Ok(0);
    }

    let num_speakers = speaker_indices.iter().copied().max().map(|m| m + 1).unwrap_or(1);
    let cal_emails: Vec<String> = rt
        .calendar_attendees
        .iter()
        .map(|(_, email)| email.clone())
        .collect();

    // Resolve each detected speaker cluster against known voiceprints, visual hints, or clean labels
    struct ResolvedSpeaker {
        label: String,
        display_name: String,
        person_id: Option<String>,
        email: Option<String>,
        is_self: bool,
        source: IdentificationSource,
        confidence: f32,
        talk_time_ms: u64,
        centroid: Option<(Vec<f32>, String)>,
    }

    let mut resolved: Vec<ResolvedSpeaker> = Vec::with_capacity(num_speakers);
    let mut used_person_ids: Vec<String> = Vec::new();
    let mut used_self = false;

    for spk_idx in 0..num_speakers {
        let mut neural_sum = vec![0.0f32; EMBEDDING_DIM];
        let mut neural_weight = 0.0f32;
        let mut dsp_sum = vec![0.0f32; EMBEDDING_DIM];
        let mut dsp_weight = 0.0f32;
        let mut visual_votes: HashMap<String, usize> = HashMap::new();
        let mut talk_ms = 0u64;

        for (utt, &assigned_idx) in rt.raw_system_utterances.iter().zip(speaker_indices.iter()) {
            if assigned_idx != spk_idx {
                continue;
            }
            let dur = utt.wall_end_ms.saturating_sub(utt.wall_start_ms).max(400);
            talk_ms += dur;
            if utt.voiceprint.len() == EMBEDDING_DIM {
                let norm_sq: f32 = utt.voiceprint.iter().map(|x| x * x).sum();
                if norm_sq > 0.05 {
                    let w = (dur as f32 / 1000.0).clamp(0.5, 10.0);
                    if normalize_voiceprint_model(&utt.voiceprint_model) == VOICEPRINT_MODEL_NEURAL
                    {
                        neural_weight += w;
                        for (c, &v) in neural_sum.iter_mut().zip(utt.voiceprint.iter()) {
                            *c += v * w;
                        }
                    } else {
                        dsp_weight += w;
                        for (c, &v) in dsp_sum.iter_mut().zip(utt.voiceprint.iter()) {
                            *c += v * w;
                        }
                    }
                }
            }
            if let Some(ref vh) = utt.visual_hint {
                let clean = vh.trim();
                if !clean.is_empty() && !clean.starts_with("DG_SPK_") && !clean.starts_with("SPK_") {
                    *visual_votes.entry(clean.to_string()).or_insert(0) += 1;
                }
            }
        }

        // Priority 1: Genuine WeSpeaker ResNet34 neural centroid directly from `speakrs` DiarizationResult!
        // Priority 2: Aggregated per-utterance WeSpeaker neural embeddings.
        // Priority 3: Aggregated per-utterance DSP embeddings (offline fallback).
        let best_centroid: Option<(Vec<f32>, &'static str)> =
            if let Some(mut nc) = neural_centroids.remove(&spk_idx) {
                l2_normalize(&mut nc);
                Some((nc, VOICEPRINT_MODEL_NEURAL))
            } else if neural_weight > 0.0 {
                l2_normalize(&mut neural_sum);
                Some((neural_sum, VOICEPRINT_MODEL_NEURAL))
            } else if dsp_weight > 0.0 {
                l2_normalize(&mut dsp_sum);
                Some((dsp_sum, VOICEPRINT_MODEL_DSP))
            } else {
                None
            };

        let mut spk = ResolvedSpeaker {
            label: format!("SPK_{}", spk_idx + 1),
            display_name: format!("Sprecher {}", spk_idx + 1),
            person_id: None,
            email: None,
            is_self: false,
            source: IdentificationSource::UnidentifiedCluster,
            confidence: if used_neural { 0.94 } else { 0.80 },
            talk_time_ms: talk_ms,
            centroid: best_centroid
                .as_ref()
                .map(|(v, m)| (v.clone(), (*m).to_string())),
        };

        // 1. Automatically match saved voiceprints strictly within matching model space
        if let Some((ref centroid, centroid_model)) = best_centroid {
            let is_neural = centroid_model == VOICEPRINT_MODEL_NEURAL;
            let person_thresh = if is_neural { 0.52 } else { 0.68 };
            let self_thresh = if is_neural { 0.56 } else { 0.73 };
            let reinforce_thresh = if is_neural { 0.68 } else { 0.80 };

            let person_hit = storage
                .match_voiceprint_for_model(
                    centroid,
                    centroid_model,
                    &cal_emails,
                    &used_person_ids,
                    person_thresh,
                )
                .ok()
                .flatten();
            let self_hit = if !used_self {
                storage
                    .match_self_voiceprint_for_model(centroid, centroid_model, self_thresh)
                    .ok()
                    .flatten()
            } else {
                None
            };

            match (person_hit, self_hit) {
                (Some((_person, p_sim)), Some((self_name, s_sim))) if s_sim > p_sim + 0.02 => {
                    used_self = true;
                    spk.label = "SELF".to_string();
                    spk.display_name = format!("{self_name} (Ich)");
                    spk.is_self = true;
                    spk.source = IdentificationSource::Voiceprint;
                    spk.confidence = s_sim;
                }
                (Some((person, p_sim)), _) => {
                    used_person_ids.push(person.id.clone());
                    // Slowly reinforce the known person's voiceprint within the exact same model space
                    if p_sim >= reinforce_thresh {
                        if let Ok(vps) = storage.list_person_voiceprints() {
                            if let Some((_, old_vp)) = vps.into_iter().find(|(p, _)| {
                                p.id == person.id
                                    && normalize_voiceprint_model(&p.voiceprint_model)
                                        == centroid_model
                            }) {
                                let updated = update_voiceprint_centroid(
                                    &old_vp,
                                    person.voiceprint_samples.max(1),
                                    centroid,
                                );
                                let _ = storage.save_person_voiceprint_with_model(
                                    &person.id,
                                    &updated,
                                    centroid_model,
                                    person.voiceprint_samples + 1,
                                    p_sim.max(person.voiceprint_confidence),
                                );
                            }
                        }
                    }
                    spk.label = format!("VP_{}", person.id);
                    spk.display_name = person.full_name;
                    spk.person_id = Some(person.id);
                    spk.email = person.email;
                    spk.source = IdentificationSource::Voiceprint;
                    spk.confidence = p_sim;
                }
                (None, Some((self_name, s_sim))) => {
                    used_self = true;
                    spk.label = "SELF".to_string();
                    spk.display_name = format!("{self_name} (Ich)");
                    spk.is_self = true;
                    spk.source = IdentificationSource::Voiceprint;
                    spk.confidence = s_sim;
                }
                (None, None) => {}
            }
        }

        // 2. Fall back to dominant visual active-speaker tile if available
        if spk.person_id.is_none() && !spk.is_self {
            if let Some((best_visual, &votes)) = visual_votes.iter().max_by_key(|(_, &v)| v) {
                if votes >= 2 {
                    spk.display_name = best_visual.clone();
                    spk.source = IdentificationSource::VisualActiveSpeaker;
                    spk.confidence = 0.88;
                }
            }
        }

        // 3. Solo 1:1 calendar prior if exactly 1 remote speaker & 1 calendar invitee
        if spk.person_id.is_none()
            && !spk.is_self
            && spk.source == IdentificationSource::UnidentifiedCluster
            && num_speakers == 1
            && rt.calendar_attendees.len() == 1
        {
            spk.display_name = rt.calendar_attendees[0].0.clone();
            spk.email = Some(rt.calendar_attendees[0].1.clone());
            spk.source = IdentificationSource::CalendarPrior;
            spk.confidence = 0.85;
        }

        resolved.push(spk);
    }

    // Re-coalesce consecutive utterances from the same final speaker without chopping mid-sentence
    let mut coalesced: Vec<TranscriptSegment> = Vec::new();
    for (utt, &spk_idx) in rt.raw_system_utterances.iter().zip(speaker_indices.iter()) {
        let spk = &resolved[spk_idx];
        let seg = TranscriptSegment {
            id: format!("seg_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: meeting_id.to_string(),
            speaker_label: spk.label.clone(),
            speaker_name: spk.display_name.clone(),
            person_id: spk.person_id.clone(),
            channel: AudioChannel::System,
            start_ms: utt.wall_start_ms,
            end_ms: utt.wall_end_ms,
            text: utt.text.clone(),
            confidence: utt.confidence,
        };
        if let Some(prev) = coalesced.last_mut() {
            let gap_ms = seg.start_ms.saturating_sub(prev.end_ms);
            let combined_chars = prev.text.chars().count() + seg.text.chars().count();
            let combined_span_ms = seg.end_ms.saturating_sub(prev.start_ms);
            let prev_ends_sentence = prev
                .text
                .trim_end()
                .ends_with(['.', '!', '?', '…']);
            let below_soft_cap = combined_chars <= 380 && combined_span_ms <= 26_000;
            let continue_mid_sentence =
                !prev_ends_sentence && combined_chars <= 820 && combined_span_ms <= 55_000;
            if prev.speaker_label == seg.speaker_label
                && gap_ms <= 6_500
                && (below_soft_cap || continue_mid_sentence)
            {
                prev.text = merge_utterance_text(&prev.text, &seg.text);
                prev.end_ms = prev.end_ms.max(seg.end_ms);
                continue;
            }
        }
        coalesced.push(seg);
    }

    let centroids_to_save: Vec<(String, Vec<f32>, String)> = resolved
        .iter()
        .filter_map(|s| {
            s.centroid
                .as_ref()
                .map(|(c, m)| (s.label.clone(), c.clone(), m.clone()))
        })
        .collect();

    let participants: Vec<MeetingParticipant> = resolved
        .into_iter()
        .map(|s| MeetingParticipant {
            speaker_label: s.label,
            display_name: s.display_name,
            person_id: s.person_id,
            email: s.email,
            is_self: s.is_self,
            identification_source: s.source,
            confidence: s.confidence,
            talk_time_ms: s.talk_time_ms,
        })
        .collect();

    storage.replace_system_transcript_segments_from(
        meeting_id,
        rt.session_offset_ms,
        &coalesced,
        &participants,
    )?;

    // Persist every speaker cluster's voiceprint centroid (with its model tag!) so renaming any
    // speaker after a single meeting immediately enrolls their genuine WeSpeaker neural voiceprint!
    for (label, cent, model) in centroids_to_save {
        let _ = storage.save_meeting_participant_voiceprint_with_model(
            meeting_id, &label, &cent, &model,
        );
    }

    Ok(num_speakers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_stt_echo_dedup_drops_speaker_bleed_but_keeps_distinct_self_speech() {
        let sys = vec![
            "Wir sollten das Release am Freitag ausliefern und die Tests abschließen.".to_string(),
        ];
        assert!(is_echo_duplicate_of_system(
            "Wir sollten das Release am Freitag ausliefern.",
            &sys
        ));
        assert!(!is_echo_duplicate_of_system(
            "Alles klar, ich übernehme das Deployment im Anschluss.",
            &sys
        ));
    }

    #[test]
    fn semver_comparison_handles_upgrades_and_equal_versions() {
        assert!(is_newer_semver("0.5.0", "0.6.0"));
        assert!(is_newer_semver("0.6.0", "0.6.1"));
        assert!(!is_newer_semver("0.6.0", "0.6.0"));
        assert!(!is_newer_semver("0.6.0", "0.5.0"));
    }

    #[test]
    fn recording_wide_diarization_splits_two_speaker_podcast_in_storage() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let meeting_id = "mtg_podcast_test";
        let now = Utc::now();
        let meeting = Meeting {
            id: meeting_id.into(),
            title: "Podcast Test".into(),
            calendar_event_id: None,
            detected_app: "Manuelle Aufnahme".into(),
            project_tag: None,
            started_at: now,
            ended_at: None,
            status: MeetingStatus::Live,
            template_id: "general".into(),
            prep_brief: None,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants: vec![MeetingParticipant {
                speaker_label: "SELF".into(),
                display_name: "Luka (Ich)".into(),
                person_id: None,
                email: None,
                is_self: true,
                identification_source: IdentificationSource::MicSelf,
                confidence: 1.0,
                talk_time_ms: 0,
            }],
            transcript_count: 0,
            screenshare_count: 0,
            duration_ms: None,
            folder_ids: vec![],
            series_key: None,
        };
        storage.save_meeting(&meeting).unwrap();

        // Synthesize 2 distinct male podcast voices sharing studio EQ
        let sr = 16_000u32;
        let synth = |f0: f32, f1: f32, f2: f32, seed: f32| -> Vec<f32> {
            let n = sr as usize * 3;
            (0..n)
                .map(|i| {
                    let t = i as f32 / sr as f32;
                    let mut v = 0.0f32;
                    for h in 1..=22 {
                        let freq = f0 * h as f32;
                        let g1 = (-((freq - f1) / 140.0).powi(2)).exp();
                        let g2 = 0.7 * (-((freq - f2) / 220.0).powi(2)).exp();
                        let eq = 0.8 * (-((freq - 300.0) / 180.0).powi(2)).exp();
                        v += ((0.1 + g1 + g2 + eq) / (h as f32).powf(0.45))
                            * (2.0 * std::f32::consts::PI * freq * t + seed * h as f32).sin();
                    }
                    (v * 0.09).clamp(-0.9, 0.9)
                })
                .collect()
        };

        let mut rt = LiveMeetingRuntime::new(meeting_id, "Luka", vec![], now);
        let turns = [
            ("Hallo, wie geht es dir, Holger?", 118.0, 520.0, 1320.0, 0.3),
            ("Einen wunderschönen guten Tag, lieber Thomas!", 146.0, 650.0, 1810.0, 1.4),
            ("Wir sprechen heute über die Märkte.", 120.0, 530.0, 1350.0, 2.5),
            ("Ja, da gab es eine spannende Entwicklung diese Woche.", 144.0, 635.0, 1770.0, 3.6),
        ];
        let mut cursor_ms = 0u64;
        for (txt, f0, f1, f2, seed) in turns {
            let pcm = synth(f0, f1, f2, seed);
            let dur_ms = (pcm.len() as u64 * 1000) / sr as u64;
            let vp = backtext_meeting::extract_acoustic_voiceprint_256(&pcm, sr);
            rt.sys_pcm_full.extend_from_slice(&pcm);
            rt.raw_system_utterances.push(RawSystemUtterance {
                audio_start_ms: cursor_ms,
                audio_end_ms: cursor_ms + dur_ms,
                wall_start_ms: cursor_ms,
                wall_end_ms: cursor_ms + dur_ms,
                text: txt.into(),
                confidence: 0.95,
                visual_hint: None,
                voiceprint: vp,
                voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
            });
            cursor_ms += dur_ms;
        }

        let tmp_dir = std::env::temp_dir().join(format!("bt_diar_test_{}", uuid::Uuid::new_v4().simple()));
        let speakers =
            finalize_recording_wide_diarization(&storage, &tmp_dir, meeting_id, rt, false).unwrap();
        let _ = std::fs::remove_dir_all(&tmp_dir);

        assert_eq!(speakers, 2, "Expected 2 distinct podcast speakers");
        let detail = storage.get_meeting_detail(meeting_id).unwrap().unwrap();
        assert_eq!(detail.transcript.len(), 4);
        assert_eq!(detail.transcript[0].speaker_label, "SPK_1");
        assert_eq!(detail.transcript[1].speaker_label, "SPK_2");
        assert_eq!(detail.transcript[2].speaker_label, "SPK_1");
        assert_eq!(detail.transcript[3].speaker_label, "SPK_2");
        assert!(detail.meeting.participants.iter().any(|p| p.speaker_label == "SPK_1"));
        assert!(detail.meeting.participants.iter().any(|p| p.speaker_label == "SPK_2"));
    }

    #[test]
    fn resuming_transcribed_meeting_appends_timestamps_and_preserves_prior_transcript() {
        let tmp_db = std::env::temp_dir().join(format!(
            "bt_resume_test_{}.db",
            uuid::Uuid::new_v4().simple()
        ));
        let ctrl = AppController::open_at(tmp_db.clone()).unwrap();

        let before = ctrl
            .storage
            .get_meeting_detail("mtg_arch_sync")
            .unwrap()
            .unwrap();
        let original_started_at = before.meeting.started_at;
        let original_count = before.transcript.len();
        let original_max_end = before.transcript.iter().map(|s| s.end_ms).max().unwrap();
        assert!(original_count >= 4 && original_max_end > 0);

        // Resume recording on the already-transcribed meeting
        let resumed = ctrl
            .start_live_meeting(Some("mtg_arch_sync".into()), None, None)
            .unwrap();
        assert_eq!(resumed.meeting.status, MeetingStatus::Live);
        assert_eq!(
            resumed.meeting.started_at, original_started_at,
            "Resuming must preserve original meeting start timestamp"
        );
        assert_eq!(resumed.transcript.len(), original_count);

        // Verify LiveMeetingRuntime anchored session_offset_ms strictly after prior transcript
        let offset_ms = {
            let sessions = ctrl.live_sessions.lock();
            let rt = sessions.get("mtg_arch_sync").unwrap();
            assert_eq!(rt.session_offset_ms, original_max_end + 1_500);
            assert_eq!(rt.elapsed_ms, original_max_end + 1_500);
            rt.session_offset_ms
        };

        // Simulate a newly recorded segment and post-recording diarization pass on ONLY the resumed part
        let sr = 16_000u32;
        let pcm = vec![0.15f32; sr as usize * 3];
        let vp = backtext_meeting::extract_acoustic_voiceprint_256(&pcm, sr);
        let mut rt = ctrl.live_sessions.lock().remove("mtg_arch_sync").unwrap();
        rt.sys_pcm_full.extend_from_slice(&pcm);
        rt.raw_system_utterances.push(RawSystemUtterance {
            audio_start_ms: 0,
            audio_end_ms: 3_000,
            wall_start_ms: offset_ms,
            wall_end_ms: offset_ms + 3_000,
            text: "Nachtrag nach kurzer Pause: wir verschieben den Rollout auf Montag.".into(),
            confidence: 0.96,
            visual_hint: None,
            voiceprint: vp.clone(),
            voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
        });
        rt.raw_system_utterances.push(RawSystemUtterance {
            audio_start_ms: 3_100,
            audio_end_ms: 6_100,
            wall_start_ms: offset_ms + 3_100,
            wall_end_ms: offset_ms + 6_100,
            text: "Einverstanden, das gibt uns noch einen Testtag Puffer.".into(),
            confidence: 0.96,
            visual_hint: None,
            voiceprint: vp,
            voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
        });

        let tmp_rec = std::env::temp_dir().join(format!(
            "bt_resume_rec_{}",
            uuid::Uuid::new_v4().simple()
        ));
        finalize_recording_wide_diarization(&ctrl.storage, &tmp_rec, "mtg_arch_sync", rt, false)
            .unwrap();
        let _ = std::fs::remove_dir_all(&tmp_rec);

        let after = ctrl
            .storage
            .get_meeting_detail("mtg_arch_sync")
            .unwrap()
            .unwrap();
        assert!(
            after.transcript.len() > original_count,
            "Resumed segments must be appended, not replace prior transcript (before={original_count}, after={})",
            after.transcript.len()
        );
        // First original segment must still be completely untouched
        assert_eq!(after.transcript[0].id, before.transcript[0].id);
        assert_eq!(after.transcript[0].text, before.transcript[0].text);
        // Appended segment must come chronologically after prior transcript
        let last = after.transcript.last().unwrap();
        assert!(last.start_ms >= offset_ms);
        assert!(last.text.contains("Nachtrag") || last.text.contains("Testtag Puffer"));
        // Verified speaker names from session 1 must NOT be downgraded to "Sprecher 1"
        let markus = after
            .meeting
            .participants
            .iter()
            .find(|p| p.speaker_label == "SPK_1")
            .unwrap();
        assert_eq!(markus.display_name, "Markus Klein");

        let _ = std::fs::remove_file(&tmp_db);
        let _ = std::fs::remove_file(tmp_db.with_extension("db-wal"));
        let _ = std::fs::remove_file(tmp_db.with_extension("db-shm"));
    }

    #[test]
    fn post_recording_nemotron_rebuild_preserves_visual_hints_and_commits_refined_text() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let meeting_id = "mtg_nemotron_post_test";
        let now = Utc::now();
        storage
            .save_meeting(&Meeting {
                id: meeting_id.into(),
                title: "Nemotron Post Test".into(),
                calendar_event_id: None,
                detected_app: "Manuelle Aufnahme".into(),
                project_tag: None,
                started_at: now,
                ended_at: None,
                status: MeetingStatus::Live,
                template_id: "general".into(),
                prep_brief: None,
                raw_user_notes: String::new(),
                executive_summary: String::new(),
                enhanced_markdown: String::new(),
                action_items: vec![],
                participants: vec![],
                transcript_count: 0,
                screenshare_count: 0,
                duration_ms: None,
                folder_ids: vec![],
                series_key: None,
            })
            .unwrap();

        let sr = 16_000u32;
        let pcm: Vec<f32> = (0..(sr as usize * 3))
            .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 160.0 * i as f32 / sr as f32).sin())
            .collect();

        let prior_raw = vec![RawSystemUtterance {
            audio_start_ms: 0,
            audio_end_ms: 2_900,
            wall_start_ms: 10_000,
            wall_end_ms: 12_900,
            text: "Wir nutzen Wespeeker und Nemotron.".into(),
            confidence: 0.90,
            visual_hint: Some("Elena Vance".into()),
            voiceprint: vec![],
            voiceprint_model: VOICEPRINT_MODEL_DSP.into(),
        }];

        let refined = vec![TranscribedUtterance {
            start_ms: 100,
            end_ms: 2_800,
            text: "Wir nutzen WeSpeaker ResNet34 und NVIDIA Nemotron 3.5 Transcribe.".into(),
            speaker_hint: None,
            confidence: 0.98,
        }];

        let rebuilt = rebuild_raw_system_utterances_from_post_stt(
            &pcm, sr, 10_000, &prior_raw, refined,
        );
        assert_eq!(rebuilt.len(), 1);
        assert_eq!(rebuilt[0].wall_start_ms, 10_100);
        assert_eq!(rebuilt[0].wall_end_ms, 12_800);
        assert_eq!(rebuilt[0].visual_hint.as_deref(), Some("Elena Vance"));
        assert!(!rebuilt[0].voiceprint.is_empty());

        let mut rt = LiveMeetingRuntime::new(meeting_id, "Luka", vec![], now);
        rt.session_offset_ms = 10_000;
        rt.sys_sample_rate = sr;
        rt.sys_pcm_full = pcm;
        rt.raw_system_utterances = rebuilt;

        let tmp_dir = std::env::temp_dir().join(format!(
            "bt_nemotron_post_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let speakers =
            finalize_recording_wide_diarization(&storage, &tmp_dir, meeting_id, rt, true).unwrap();
        let _ = std::fs::remove_dir_all(&tmp_dir);

        assert_eq!(speakers, 1);
        let detail = storage.get_meeting_detail(meeting_id).unwrap().unwrap();
        assert_eq!(detail.transcript.len(), 1);
        assert_eq!(
            detail.transcript[0].text,
            "Wir nutzen WeSpeaker ResNet34 und NVIDIA Nemotron 3.5 Transcribe."
        );

        // Also test mic segment replacement helper preserves system segment untouched
        let mic_seg = TranscriptSegment {
            id: "seg_mic_post_1".into(),
            meeting_id: meeting_id.into(),
            speaker_label: "SELF".into(),
            speaker_name: "Luka".into(),
            person_id: None,
            channel: AudioChannel::Microphone,
            start_ms: 13_000,
            end_ms: 15_000,
            text: "Perfekt, das übernehme ich direkt für Release 1.5.".into(),
            confidence: 0.98,
        };
        storage
            .replace_mic_transcript_segments_from(meeting_id, 10_000, &[mic_seg])
            .unwrap();
        let after = storage.get_meeting_detail(meeting_id).unwrap().unwrap();
        assert_eq!(after.transcript.len(), 2);
        assert_eq!(after.transcript[0].channel, AudioChannel::System);
        assert_eq!(after.transcript[1].channel, AudioChannel::Microphone);
    }

    #[test]
    fn modifier_only_and_combo_shortcut_helpers_format_and_validate_cleanly() {
        assert!(is_modifier_only_shortcut("DoubleTap:Option"));
        assert!(is_modifier_only_shortcut("Modifier:Fn"));
        assert!(!is_modifier_only_shortcut("Alt+Shift+D"));

        assert!(is_valid_modifier_only_shortcut("DoubleTap:Option"));
        assert!(is_valid_modifier_only_shortcut("DoubleTap:Command"));
        assert!(is_valid_modifier_only_shortcut("Modifier:Option"));
        assert!(is_valid_modifier_only_shortcut("Modifier:Fn"));
        assert!(!is_valid_modifier_only_shortcut("DoubleTap:Bogus"));

        assert_eq!(format_shortcut_display("DoubleTap:Option"), "2× ⌥ Option");
        assert_eq!(format_shortcut_display("Modifier:Option"), "⌥ Option");
        assert_eq!(format_shortcut_display("Modifier:Fn"), "Fn");
        assert_eq!(format_shortcut_display("Alt+Space"), "⌥ Space");
        assert_eq!(format_shortcut_display("CommandOrControl+Alt+M"), "⌘⌥ M");

        assert_eq!(normalize_voice_typing_trigger_mode("hold"), "hold");
        assert_eq!(normalize_voice_typing_trigger_mode("HOLD"), "hold");
        assert_eq!(normalize_voice_typing_trigger_mode("toggle"), "toggle");
        assert_eq!(normalize_voice_typing_trigger_mode("anything"), "toggle");
    }

    #[test]
    fn find_matching_scheduled_meeting_enforces_strict_date_and_time_tolerance() {
        let tmp_db = std::env::temp_dir().join(format!(
            "bt_sched_match_{}.db",
            uuid::Uuid::new_v4().simple()
        ));
        let ctrl = AppController::open_at(tmp_db.clone()).unwrap();
        let now = Utc::now();

        // Scheduled meeting on ANOTHER day (tomorrow same time) -> MUST NOT match
        ctrl.storage
            .upsert_calendar_event_meeting(
                "evt_tomorrow",
                "Weekly Sync",
                now + Duration::hours(24),
                Some(now + Duration::hours(25)),
                "Microsoft Teams (Kalender)",
                &[],
            )
            .unwrap();

        // Scheduled meeting 2 hours later today -> MUST NOT match
        ctrl.storage
            .upsert_calendar_event_meeting(
                "evt_later_today",
                "Weekly Sync",
                now + Duration::hours(2),
                Some(now + Duration::hours(3)),
                "Microsoft Teams (Kalender)",
                &[],
            )
            .unwrap();

        // Scheduled meeting that already ended 5 minutes ago -> MUST NOT match
        ctrl.storage
            .upsert_calendar_event_meeting(
                "evt_ended",
                "Weekly Sync",
                now - Duration::minutes(35),
                Some(now - Duration::minutes(5)),
                "Microsoft Teams (Kalender)",
                &[],
            )
            .unwrap();

        // None of the out-of-window meetings may match even with identical title!
        assert!(
            ctrl.find_matching_scheduled_meeting(now, None, Some("Weekly Sync"))
                .is_none(),
            "Meetings outside date/time tolerance must NEVER be matched"
        );

        // Add a meeting starting in 6 minutes (inside [-10m, +15m] tolerance) -> MUST match!
        ctrl.storage
            .upsert_calendar_event_meeting(
                "evt_now",
                "Product Sync",
                now + Duration::minutes(6),
                Some(now + Duration::minutes(36)),
                "Microsoft Teams (Kalender)",
                &[],
            )
            .unwrap();

        let matched = ctrl
            .find_matching_scheduled_meeting(now, Some("evt_now"), Some("Microsoft Teams"))
            .expect("Scheduled meeting within 6 minutes of start must match");
        assert_eq!(matched.calendar_event_id.as_deref(), Some("evt_now"));
        assert_eq!(matched.title, "Product Sync");

        let _ = std::fs::remove_file(&tmp_db);
    }

    #[tokio::test]
    async fn set_voice_typing_polish_updates_style_and_reenables_when_off() {
        let tmp_db = std::env::temp_dir().join(format!(
            "backtext_polish_test_{}.db",
            uuid::Uuid::new_v4().simple()
        ));
        let ctrl = AppController::open_at(tmp_db.clone()).unwrap();

        // Turn polish off
        let res = ctrl
            .dispatch_rpc("set_voice_typing_polish", serde_json::json!({ "mode": "off" }))
            .await
            .unwrap();
        let s: AiProviderSettings = serde_json::from_value(res).unwrap();
        assert_eq!(s.voice_typing_polish_mode, "off");
        assert!(!s.voice_typing_ai_polish);

        // Selecting a style while off must re-enable polish with router mode and set style
        let res = ctrl
            .dispatch_rpc(
                "set_voice_typing_polish",
                serde_json::json!({ "style": "bullets" }),
            )
            .await
            .unwrap();
        let s: AiProviderSettings = serde_json::from_value(res).unwrap();
        assert_eq!(s.voice_typing_polish_mode, "router");
        assert!(s.voice_typing_ai_polish);
        assert_eq!(s.voice_typing_polish_style, "bullets");

        // Switching style directly while active preserves mode
        let res = ctrl
            .dispatch_rpc(
                "set_voice_typing_polish",
                serde_json::json!({ "style": "clean" }),
            )
            .await
            .unwrap();
        let s: AiProviderSettings = serde_json::from_value(res).unwrap();
        assert_eq!(s.voice_typing_polish_mode, "router");
        assert_eq!(s.voice_typing_polish_style, "clean");

        let _ = std::fs::remove_file(&tmp_db);
    }

    #[tokio::test]
    async fn voice_typing_restores_target_app_focus_on_polish_change_and_before_paste() {
        use backtext_platform::{
            ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent,
            DictationCaptureResult, DualAudioCaptureChunk, DualAudioStreamSession,
            SafeClipboardObservation, WindowScreenshotOcr,
        };

        struct RecordingSensors {
            inner: Arc<dyn PlatformSensors>,
            target_pid: i32,
            events: Arc<Mutex<Vec<String>>>,
        }

        #[async_trait::async_trait]
        impl PlatformSensors for RecordingSensors {
            async fn check_permissions(&self) -> PermissionStatus {
                self.inner.check_permissions().await
            }
            async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
                self.inner.request_permission(kind).await
            }
            async fn open_permission_settings(&self, kind: &str) -> Result<()> {
                self.inner.open_permission_settings(kind).await
            }
            async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
                self.inner.observe_active_window().await
            }
            async fn capture_window_screenshot_ocr(
                &self,
                include_image: bool,
            ) -> Result<WindowScreenshotOcr> {
                self.inner.capture_window_screenshot_ocr(include_image).await
            }
            async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
                self.inner.observe_audio_environment().await
            }
            async fn record_dual_audio_chunk(
                &self,
                out_dir: &str,
                duration_secs: u64,
            ) -> Result<DualAudioCaptureChunk> {
                self.inner
                    .record_dual_audio_chunk(out_dir, duration_secs)
                    .await
            }
            async fn start_dual_audio_stream(
                &self,
                out_dir: &str,
                chunk_secs: u64,
            ) -> Result<DualAudioStreamSession> {
                self.inner.start_dual_audio_stream(out_dir, chunk_secs).await
            }
            async fn start_dictation_capture(
                &self,
                _out_wav_path: &str,
            ) -> Result<DictationCaptureSession> {
                let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
                let (done_tx, done_rx) = tokio::sync::oneshot::channel();
                tokio::spawn(async move {
                    let _ = stop_rx.await;
                    let _ = done_tx.send(DictationCaptureResult {
                        wav_path: None,
                        duration_ms: 420,
                        simulated_text: Some("Hallo aus dem Diktat".into()),
                        error: None,
                    });
                });
                Ok(DictationCaptureSession::new(stop_tx, done_rx)
                    .with_target_app(Some("Cursor".into()))
                    .with_target_pid(Some(self.target_pid)))
            }
            async fn restore_app_focus(&self, pid: i32) -> Result<bool> {
                self.events.lock().push(format!("restore:{pid}"));
                Ok(true)
            }
            async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
                self.events.lock().push(format!("paste:{text}"));
                Ok(true)
            }
            async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
                self.inner.record_mic_wav(out_path, duration_secs).await
            }
            async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
                self.inner.upcoming_calendar_events().await
            }
            async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
                self.inner.read_safe_clipboard().await
            }
            async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
                self.inner.run_vision_ocr_on_image_path(image_path).await
            }
            async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
                self.inner.send_native_notification(title, body).await
            }
        }

        let tmp_db = std::env::temp_dir().join(format!(
            "backtext_vt_focus_test_{}.db",
            uuid::Uuid::new_v4().simple()
        ));
        let mut ctrl = AppController::open_at(tmp_db.clone()).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let fake_target_pid = (std::process::id() as i32).saturating_add(777);
        ctrl.sensors = Arc::new(RecordingSensors {
            inner: ctrl.sensors.clone(),
            target_pid: fake_target_pid,
            events: events.clone(),
        });

        // Start system dictation -> target_pid recorded
        ctrl.start_dictation("system").await.unwrap();

        // Changing polish style while dictating must trigger focus restore to target_pid
        ctrl.dispatch_rpc(
            "set_voice_typing_polish",
            serde_json::json!({ "mode": "off" }),
        )
        .await
        .unwrap();

        // Stopping dictation must restore focus to target_pid BEFORE pasting
        let entry = ctrl.stop_dictation().await.unwrap();
        assert!(entry.pasted);
        assert_eq!(entry.target_app, "Cursor");

        let log = events.lock().clone();
        assert_eq!(
            log,
            vec![
                format!("restore:{fake_target_pid}"),
                format!("restore:{fake_target_pid}"),
                "paste:Hallo aus dem Diktat".to_string(),
            ]
        );

        let _ = std::fs::remove_file(&tmp_db);
    }
}



