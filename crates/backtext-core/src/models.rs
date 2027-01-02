use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum Language {
    #[default]
    De,
    En,
}

impl Language {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::De => "de",
            Self::En => "en",
        }
    }

    pub fn from_code(code: &str) -> Self {
        match code.trim().to_lowercase().as_str() {
            "en" | "en-us" | "en-gb" => Self::En,
            _ => Self::De,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
#[derive(Default)]
pub enum CaptureStatus {
    #[default]
    Active,
    RecordingMeeting {
        meeting_id: String,
        meeting_title: String,
        started_at: DateTime<Utc>,
    },
    Paused {
        until: Option<DateTime<Utc>>,
        reason: Option<String>,
    },
}

/// Legacy pure-Rust MFCC + pitch acoustic voiceprint embedding space (256-dim).
pub const VOICEPRINT_MODEL_DSP: &str = "dsp_v1";
/// Genuine neural WeSpeaker ResNet34 speaker embedding space (256-dim, CoreML / native CPU).
pub const VOICEPRINT_MODEL_NEURAL: &str = "wespeaker_v2";

pub fn default_voiceprint_model() -> String {
    VOICEPRINT_MODEL_DSP.to_string()
}

pub fn normalize_voiceprint_model(model: &str) -> &'static str {
    match model.trim() {
        VOICEPRINT_MODEL_NEURAL => VOICEPRINT_MODEL_NEURAL,
        _ => VOICEPRINT_MODEL_DSP,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    pub id: String,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
    pub organization: String,
    pub ui_language: Language,
    pub preferred_output_language: Language,
    pub writing_style: String,
    pub tone_instructions: String,
    pub active_projects: Vec<String>,
    pub has_self_voiceprint: bool,
    #[serde(default = "default_voiceprint_model")]
    pub self_voiceprint_model: String,
    #[serde(default, skip_serializing)]
    pub self_voiceprint: Option<Vec<f32>>,
    pub auto_record_meetings: bool,
    pub consent_reminder_enabled: bool,
    pub retention_days: u32,
    #[serde(default = "default_meeting_content_width")]
    pub meeting_content_width: String,
    pub updated_at: DateTime<Utc>,
}

fn default_meeting_content_width() -> String {
    "standard".to_string()
}

/// Replaces inline base64 markdown images (`![alt](data:image/...)`) with a short
/// textual placeholder so LLM prompts and full-text search indexes never ingest megabytes of base64.
pub fn strip_inline_data_images(markdown: &str) -> String {
    if !markdown.contains("data:image/") {
        return markdown.to_string();
    }
    let mut out = String::with_capacity(markdown.len().min(4096));
    let mut rest = markdown;
    while let Some(img_start) = rest.find("![") {
        out.push_str(&rest[..img_start]);
        let after_bang = &rest[img_start + 2..];
        if let Some(alt_end) = after_bang.find("](") {
            let alt = &after_bang[..alt_end];
            let after_paren = &after_bang[alt_end + 2..];
            if after_paren.starts_with("data:image/") {
                if let Some(close_paren) = after_paren.find(')') {
                    let label = if alt.trim().is_empty() {
                        "Notizbild"
                    } else {
                        alt.trim()
                    };
                    out.push_str(&format!("[Bild: {label}]"));
                    rest = &after_paren[close_paren + 1..];
                    continue;
                }
            }
        }
        out.push_str("![");
        rest = after_bang;
    }
    out.push_str(rest);
    out
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            id: "default_user".to_string(),
            display_name: "Luka".to_string(),
            email: None,
            role: "Product & AI Builder".to_string(),
            organization: "Independent Studio".to_string(),
            ui_language: Language::De,
            preferred_output_language: Language::De,
            writing_style: "Prägnant, strukturiert, entscheidungs- und aktionsorientiert".to_string(),
            tone_instructions: "Keine Floskeln. Hebe konkrete Entscheidungen, Risiken, Zahlen und Verantwortlichkeiten klar hervor.".to_string(),
            active_projects: vec!["backtext".to_string(), "AI Agent Workflows".to_string()],
            has_self_voiceprint: false,
            self_voiceprint_model: default_voiceprint_model(),
            self_voiceprint: None,
            auto_record_meetings: true,
            consent_reminder_enabled: true,
            retention_days: 90,
            meeting_content_width: default_meeting_content_width(),
            updated_at: Utc::now(),
        }
    }
}

fn is_default_vocabulary_source(source: &str) -> bool {
    source == "manual"
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

fn default_vocabulary_source() -> String {
    "manual".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VocabularyEntry {
    pub id: String,
    pub term: String,
    pub phonetic_hint: Option<String>,
    pub category: String,
    pub project_tag: Option<String>,
    // Defaults are omitted so cloud-sync hashes stay compatible with replicas older than schema v7.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub misspellings: Vec<String>,
    #[serde(
        default = "default_vocabulary_source",
        skip_serializing_if = "is_default_vocabulary_source"
    )]
    pub source: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub use_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LearnedPreference {
    pub id: String,
    pub category: String,
    pub fact_text: String,
    pub confidence: f32,
    pub source_ref: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Person {
    pub id: String,
    pub full_name: String,
    pub email: Option<String>,
    pub company: Option<String>,
    pub role_notes: String,
    pub voiceprint_samples: u32,
    pub voiceprint_confidence: f32,
    #[serde(default = "default_voiceprint_model")]
    pub voiceprint_model: String,
    pub meeting_count: u32,
    pub open_commitments: Vec<String>,
    pub last_seen_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStatus {
    Scheduled,
    Candidate,
    Live,
    Completed,
}

impl MeetingStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Candidate => "candidate",
            Self::Live => "live",
            Self::Completed => "completed",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "scheduled" => Self::Scheduled,
            "candidate" => Self::Candidate,
            "live" => Self::Live,
            _ => Self::Completed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentificationSource {
    MicSelf,
    Voiceprint,
    VisualActiveSpeaker,
    CalendarPrior,
    Manual,
    UnidentifiedCluster,
}

impl IdentificationSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MicSelf => "mic_self",
            Self::Voiceprint => "voiceprint",
            Self::VisualActiveSpeaker => "visual_active_speaker",
            Self::CalendarPrior => "calendar_prior",
            Self::Manual => "manual",
            Self::UnidentifiedCluster => "unidentified_cluster",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "mic_self" => Self::MicSelf,
            "voiceprint" => Self::Voiceprint,
            "visual_active_speaker" => Self::VisualActiveSpeaker,
            "calendar_prior" => Self::CalendarPrior,
            "manual" => Self::Manual,
            _ => Self::UnidentifiedCluster,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioChannel {
    Microphone,
    System,
}

impl AudioChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Microphone => "mic",
            Self::System => "system",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "mic" | "microphone" => Self::Microphone,
            _ => Self::System,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionItem {
    pub id: String,
    pub owner: String,
    pub task: String,
    pub due_hint: Option<String>,
    pub completed: bool,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completion_source: Option<String>,
    #[serde(default)]
    pub completion_evidence: Option<String>,
    #[serde(default)]
    pub completion_app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingParticipant {
    pub speaker_label: String,
    pub display_name: String,
    pub person_id: Option<String>,
    pub email: Option<String>,
    pub is_self: bool,
    pub identification_source: IdentificationSource,
    pub confidence: f32,
    pub talk_time_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub id: String,
    pub meeting_id: String,
    pub speaker_label: String,
    pub speaker_name: String,
    pub person_id: Option<String>,
    pub channel: AudioChannel,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenShareFrame {
    pub id: String,
    pub meeting_id: String,
    pub captured_at_ms: u64,
    pub presenter_name: Option<String>,
    pub dhash_hex: String,
    pub image_data_url: Option<String>,
    pub ocr_text: String,
    pub slide_title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    pub calendar_event_id: Option<String>,
    pub detected_app: String,
    pub project_tag: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub status: MeetingStatus,
    pub template_id: String,
    pub prep_brief: Option<String>,
    #[serde(default)]
    pub calendar_description: Option<String>,
    pub raw_user_notes: String,
    pub executive_summary: String,
    pub enhanced_markdown: String,
    pub action_items: Vec<ActionItem>,
    pub participants: Vec<MeetingParticipant>,
    pub transcript_count: usize,
    pub screenshare_count: usize,
    #[serde(default)]
    pub folder_ids: Vec<String>,
    #[serde(default)]
    pub series_key: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingTemplate {
    pub id: String,
    pub name_de: String,
    pub name_en: String,
    pub description_de: String,
    pub description_en: String,
    pub icon_key: String,
    pub sections_prompt: String,
    pub is_builtin: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingFolder {
    pub id: String,
    pub name: String,
    pub color: String,
    pub description: String,
    #[serde(default)]
    pub auto_series_keys: Vec<String>,
    #[serde(default)]
    pub meeting_count: usize,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatScope {
    #[serde(default)]
    pub meeting_ids: Vec<String>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub person_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictationEntry {
    pub id: String,
    pub raw_text: String,
    pub cleaned_text: String,
    pub target_app: String,
    pub duration_ms: u64,
    pub pasted: bool,
    pub created_at: DateTime<Utc>,
    /// Which Smart Context was detected and applied. Local only, never synced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<DictationContextInfo>,
}

/// Explains a system dictation in the history. Holds no field, window or URL text beyond the
/// website host.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DictationContextInfo {
    #[serde(default)]
    pub status: DictationContextStatus,
    #[serde(default)]
    pub app_category: DictationAppCategory,
    /// The app style that shaped the text (`Auto` when none did).
    #[serde(default)]
    pub style: DictationStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// Text around the cursor was readable and used.
    #[serde(default)]
    pub field_text_used: bool,
    /// Names and terms taken from the window to support recognition.
    #[serde(default)]
    pub name_hints: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_learn: Option<DictationAutoLearnStatus>,
    /// The entry holds a spoken instruction for selected text, not dictated text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited_selection: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationContextStatus {
    Applied,
    /// Privacy Shield or a private window: only the app itself was considered.
    Blocked,
    #[default]
    Unavailable,
    Off,
}

/// Result of watching the field for corrections after the paste.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationAutoLearnStatus {
    Learned,
    NoCorrection,
    FieldUnreadable,
    TextNotFound,
    Blocked,
}

/// Computes a normalized recurring-series key from a meeting title by stripping
/// date/time/iteration suffixes (e.g. "Weekly Sync (14:30)" / "Weekly Sync - 25.11." -> "weekly sync").
pub fn compute_series_key(title: &str) -> Option<String> {
    let mut s = title.trim().to_lowercase();
    if s.is_empty() {
        return None;
    }
    // Strip trailing parenthetical time/date tags like "(14:30)" or "(25.11.2026)"
    if let Some(idx) = s.rfind('(') {
        if s.ends_with(')') {
            let inner = &s[idx + 1..s.len() - 1];
            if inner.chars().any(|c| c.is_ascii_digit()) {
                s = s[..idx].trim().to_string();
            }
        }
    }
    // Remove standalone date / week / episode tokens
    let tokens: Vec<String> = s
        .split(|c: char| !c.is_alphanumeric() && c != ':')
        .filter(|tok| {
            if tok.is_empty() {
                return false;
            }
            // Drop pure numbers, dates, KW48, #12, 14:30
            if tok.chars().all(|c| c.is_ascii_digit() || c == ':') {
                return false;
            }
            if let Some(rest) = tok.strip_prefix("kw").or_else(|| tok.strip_prefix('w')) {
                if (1..=2).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_digit()) {
                    return false;
                }
            }
            true
        })
        .map(|t| t.to_string())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let key = tokens.join(" ");
    if key == "neues meeting" || key == "new meeting" || key == "meeting" {
        return None;
    }
    Some(key)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingNoteRevision {
    pub id: String,
    pub meeting_id: String,
    pub version_number: u32,
    pub enhanced_markdown: String,
    pub executive_summary: String,
    pub template_id: String,
    pub provider_model: String,
    pub trigger_kind: String,
    pub trigger_note: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakerMergeRecord {
    pub id: String,
    pub meeting_id: String,
    pub source_label: String,
    pub target_label: String,
    pub source_display_name: String,
    pub target_display_name: String,
    pub segment_count: usize,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingDetail {
    pub meeting: Meeting,
    pub transcript: Vec<TranscriptSegment>,
    pub screenshares: Vec<ScreenShareFrame>,
    pub chat_messages: Vec<ChatMessage>,
    #[serde(default)]
    pub note_revisions: Vec<MeetingNoteRevision>,
    #[serde(default)]
    pub speaker_merges: Vec<SpeakerMergeRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionMethod {
    Accessibility,
    VisionOcr,
}

impl ExtractionMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Accessibility => "accessibility",
            Self::VisionOcr => "vision_ocr",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "vision_ocr" => Self::VisionOcr,
            _ => Self::Accessibility,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSnapshot {
    pub id: String,
    pub captured_at: DateTime<Utc>,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub dwell_ms: u64,
    pub dhash_hex: String,
    pub extracted_text: String,
    pub extraction_method: ExtractionMethod,
    pub relevance_score: f32,
    pub project_tag: Option<String>,
    pub redacted_secrets_count: u32,
    pub episode_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEpisode {
    pub id: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub title: String,
    pub summary: String,
    pub primary_apps: Vec<String>,
    pub urls: Vec<String>,
    pub project_tag: Option<String>,
    pub importance_score: f32,
    pub snapshot_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: String,
    pub captured_at: DateTime<Utc>,
    pub source_app: String,
    pub content_kind: String,
    pub text_preview: String,
    pub content_hash: String,
    pub relevance_score: f32,
    pub project_tag: Option<String>,
}

/// Ephemeral in-memory trace record for a single ambient context capture tick
/// (never persisted to SQLite; omits window titles and URLs on privacy blocks).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextDiagnosticEntry {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub source: String,
    pub decision: String,
    pub app_name: String,
    pub app_bundle_id: String,
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    pub url_status: String,
    pub extraction_method: String,
    pub ax_char_count: usize,
    pub final_char_count: usize,
    pub ocr_triggered: bool,
    pub ocr_reason: Option<String>,
    pub dwell_ms: u64,
    pub relevance_score: Option<f32>,
    pub redacted_secrets_count: u32,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeScope {
    SingleMeeting,
    MultiMeeting,
    AmbientWorkspace,
}

impl RecipeScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SingleMeeting => "single_meeting",
            Self::MultiMeeting => "multi_meeting",
            Self::AmbientWorkspace => "ambient_workspace",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "multi_meeting" => Self::MultiMeeting,
            "ambient_workspace" => Self::AmbientWorkspace,
            _ => Self::SingleMeeting,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub id: String,
    pub slug: String,
    pub name_de: String,
    pub name_en: String,
    pub description_de: String,
    pub description_en: String,
    pub icon_key: String,
    pub scope: RecipeScope,
    pub prompt_template: String,
    pub preferred_model: Option<String>,
    pub is_builtin: bool,
    pub is_favorite: bool,
    pub usage_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSourceRef {
    pub kind: String,
    pub ref_id: String,
    pub label: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub thread_id: String,
    pub meeting_id: Option<String>,
    pub role: String,
    pub content: String,
    pub recipe_slug: Option<String>,
    pub sources: Vec<ChatSourceRef>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatThreadSummary {
    pub thread_id: String,
    pub title: String,
    pub meeting_id: Option<String>,
    pub message_count: usize,
    pub last_message_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyRule {
    pub id: String,
    pub kind: String,
    pub pattern: String,
    pub description: String,
    pub is_enabled: bool,
    pub is_builtin: bool,
}

fn default_privacy_capture_mode() -> String {
    "all_except_excluded".to_string()
}

fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyShieldSettings {
    /// "all_except_excluded" (blocklist) or "only_included" (allowlist)
    #[serde(default = "default_privacy_capture_mode")]
    pub capture_mode: String,
    /// Redact passwords, API keys, one-time codes, credit cards & IBANs before local storage
    #[serde(default = "default_true_bool")]
    pub scrub_secrets_enabled: bool,
    /// Explicitly included apps (names or bundle IDs), used when capture_mode == "only_included"
    #[serde(default)]
    pub included_apps: Vec<String>,
    /// Explicitly included website domains, used when capture_mode == "only_included"
    #[serde(default)]
    pub included_domains: Vec<String>,
}

impl Default for PrivacyShieldSettings {
    fn default() -> Self {
        Self {
            capture_mode: default_privacy_capture_mode(),
            scrub_secrets_enabled: true,
            included_apps: Vec::new(),
            included_domains: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyAppEntry {
    pub id: String,
    pub name: String,
    pub bundle_id: String,
    pub category: String,
    pub seen_in_context: bool,
    pub included: bool,
    pub is_custom: bool,
    pub rule_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyWebsiteEntry {
    pub id: String,
    pub domain: String,
    pub description: String,
    pub seen_in_context: bool,
    pub included: bool,
    pub is_custom: bool,
    pub rule_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyShieldState {
    pub settings: PrivacyShieldSettings,
    pub apps: Vec<PrivacyAppEntry>,
    pub websites: Vec<PrivacyWebsiteEntry>,
    pub window_rules: Vec<PrivacyRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GranolaImportFile {
    pub name: String,
    #[serde(default)]
    pub content_utf8: Option<String>,
    #[serde(default)]
    pub content_base64: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GranolaImportResult {
    pub imported_meetings: usize,
    pub skipped_duplicates: usize,
    pub imported_segments: usize,
    pub folders_created: usize,
    pub persons_linked: usize,
    pub warnings: Vec<String>,
    pub imported_meeting_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpGovernancePolicy {
    pub enabled: bool,
    pub http_port: u16,
    pub allow_live_context: bool,
    pub allow_raw_transcripts: bool,
    pub allow_screenshare_ocr: bool,
    pub allow_clipboard: bool,
    pub allow_agent_writeback: bool,
    pub max_history_days: u32,
}

impl Default for McpGovernancePolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            http_port: 39421,
            allow_live_context: true,
            allow_raw_transcripts: true,
            allow_screenshare_ocr: true,
            allow_clipboard: true,
            allow_agent_writeback: true,
            max_history_days: 90,
        }
    }
}

impl McpGovernancePolicy {
    pub fn fail_closed() -> Self {
        Self {
            enabled: false,
            http_port: 39421,
            allow_live_context: false,
            allow_raw_transcripts: false,
            allow_screenshare_ocr: false,
            allow_clipboard: false,
            allow_agent_writeback: false,
            max_history_days: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpAuditEntry {
    pub id: String,
    pub client_name: String,
    pub transport: String,
    pub tool_name: String,
    pub query_summary: String,
    pub items_returned: usize,
    pub duration_ms: u64,
    pub allowed: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DictationPolishTemplate {
    pub id: String,
    pub name: String,
    pub prompt: String,
}

pub fn default_dictation_polish_templates() -> Vec<DictationPolishTemplate> {
    vec![
        DictationPolishTemplate {
            id: "clean".to_string(),
            name: "Klar".to_string(),
            prompt: "Entferne Füllwörter (äh, ähm, halt), korrigiere Zeichensetzung und Groß-/Kleinschreibung, glätte den Satzbau leicht für klare, natürliche Formulierungen nahe am Gesprochenen und wende das Fachwörterbuch an.".to_string(),
        },
        DictationPolishTemplate {
            id: "professional".to_string(),
            name: "Professionell".to_string(),
            prompt: "Formuliere das Diktat höflich, präzise und geschäftsmäßig mit sauberer Struktur, entferne Füllwörter und wende das Fachwörterbuch an. Ergänze keine Anrede oder Grußformel, sofern sie nicht diktiert wurden.".to_string(),
        },
        DictationPolishTemplate {
            id: "bullets".to_string(),
            name: "Stichpunkte".to_string(),
            prompt: "Formatiere das Diktat als knappe, saubere Stichpunkte (- …), entferne Füllwörter, korrigiere Zeichensetzung und wende das Fachwörterbuch an.".to_string(),
        },
        DictationPolishTemplate {
            id: "english".to_string(),
            name: "Englisch".to_string(),
            prompt: "Übersetze das Diktat in natürliches, idiomatisches Englisch, entferne Füllwörter, glätte den Satzbau leicht und wende Fachbegriffe aus dem Wörterbuch korrekt an. Gib den Text immer auf Englisch aus (überschreibe die Standard-Sprache).".to_string(),
        },
    ]
}

/// Previous v1.9.0–v1.9.2 default templates used to transparently upgrade untouched defaults
/// without overwriting any user-customized template list.
pub fn legacy_v1_default_dictation_polish_templates() -> Vec<DictationPolishTemplate> {
    vec![
        DictationPolishTemplate {
            id: "minimal".to_string(),
            name: "Minimal".to_string(),
            prompt: "Korrigiere ausschließlich Zeichensetzung, Groß-/Kleinschreibung, entferne Füllwörter (äh, ähm, halt) und wende Fachbegriffe aus dem Wörterbuch an. Verändere niemals die Wortwahl oder Bedeutung.".to_string(),
        },
        DictationPolishTemplate {
            id: "clean".to_string(),
            name: "Klar".to_string(),
            prompt: "Glätte Satzbau leicht für klare, professionelle Formulierungen, entferne Füllwörter (äh, ähm, halt), korrigiere Zeichensetzung und wende das Fachwörterbuch an.".to_string(),
        },
        DictationPolishTemplate {
            id: "bullets".to_string(),
            name: "Stichpunkte".to_string(),
            prompt: "Formatiere das Diktat als knappe, saubere Stichpunkte (- …), entferne Füllwörter und wende das Fachwörterbuch an.".to_string(),
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationStyle {
    #[default]
    Auto,
    Formal,
    Casual,
    VeryCasual,
    Excited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationAppCategory {
    Email,
    WorkChat,
    PersonalChat,
    CodeTerminal,
    #[default]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DictationAppStyles {
    #[serde(default)]
    pub email: DictationStyle,
    #[serde(default)]
    pub work_chat: DictationStyle,
    #[serde(default)]
    pub personal_chat: DictationStyle,
    #[serde(default)]
    pub other: DictationStyle,
}

impl DictationAppStyles {
    pub fn style_for(&self, category: DictationAppCategory) -> DictationStyle {
        match category {
            DictationAppCategory::Email => self.email,
            DictationAppCategory::WorkChat => self.work_chat,
            DictationAppCategory::PersonalChat => self.personal_chat,
            DictationAppCategory::CodeTerminal => DictationStyle::Auto,
            DictationAppCategory::Other => self.other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictationReplacement {
    pub id: String,
    pub trigger: String,
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderSettings {
    pub stt_provider: String,
    pub stt_model: String,
    #[serde(default = "default_whisper_model_id")]
    pub whisper_model_id: String,
    #[serde(default = "default_nemotron_model_id")]
    pub nemotron_model_id: String,
    #[serde(default = "default_openrouter_stt_model")]
    pub openrouter_stt_model: String,
    #[serde(default)]
    pub nemotron_post_transcribe: bool,
    #[serde(default)]
    pub llm_transcript_polish: bool,
    #[serde(default = "default_stt_max_chunk_secs")]
    pub stt_max_chunk_secs: u32,
    #[serde(default = "default_stt_language")]
    pub stt_language: String,
    #[serde(default = "default_meeting_template_id")]
    pub default_meeting_template_id: String,
    pub llm_provider: String,
    pub llm_model: String,
    #[serde(default = "default_llm_reasoning_effort")]
    pub llm_reasoning_effort: String,
    #[serde(default)]
    pub chat_llm_provider: String,
    #[serde(default)]
    pub chat_llm_model: String,
    #[serde(default = "default_embedding_provider")]
    pub embedding_provider: String,
    #[serde(default = "default_embedding_model")]
    pub embedding_model: String,
    pub ollama_url: String,
    #[serde(default = "default_hover_shortcut")]
    pub hover_shortcut: String,
    #[serde(default = "default_voice_typing_enabled")]
    pub voice_typing_enabled: bool,
    #[serde(default = "default_voice_typing_shortcut")]
    pub voice_typing_shortcut: String,
    #[serde(default = "default_voice_typing_context_shortcut")]
    pub voice_typing_context_shortcut: String,
    #[serde(default = "default_voice_typing_trigger_mode")]
    pub voice_typing_trigger_mode: String,
    #[serde(default = "default_voice_typing_hud_detail")]
    pub voice_typing_hud_detail: String,
    #[serde(default = "default_voice_typing_media_behavior")]
    pub voice_typing_media_behavior: String,
    #[serde(default = "default_voice_typing_meeting_mute")]
    pub voice_typing_meeting_mute: String,
    #[serde(default = "default_voice_typing_polish")]
    pub voice_typing_ai_polish: bool,
    #[serde(default = "default_voice_typing_polish_mode")]
    pub voice_typing_polish_mode: String,
    #[serde(default)]
    pub voice_typing_llm_provider: String,
    #[serde(default)]
    pub voice_typing_llm_model: String,
    #[serde(default = "default_voice_typing_reasoning_effort")]
    pub voice_typing_reasoning_effort: String,
    #[serde(default = "default_voice_typing_ollama_model")]
    pub voice_typing_ollama_model: String,
    #[serde(default = "default_voice_typing_polish_style")]
    pub voice_typing_polish_style: String,
    #[serde(default)]
    pub voice_typing_custom_prompt: String,
    #[serde(default = "default_dictation_polish_templates")]
    pub voice_typing_templates: Vec<DictationPolishTemplate>,
    #[serde(default = "default_voice_typing_smart_context")]
    pub voice_typing_smart_context: bool,
    #[serde(default = "default_voice_typing_auto_add_words")]
    pub voice_typing_auto_add_words: bool,
    /// With selected text, the context shortcut treats the spoken words as an instruction for it.
    #[serde(default = "default_voice_typing_edit_selection")]
    pub voice_typing_edit_selection: bool,
    #[serde(default)]
    pub voice_typing_app_styles: DictationAppStyles,
    #[serde(default)]
    pub voice_typing_replacements: Vec<DictationReplacement>,
    pub openai_api_key_set: bool,
    pub anthropic_api_key_set: bool,
    pub gemini_api_key_set: bool,
    #[serde(default)]
    pub openrouter_api_key_set: bool,
    #[serde(default)]
    pub primalabs_api_key_set: bool,
    pub deepgram_api_key_set: bool,
    #[serde(default)]
    pub groq_api_key_set: bool,
    /// On by default. Replaces the opt-in `notify_on_updates`: that key was always saved as `false`,
    /// so a new name is what turns the default on for existing installs too.
    #[serde(default = "default_notify_on_new_versions")]
    pub notify_on_new_versions: bool,
    #[serde(default = "default_context_tasks_enabled")]
    pub context_tasks_enabled: bool,
    #[serde(default = "default_context_tasks_mode")]
    pub context_tasks_mode: String,
    #[serde(default = "default_context_tasks_strictness")]
    pub context_tasks_strictness: String,
    #[serde(default)]
    pub context_tasks_auto_accept: bool,
    #[serde(default)]
    pub context_tasks_auto_complete: bool,
    #[serde(default = "default_context_tasks_notify")]
    pub context_tasks_notify: bool,
    #[serde(default = "default_context_tasks_sources")]
    pub context_tasks_sources: Vec<String>,
    #[serde(default)]
    pub custom_llm_endpoints: Vec<CustomLlmEndpoint>,
    /// Ids from `COMPAT_LLM_PROVIDERS` with a stored API key. Recomputed on every load.
    #[serde(default)]
    pub connected_llm_providers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomLlmEndpoint {
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default = "default_custom_llm_api_format")]
    pub api_format: String,
    #[serde(default)]
    pub default_model: String,
    #[serde(default)]
    pub api_key_set: bool,
}

fn default_custom_llm_api_format() -> String {
    "openai_chat_completions".to_string()
}

pub fn normalize_custom_llm_api_format(raw: &str) -> &'static str {
    let clean = raw.trim().to_ascii_lowercase();
    if clean == "openai_responses" || clean == "responses" || clean == "responses_api" {
        "openai_responses"
    } else if clean == "anthropic_messages"
        || clean == "anthropic"
        || clean == "messages"
        || clean == "messages_api"
    {
        "anthropic_messages"
    } else {
        "openai_chat_completions"
    }
}

fn default_whisper_model_id() -> String {
    "ggml-large-v3-turbo-q5_0".to_string()
}

fn default_nemotron_model_id() -> String {
    "cohere-transcribe-2-q8_0".to_string()
}

fn default_openrouter_stt_model() -> String {
    "nvidia/nemotron-3.5-transcribe".to_string()
}

fn default_stt_max_chunk_secs() -> u32 {
    12
}

fn default_stt_language() -> String {
    "profile".to_string()
}

fn default_meeting_template_id() -> String {
    "general".to_string()
}

fn default_embedding_provider() -> String {
    "local_hybrid".to_string()
}

fn default_embedding_model() -> String {
    "nomic-embed-text".to_string()
}

fn default_hover_shortcut() -> String {
    "Alt+Space".to_string()
}

fn default_voice_typing_enabled() -> bool {
    true
}

fn default_voice_typing_shortcut() -> String {
    "Alt+Shift+D".to_string()
}

fn default_voice_typing_context_shortcut() -> String {
    "Alt+Shift+C".to_string()
}

fn default_voice_typing_trigger_mode() -> String {
    "toggle".to_string()
}

fn default_voice_typing_hud_detail() -> String {
    "minimal".to_string()
}

fn default_voice_typing_media_behavior() -> String {
    "duck".to_string()
}

fn default_voice_typing_meeting_mute() -> String {
    "during_dictation".to_string()
}

fn default_voice_typing_polish() -> bool {
    true
}

fn default_llm_reasoning_effort() -> String {
    "default".to_string()
}

fn default_voice_typing_polish_mode() -> String {
    "router".to_string()
}

fn default_voice_typing_reasoning_effort() -> String {
    "low".to_string()
}

fn default_voice_typing_ollama_model() -> String {
    "qwen3:4b".to_string()
}

fn default_voice_typing_polish_style() -> String {
    "clean".to_string()
}

fn default_voice_typing_smart_context() -> bool {
    true
}

fn default_voice_typing_auto_add_words() -> bool {
    true
}

fn default_voice_typing_edit_selection() -> bool {
    true
}

fn default_context_tasks_enabled() -> bool {
    true
}

fn default_context_tasks_mode() -> String {
    "hybrid".to_string()
}

fn default_context_tasks_strictness() -> String {
    "very_strict".to_string()
}

fn default_notify_on_new_versions() -> bool {
    true
}

fn default_context_tasks_notify() -> bool {
    true
}

pub fn default_context_tasks_sources() -> Vec<String> {
    vec![
        "email".to_string(),
        "chat".to_string(),
        "issue".to_string(),
        "doc".to_string(),
        "dictation".to_string(),
    ]
}

impl Default for AiProviderSettings {
    fn default() -> Self {
        Self {
            stt_provider: "local_nemotron".to_string(),
            stt_model: "High-Accuracy Metal (Cohere Transcribe 2)".to_string(),
            whisper_model_id: default_whisper_model_id(),
            nemotron_model_id: default_nemotron_model_id(),
            openrouter_stt_model: default_openrouter_stt_model(),
            nemotron_post_transcribe: false,
            llm_transcript_polish: false,
            stt_max_chunk_secs: default_stt_max_chunk_secs(),
            stt_language: default_stt_language(),
            default_meeting_template_id: default_meeting_template_id(),
            llm_provider: "hybrid_auto".to_string(),
            llm_model: "claude-sonnet-5-6".to_string(),
            llm_reasoning_effort: default_llm_reasoning_effort(),
            chat_llm_provider: String::new(),
            chat_llm_model: String::new(),
            embedding_provider: default_embedding_provider(),
            embedding_model: default_embedding_model(),
            ollama_url: "http://127.0.0.1:11434".to_string(),
            hover_shortcut: default_hover_shortcut(),
            voice_typing_enabled: default_voice_typing_enabled(),
            voice_typing_shortcut: default_voice_typing_shortcut(),
            voice_typing_context_shortcut: default_voice_typing_context_shortcut(),
            voice_typing_trigger_mode: default_voice_typing_trigger_mode(),
            voice_typing_hud_detail: default_voice_typing_hud_detail(),
            voice_typing_media_behavior: default_voice_typing_media_behavior(),
            voice_typing_meeting_mute: default_voice_typing_meeting_mute(),
            voice_typing_ai_polish: default_voice_typing_polish(),
            voice_typing_polish_mode: default_voice_typing_polish_mode(),
            voice_typing_llm_provider: String::new(),
            voice_typing_llm_model: String::new(),
            voice_typing_reasoning_effort: default_voice_typing_reasoning_effort(),
            voice_typing_ollama_model: default_voice_typing_ollama_model(),
            voice_typing_polish_style: default_voice_typing_polish_style(),
            voice_typing_custom_prompt: String::new(),
            voice_typing_templates: default_dictation_polish_templates(),
            voice_typing_smart_context: default_voice_typing_smart_context(),
            voice_typing_auto_add_words: default_voice_typing_auto_add_words(),
            voice_typing_edit_selection: default_voice_typing_edit_selection(),
            voice_typing_app_styles: DictationAppStyles::default(),
            voice_typing_replacements: Vec::new(),
            openai_api_key_set: false,
            anthropic_api_key_set: false,
            gemini_api_key_set: false,
            openrouter_api_key_set: false,
            primalabs_api_key_set: false,
            deepgram_api_key_set: false,
            groq_api_key_set: false,
            notify_on_new_versions: default_notify_on_new_versions(),
            context_tasks_enabled: default_context_tasks_enabled(),
            context_tasks_mode: default_context_tasks_mode(),
            context_tasks_strictness: default_context_tasks_strictness(),
            context_tasks_auto_accept: false,
            context_tasks_auto_complete: false,
            context_tasks_notify: default_context_tasks_notify(),
            context_tasks_sources: default_context_tasks_sources(),
            custom_llm_endpoints: Vec::new(),
            connected_llm_providers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextTask {
    pub id: String,
    pub task: String,
    pub owner: String,
    pub requester: Option<String>,
    pub due_hint: Option<String>,
    pub project_tag: Option<String>,
    /// `"suggested"` | `"accepted"` | `"completed"` | `"dismissed"`
    pub status: String,
    pub confidence: f32,
    /// `"self_commitment"` | `"direct_request_to_me"` | `"assigned_to_me"` | `"explicit_checklist"`
    pub direction: String,
    /// `"hybrid_llm"` | `"offline_rule"`
    pub extraction_mode: String,
    pub rationale: String,
    pub evidence_quote: String,
    /// `"email"` | `"chat"` | `"issue"` | `"doc"` | `"dictation"` | `"episode"`
    pub source_kind: String,
    pub source_app: String,
    pub source_window_title: String,
    pub source_url: Option<String>,
    pub source_snapshot_id: Option<String>,
    pub source_episode_id: Option<String>,
    pub fingerprint_hash: String,
    pub notified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completion_source: Option<String>,
    #[serde(default)]
    pub completion_evidence: Option<String>,
    #[serde(default)]
    pub completion_app: Option<String>,
    #[serde(default)]
    pub has_screenshot: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySearchHit {
    pub id: String,
    pub source_kind: String,
    pub title: String,
    pub snippet: String,
    pub timestamp: DateTime<Utc>,
    pub score: f32,
    pub project_tag: Option<String>,
    pub metadata: serde_json::Value,
}

/// One deleted meeting or contact that can still be restored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashItem {
    pub id: String,
    /// `meeting` or `person`
    pub kind: String,
    pub item_id: String,
    pub title: String,
    pub deleted_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Full-text hit for the app-wide search. Matches in `excerpt` are wrapped in U+0002 / U+0003.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextSearchHit {
    pub doc_id: String,
    pub source_kind: String,
    pub title: String,
    pub excerpt: String,
    pub timestamp: DateTime<Utc>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDocumentDetail {
    pub doc_id: String,
    pub source_kind: String,
    pub title: String,
    pub snippet: String,
    pub body: String,
    pub timestamp: DateTime<Utc>,
    pub project_tag: Option<String>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarFeedConfig {
    pub id: String,
    pub name: String,
    pub ics_url: String,
    pub enabled: bool,
    pub last_synced_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhisperModelInfo {
    pub id: String,
    pub name: String,
    pub size_mb: u32,
    pub language_support: String,
    pub download_url: String,
    pub installed: bool,
    pub local_path: Option<String>,
    pub downloading: bool,
    pub progress_pct: u8,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default = "default_true_bool")]
    pub backend_supported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonTelemetry {
    pub loop_running: bool,
    pub poll_interval_secs: u64,
    pub ticks_processed: u64,
    pub snapshots_accepted: u64,
    pub snapshots_filtered: u64,
    pub last_window_app: Option<String>,
    pub last_window_title: Option<String>,
    pub last_tick_at: Option<DateTime<Utc>>,
    pub meeting_detector_phase: String,
    pub db_encrypted: bool,
    pub keychain_backend: String,
    pub autostart_enabled: bool,
    #[serde(default)]
    pub hide_dock_icon: bool,
    pub global_shortcut: String,
    #[serde(default)]
    pub voice_typing_shortcut: String,
    #[serde(default)]
    pub voice_typing_context_shortcut: String,
    #[serde(default = "default_voice_typing_trigger_mode")]
    pub voice_typing_trigger_mode: String,
    pub demo_data_present: bool,
    pub whisper_cli_detected: bool,
    #[serde(default)]
    pub whisper_server_detected: bool,
    #[serde(default)]
    pub crispasr_detected: bool,
    #[serde(default)]
    pub speakrs_detected: bool,
    #[serde(default)]
    pub neural_voiceprints_ready: bool,
    #[serde(default)]
    pub neural_voiceprint_backend: String,
    #[serde(default)]
    pub persistent_signing_ready: bool,
    #[serde(default)]
    pub claude_cli_detected: bool,
    #[serde(default)]
    pub codex_cli_detected: bool,
    #[serde(default, alias = "gemini_cli_detected")]
    pub antigravity_cli_detected: bool,
    #[serde(default)]
    pub local_granola_cache_detected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuralVoiceprintModelStatus {
    pub installed: bool,
    pub backend: String,
    pub model_name: String,
    pub cache_dir: String,
    pub size_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub asset_name: Option<String>,
}

/// Local bookkeeping for the anonymous user count. Nothing in here is ever transmitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageStatsState {
    pub enabled: bool,
    /// Counting only starts once the user has seen the notice.
    pub notice_shown: bool,
    /// This installation was already counted as new.
    pub install_counted: bool,
    /// Last month (UTC, `YYYY-MM`) in which this installation was counted as active.
    pub last_counted_month: Option<String>,
}

impl Default for UsageStatsState {
    fn default() -> Self {
        Self {
            enabled: true,
            notice_shown: false,
            install_counted: false,
            last_counted_month: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_series_key_handles_unicode_without_panicking() {
        assert_eq!(
            compute_series_key("Wöchentlich KW48"),
            Some("wöchentlich".to_string())
        );
        assert_eq!(
            compute_series_key("Wö W2 Äpfel"),
            Some("wö äpfel".to_string())
        );
        assert_eq!(
            compute_series_key("Weekly Sync (14:30)"),
            Some("weekly sync".to_string())
        );
        assert_eq!(compute_series_key("Neues Meeting"), None);
    }

    #[test]
    fn user_profile_never_serializes_self_voiceprint() {
        let prof = UserProfile {
            has_self_voiceprint: true,
            self_voiceprint: Some(vec![0.1, 0.2, 0.3]),
            ..Default::default()
        };
        let json = serde_json::to_value(&prof).unwrap();
        assert!(json.get("self_voiceprint").is_none());
        assert_eq!(json["has_self_voiceprint"], true);
    }

    #[test]
    fn mcp_policy_fail_closed_disables_all_access() {
        let p = McpGovernancePolicy::fail_closed();
        assert!(!p.enabled);
        assert!(!p.allow_live_context);
        assert!(!p.allow_raw_transcripts);
        assert!(!p.allow_screenshare_ocr);
        assert!(!p.allow_clipboard);
        assert!(!p.allow_agent_writeback);
        assert_eq!(p.max_history_days, 0);
    }
}
