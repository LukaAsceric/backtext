export type Language = 'de' | 'en';

export type CaptureStatus =
  | { mode: 'active' }
  | { mode: 'recording_meeting'; meeting_id: string; meeting_title: string; started_at: string }
  | { mode: 'paused'; until: string | null; reason: string | null };

export interface PermissionStatus {
  platform: string;
  screen_capture_granted: boolean;
  microphone_granted: boolean;
  accessibility_granted: boolean;
  calendar_granted: boolean;
  idle_seconds?: number;
  screen_locked?: boolean;
}

export interface DaemonTelemetry {
  loop_running: boolean;
  poll_interval_secs: number;
  ticks_processed: number;
  snapshots_accepted: number;
  snapshots_filtered: number;
  last_window_app: string | null;
  last_window_title: string | null;
  last_tick_at: string | null;
  meeting_detector_phase: string;
  db_encrypted: boolean;
  keychain_backend: string;
  autostart_enabled: boolean;
  hide_dock_icon?: boolean;
  global_shortcut: string;
  voice_typing_shortcut: string;
  voice_typing_context_shortcut?: string;
  voice_typing_trigger_mode?: 'toggle' | 'hold' | string;
  demo_data_present: boolean;
  whisper_cli_detected: boolean;
  whisper_server_detected: boolean;
  crispasr_detected?: boolean;
  speakrs_detected?: boolean;
  neural_voiceprints_ready?: boolean;
  neural_voiceprint_backend?: string;
  persistent_signing_ready: boolean;
  claude_cli_detected?: boolean;
  codex_cli_detected?: boolean;
  antigravity_cli_detected?: boolean;
  local_granola_cache_detected?: boolean;
}

export interface NeuralVoiceprintModelStatus {
  installed: boolean;
  backend: string;
  model_name: string;
  cache_dir: string;
  size_mb: number;
}

export interface CalendarFeedConfig {
  id: string;
  name: string;
  ics_url: string;
  enabled: boolean;
  last_synced_at: string | null;
}

export interface WhisperModelInfo {
  id: string;
  name: string;
  size_mb: number;
  language_support: string;
  download_url: string;
  installed: boolean;
  local_path: string | null;
  downloading: boolean;
  progress_pct: number;
  backend?: string | null;
  source?: 'builtin' | 'remote' | 'custom' | string | null;
  backend_supported?: boolean;
}

export interface ProviderTestResult {
  provider: string;
  ok: boolean;
  message: string;
  latency_ms: number;
}

export interface UpdateCheckResult {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  release_url: string;
  release_notes: string;
  download_url?: string | null;
  asset_name?: string | null;
}

export interface UpdateInstallProgressPayload {
  stage: string;
  progress_pct: number;
  message: string;
  error: string | null;
}

export interface UserProfile {
  id: string;
  display_name: string;
  email: string | null;
  role: string;
  organization: string;
  ui_language: Language;
  preferred_output_language: Language;
  writing_style: string;
  tone_instructions: string;
  active_projects: string[];
  has_self_voiceprint: boolean;
  self_voiceprint_model?: 'wespeaker_v2' | 'dsp_v1' | string;
  auto_record_meetings: boolean;
  consent_reminder_enabled: boolean;
  retention_days: number;
  meeting_content_width?: 'standard' | 'wide' | 'full';
  updated_at: string;
}

export interface VocabularyEntry {
  id: string;
  term: string;
  phonetic_hint: string | null;
  category: string;
  project_tag: string | null;
  misspellings?: string[];
  source?: 'manual' | 'auto_dictation' | 'auto_jargon' | string;
  use_count?: number;
  last_used_at?: string | null;
  created_at: string;
}

/** Arguments of `upsert_vocabulary`; omitted optional fields keep their value when `id` is set. */
export interface VocabularyUpsert {
  id?: string;
  term: string;
  phoneticHint?: string | null;
  category?: string;
  projectTag?: string | null;
  misspellings?: string[];
  source?: string;
}

export type DictationStyle = 'auto' | 'formal' | 'casual' | 'very_casual' | 'excited';

export interface DictationAppStyles {
  email: DictationStyle;
  work_chat: DictationStyle;
  personal_chat: DictationStyle;
  other: DictationStyle;
}

export interface DictationReplacement {
  id: string;
  trigger: string;
  replacement: string;
}

export interface DictationWordAutoAddedPayload {
  entry_id: string;
  term: string;
  replaced_from?: string | null;
  added_misspelling_only?: string | null;
}

export interface LearnedPreference {
  id: string;
  category: string;
  fact_text: string;
  confidence: number;
  source_ref: string | null;
  is_active: boolean;
  created_at: string;
}

export interface Person {
  id: string;
  full_name: string;
  email: string | null;
  company: string | null;
  role_notes: string;
  voiceprint_samples: number;
  voiceprint_confidence: number;
  voiceprint_model?: 'wespeaker_v2' | 'dsp_v1' | string;
  meeting_count: number;
  open_commitments: string[];
  last_seen_at: string | null;
}

export interface ActionItem {
  id: string;
  owner: string;
  task: string;
  due_hint: string | null;
  completed: boolean;
  completed_at?: string | null;
  completion_source?: string | null;
  completion_evidence?: string | null;
  completion_app?: string | null;
}

export interface MeetingParticipant {
  speaker_label: string;
  display_name: string;
  person_id: string | null;
  email: string | null;
  is_self: boolean;
  identification_source:
    | 'mic_self'
    | 'voiceprint'
    | 'visual_active_speaker'
    | 'calendar_prior'
    | 'manual'
    | 'unidentified_cluster';
  confidence: number;
  talk_time_ms: number;
}

export interface TranscriptSegment {
  id: string;
  meeting_id: string;
  speaker_label: string;
  speaker_name: string;
  person_id: string | null;
  channel: 'microphone' | 'system';
  start_ms: number;
  end_ms: number;
  text: string;
  confidence: number;
}

export interface ScreenShareFrame {
  id: string;
  meeting_id: string;
  captured_at_ms: number;
  presenter_name: string | null;
  dhash_hex: string;
  image_data_url: string | null;
  ocr_text: string;
  slide_title: string;
}

export interface Meeting {
  id: string;
  title: string;
  calendar_event_id: string | null;
  detected_app: string;
  project_tag: string | null;
  started_at: string;
  ended_at: string | null;
  status: 'scheduled' | 'candidate' | 'live' | 'completed';
  template_id: string;
  prep_brief: string | null;
  calendar_description?: string | null;
  raw_user_notes: string;
  executive_summary: string;
  enhanced_markdown: string;
  action_items: ActionItem[];
  participants: MeetingParticipant[];
  transcript_count: number;
  screenshare_count: number;
  duration_ms?: number | null;
  folder_ids?: string[];
  series_key?: string | null;
}

export interface MeetingTemplate {
  id: string;
  name_de: string;
  name_en: string;
  description_de: string;
  description_en: string;
  icon_key: string;
  sections_prompt: string;
  is_builtin: boolean;
  created_at: string;
}

export interface MeetingFolder {
  id: string;
  name: string;
  color: string;
  description: string;
  auto_series_keys: string[];
  created_at: string;
  meeting_count: number;
}

export interface ChatScope {
  folder_id?: string | null;
  person_id?: string | null;
  meeting_ids?: string[];
}

export interface DictationEntry {
  id: string;
  raw_text: string;
  cleaned_text: string;
  target_app: string;
  duration_ms: number;
  pasted: boolean;
  created_at: string;
  context?: DictationContextInfo | null;
}

export interface DictationContextInfo {
  status: 'applied' | 'blocked' | 'unavailable' | 'off';
  app_category: 'email' | 'work_chat' | 'personal_chat' | 'code_terminal' | 'other';
  style: DictationStyle;
  site?: string | null;
  field_text_used: boolean;
  name_hints: number;
  auto_learn?:
    | 'learned'
    | 'no_correction'
    | 'field_unreadable'
    | 'text_not_found'
    | 'blocked'
    | null;
  /** The entry is a spoken instruction for selected text. */
  edited_selection?: boolean;
}

export interface VoiceTypingStatePayload {
  active: boolean;
  mode: 'system' | 'chat' | string;
  status: string;
  text: string | null;
  target_app: string | null;
  with_screen_context?: boolean;
}

export interface ChatSourceRef {
  kind: string;
  ref_id: string;
  label: string;
  snippet: string;
}

export interface ChatMessage {
  id: string;
  thread_id: string;
  meeting_id: string | null;
  role: 'user' | 'assistant' | string;
  content: string;
  recipe_slug: string | null;
  sources: ChatSourceRef[];
  created_at: string;
}

export interface ChatThreadSummary {
  thread_id: string;
  title: string;
  meeting_id: string | null;
  message_count: number;
  last_message_at: string;
}

export interface MeetingNoteRevision {
  id: string;
  meeting_id: string;
  version_number: number;
  enhanced_markdown: string;
  executive_summary: string;
  template_id: string;
  provider_model: string;
  trigger_kind: 'enhance' | 'rewrite' | 'manual_edit' | 'restore' | string;
  trigger_note: string | null;
  created_at: string;
}

export interface SpeakerMergeRecord {
  id: string;
  meeting_id: string;
  source_label: string;
  target_label: string;
  source_display_name: string;
  target_display_name: string;
  segment_count: number;
  created_at: string;
}

export interface MeetingDetail {
  meeting: Meeting;
  transcript: TranscriptSegment[];
  screenshares: ScreenShareFrame[];
  chat_messages: ChatMessage[];
  note_revisions?: MeetingNoteRevision[];
  speaker_merges?: SpeakerMergeRecord[];
}

export interface ContextSnapshot {
  id: string;
  captured_at: string;
  app_bundle_id: string;
  app_name: string;
  window_title: string;
  browser_url: string | null;
  dwell_ms: number;
  dhash_hex: string;
  extracted_text: string;
  extraction_method: 'accessibility' | 'vision_ocr';
  relevance_score: number;
  project_tag: string | null;
  redacted_secrets_count: number;
  episode_id: string | null;
}

export interface ContextEpisode {
  id: string;
  started_at: string;
  ended_at: string;
  title: string;
  summary: string;
  primary_apps: string[];
  urls: string[];
  project_tag: string | null;
  importance_score: number;
  snapshot_count: number;
}

export interface ClipboardItem {
  id: string;
  captured_at: string;
  source_app: string;
  content_kind: string;
  text_preview: string;
  content_hash: string;
  relevance_score: number;
  project_tag: string | null;
}

export interface Recipe {
  id: string;
  slug: string;
  name_de: string;
  name_en: string;
  description_de: string;
  description_en: string;
  icon_key: string;
  scope: 'single_meeting' | 'multi_meeting' | 'ambient_workspace';
  prompt_template: string;
  preferred_model: string | null;
  is_builtin: boolean;
  is_favorite: boolean;
  usage_count: number;
}

export interface RecipeSchedule {
  id: string;
  recipe_id: string;
  /** Local time of day, `HH:MM`. */
  time: string;
  /** 1 = Monday … 7 = Sunday. */
  weekdays: number[];
  enabled: boolean;
  created_at: string;
  last_run_at: string | null;
  last_status: 'ok' | 'error' | 'running' | null;
  last_error: string | null;
  last_thread_id: string | null;
}

export interface RecipeScheduleView extends RecipeSchedule {
  next_run_at: string | null;
}

export interface PrivacyRule {
  id: string;
  kind: string;
  pattern: string;
  description: string;
  is_enabled: boolean;
  is_builtin: boolean;
}

export interface McpGovernancePolicy {
  enabled: boolean;
  http_port: number;
  allow_live_context: boolean;
  allow_raw_transcripts: boolean;
  allow_screenshare_ocr: boolean;
  allow_clipboard: boolean;
  allow_agent_writeback: boolean;
  max_history_days: number;
}

export interface McpClientConfigSnippets {
  stdio_binary_path: string;
  streamable_http_url: string;
  claude_desktop_json: string;
  cursor_mcp_json: string;
  claude_code_cli: string;
  codex_cli_toml?: string;
  antigravity_cli_json?: string;
}

export interface McpAuditEntry {
  id: string;
  client_name: string;
  transport: string;
  tool_name: string;
  query_summary: string;
  items_returned: number;
  duration_ms: number;
  allowed: boolean;
  created_at: string;
}

export interface CloudSyncSettings {
  enabled: boolean;
  server_url: string;
  allow_insecure_http: boolean;
  sync_interval_secs: number;
  max_history_days: number;
  device_name: string;
  include_meetings: boolean;
  include_transcripts: boolean;
  include_screenshare_ocr: boolean;
  include_tasks: boolean;
  include_persons: boolean;
  include_profile: boolean;
  include_recipes: boolean;
  include_dictations: boolean;
  include_context_snapshots: boolean;
  include_clipboard: boolean;
}

export interface CloudSyncCounts {
  meetings: number;
  transcript_segments: number;
  screenshare_frames: number;
  context_tasks: number;
  persons: number;
  dictations: number;
  context_snapshots: number;
  context_episodes: number;
  clipboard_items: number;
  recipes: number;
  folders: number;
  vocabulary: number;
  learned_preferences: number;
}

export interface CloudSyncStatus {
  state: 'disabled' | 'idle' | 'synced' | 'error' | string;
  last_synced_at: string | null;
  last_attempt_at: string | null;
  last_content_hash: string | null;
  last_server_url: string | null;
  last_payload_bytes: number;
  last_counts: CloudSyncCounts | null;
  last_error: string | null;
}

export interface CloudSyncStateResponse {
  settings: CloudSyncSettings;
  has_sync_token: boolean;
  status: CloudSyncStatus;
  preview_counts: CloudSyncCounts;
  hermes_config_yaml: string;
}

export interface CloudSyncTestResult {
  ok: boolean;
  message: string;
  server_version: string | null;
  has_replica: boolean;
  last_synced_at: string | null;
  latency_ms: number;
}

export interface CloudSyncRunResult {
  ok: boolean;
  skipped: boolean;
  unchanged: boolean;
  compressed_bytes: number;
  raw_bytes: number;
  counts: CloudSyncCounts;
  state: CloudSyncStateResponse;
}

export interface DictationPolishTemplate {
  id: string;
  name: string;
  prompt: string;
}

export interface AiProviderSettings {
  stt_provider: string;
  stt_model: string;
  whisper_model_id: string;
  nemotron_model_id?: string;
  openrouter_stt_model?: string;
  nemotron_post_transcribe?: boolean;
  llm_transcript_polish?: boolean;
  stt_max_chunk_secs: number;
  stt_language?: 'profile' | 'de' | 'en' | 'auto' | string;
  llm_provider: string;
  llm_model: string;
  llm_reasoning_effort?: 'default' | 'low' | 'medium' | 'high' | string;
  chat_llm_provider?: string;
  chat_llm_model?: string;
  embedding_provider: string;
  embedding_model: string;
  ollama_url: string;
  hover_shortcut: string;
  voice_typing_enabled: boolean;
  voice_typing_shortcut: string;
  voice_typing_context_shortcut?: string;
  voice_typing_trigger_mode?: 'toggle' | 'hold' | string;
  voice_typing_hud_detail?: 'minimal' | 'radial' | 'detailed' | string;
  voice_typing_media_behavior?: 'off' | 'duck' | 'mute' | string;
  voice_typing_meeting_mute?: 'off' | 'during_dictation' | 'stay_muted' | string;
  voice_typing_ai_polish: boolean;
  voice_typing_polish_mode?: 'off' | 'local_ollama' | 'router' | string;
  voice_typing_llm_provider?: string;
  voice_typing_llm_model?: string;
  voice_typing_reasoning_effort?: 'default' | 'low' | 'medium' | 'high' | string;
  voice_typing_ollama_model?: string;
  voice_typing_polish_style?: string;
  voice_typing_custom_prompt?: string;
  voice_typing_templates?: DictationPolishTemplate[];
  voice_typing_smart_context?: boolean;
  voice_typing_auto_add_words?: boolean;
  voice_typing_edit_selection?: boolean;
  voice_typing_app_styles?: DictationAppStyles;
  voice_typing_replacements?: DictationReplacement[];
  default_meeting_template_id?: string;
  openai_api_key_set: boolean;
  anthropic_api_key_set: boolean;
  gemini_api_key_set: boolean;
  openrouter_api_key_set: boolean;
  primalabs_api_key_set: boolean;
  deepgram_api_key_set: boolean;
  groq_api_key_set: boolean;
  notify_on_new_versions?: boolean;
  context_tasks_enabled?: boolean;
  context_tasks_mode?: 'hybrid' | 'offline_only' | string;
  context_tasks_strictness?: 'very_strict' | 'balanced' | string;
  context_tasks_auto_accept?: boolean;
  context_tasks_auto_complete?: boolean;
  context_tasks_notify?: boolean;
  context_tasks_sources?: string[];
  custom_llm_endpoints?: CustomLlmEndpoint[];
  /** Provider ids from `COMPAT_LLM_PROVIDERS` with a stored API key (computed by the backend). */
  connected_llm_providers?: string[];
}

export type CustomLlmApiFormat =
  | 'openai_chat_completions'
  | 'openai_responses'
  | 'anthropic_messages';

export interface CustomLlmEndpoint {
  id: string;
  name: string;
  base_url: string;
  api_format: CustomLlmApiFormat | string;
  default_model: string;
  api_key_set: boolean;
}

export interface ContextTask {
  id: string;
  task: string;
  owner: string;
  requester: string | null;
  due_hint: string | null;
  project_tag: string | null;
  status: 'suggested' | 'accepted' | 'completed' | 'dismissed' | string;
  confidence: number;
  direction: string;
  extraction_mode: string;
  rationale: string;
  evidence_quote: string;
  source_kind: string;
  source_app: string;
  source_window_title: string;
  source_url: string | null;
  source_snapshot_id: string | null;
  source_episode_id: string | null;
  fingerprint_hash: string;
  notified_at: string | null;
  created_at: string;
  updated_at: string;
  expires_at: string | null;
  completed_at?: string | null;
  completion_source?: string | null;
  completion_evidence?: string | null;
  completion_app?: string | null;
  has_screenshot?: boolean;
}

export interface RecordingAudioLevel {
  meeting_id: string;
  mic_level: number;
  system_level: number;
  mic_active: boolean;
  system_active: boolean;
  elapsed_secs: number;
  stt_ready: boolean;
  stt_status: string;
  warning: string | null;
}

export interface MemorySearchHit {
  id: string;
  source_kind: string;
  title: string;
  snippet: string;
  timestamp: string;
  score: number;
  project_tag: string | null;
  metadata: Record<string, unknown>;
}

/** Matches in `excerpt` are wrapped in U+0002 / U+0003. */
export interface TextSearchHit {
  doc_id: string;
  source_kind: string;
  title: string;
  excerpt: string;
  timestamp: string;
  metadata: Record<string, unknown>;
}

export interface TrashItem {
  id: string;
  kind: 'meeting' | 'person';
  item_id: string;
  title: string;
  deleted_at: string;
  expires_at: string;
}

export interface ScrubberPreview {
  blocked: boolean;
  block_reason: string | null;
  scrubbed_text: string;
  redacted_secrets_count: number;
  relevance_score: number;
  matched_project: string | null;
}

export interface PrivacyShieldSettings {
  capture_mode: 'all_except_excluded' | 'only_included' | string;
  scrub_secrets_enabled: boolean;
  included_apps: string[];
  included_domains: string[];
}

export interface PrivacyAppEntry {
  id: string;
  name: string;
  bundle_id: string;
  category: string;
  seen_in_context: boolean;
  included: boolean;
  is_custom: boolean;
  rule_id: string | null;
}

export interface PrivacyWebsiteEntry {
  id: string;
  domain: string;
  description: string;
  seen_in_context: boolean;
  included: boolean;
  is_custom: boolean;
  rule_id: string | null;
}

export interface PrivacyShieldState {
  settings: PrivacyShieldSettings;
  apps: PrivacyAppEntry[];
  websites: PrivacyWebsiteEntry[];
  window_rules: PrivacyRule[];
}

export interface GranolaImportFile {
  name: string;
  content_utf8?: string | null;
  content_base64?: string | null;
}

export interface GranolaImportResult {
  imported_meetings: number;
  skipped_duplicates: number;
  imported_segments: number;
  folders_created: number;
  persons_linked: number;
  warnings: string[];
  imported_meeting_ids: string[];
}

export type MediaImportStage =
  | 'converting'
  | 'transcribing'
  | 'summarizing'
  | 'done'
  | 'error'
  | 'cancelled';

export interface MediaImportState {
  /** The meeting exists from the `transcribing` stage on. */
  meeting_id: string;
  file_name: string;
  stage: MediaImportStage;
  /** Progress of the whole import, not of the stage. */
  progress_pct: number;
  error: string | null;
}

export interface GranolaImportProgressPayload {
  stage: string;
  current_meeting: number;
  total_meetings: number;
  imported_meetings: number;
  skipped_duplicates: number;
  imported_segments: number;
  current_title: string | null;
  progress_pct: number;
  message: string;
}

export interface ContextDiagnosticEntry {
  id: string;
  timestamp: string;
  source: 'window' | 'clipboard' | string;
  decision:
    | 'accepted'
    | 'merged_duplicate'
    | 'blocked_by_privacy'
    | 'dropped_as_noise'
    | 'sensor_error'
    | string;
  app_name: string;
  app_bundle_id: string;
  window_title: string | null;
  browser_url: string | null;
  url_status: 'captured' | 'missing_automation_or_unavailable' | 'not_browser' | 'redacted' | string;
  extraction_method: 'accessibility' | 'vision_ocr' | 'none' | string;
  ax_char_count: number;
  final_char_count: number;
  ocr_triggered: boolean;
  ocr_reason: string | null;
  dwell_ms: number;
  relevance_score: number | null;
  redacted_secrets_count: number;
  reason: string;
}

export interface UsageStatsInfo {
  /** False in builds without a counting server, e.g. local development builds. */
  available: boolean;
  enabled: boolean;
  notice_shown: boolean;
}

export interface BootstrapPayload {
  capture_status: CaptureStatus;
  permissions: PermissionStatus;
  telemetry: DaemonTelemetry;
  profile: UserProfile;
  meetings: Meeting[];
  templates: MeetingTemplate[];
  folders: MeetingFolder[];
  dictations: DictationEntry[];
  episodes: ContextEpisode[];
  snapshots: ContextSnapshot[];
  clipboard: ClipboardItem[];
  persons: Person[];
  recipes: Recipe[];
  privacy_rules: PrivacyRule[];
  privacy_shield: PrivacyShieldState;
  vocabulary: VocabularyEntry[];
  learned_preferences: LearnedPreference[];
  calendar_feeds: CalendarFeedConfig[];
  whisper_models: WhisperModelInfo[];
  nemotron_models?: WhisperModelInfo[];
  ollama_models: string[];
  mcp_policy: McpGovernancePolicy;
  mcp_snippets: McpClientConfigSnippets;
  mcp_audit_logs: McpAuditEntry[];
  ai_settings: AiProviderSettings;
  context_tasks?: ContextTask[];
  context_diagnostics?: ContextDiagnosticEntry[];
}

export interface LiveAssistSettings {
  shortcut: string;
  cheat_sheet_shortcut: string;
  hide_while_sharing: boolean;
  /** Empty = same as the chat. */
  llm_provider: string;
  llm_model: string;
}

export interface CheatSheetEntry {
  id: string;
  question: string;
  answer: string;
  points: string[];
  keywords: string[];
  source: string;
  approved: boolean;
}

export interface CheatSheet {
  meeting_id: string;
  entries: CheatSheetEntry[];
  generated_at: string | null;
}

export type ScreenShareState = 'not_sharing' | 'sharing' | 'unknown';

export interface LiveAssistState {
  run_id: number;
  visible: boolean;
  meeting_id: string | null;
  phase: 'idle' | 'listening' | 'answering' | 'done' | 'no_question' | 'error';
  text: string;
  sources: Array<{ tag: string; label: string }>;
  verified: CheatSheetEntry | null;
  error: string | null;
  blocked: ScreenShareState | null;
  first_text_ms: number | null;
}

export interface CheatSheetOverlayState {
  visible: boolean;
  meeting_id: string | null;
  entries: CheatSheetEntry[];
  matched_id: string | null;
  blocked: ScreenShareState | null;
}

export type BacktextRealtimeEvent =
  | { event: 'live_assist_updated'; payload: LiveAssistState }
  | { event: 'cheat_sheet_overlay_updated'; payload: CheatSheetOverlayState }
  | {
      event: 'chat_stream_delta';
      payload: { thread_id: string; message_id: string; delta: string; done: boolean };
    }
  | { event: 'daemon_telemetry_updated'; payload: DaemonTelemetry }
  | { event: 'context_diagnostic_logged'; payload: ContextDiagnosticEntry }
  | { event: 'context_task_updated'; payload: ContextTask }
  | {
      event: 'model_download_progress';
      payload: { model_id: string; progress_pct: number; installed: boolean; error: string | null };
    }
  | { event: 'update_install_progress'; payload: UpdateInstallProgressPayload }
  | { event: 'media_import_progress'; payload: MediaImportState }
  | { event: 'granola_import_progress'; payload: GranolaImportProgressPayload }
  | { event: 'calendar_synced'; payload: { imported_count: number } }
  | { event: 'recipe_schedule_updated'; payload: { schedule_id: string } }
  | { event: 'capture_status_changed'; payload: CaptureStatus }
  | { event: 'recording_audio_level'; payload: RecordingAudioLevel }
  | { event: 'transcript_segment_added'; payload: TranscriptSegment }
  | { event: 'screen_share_captured'; payload: ScreenShareFrame }
  | {
      event: 'participant_updated';
      payload: { meeting_id: string; participant: MeetingParticipant };
    }
  | { event: 'meeting_summarized'; payload: { meeting_id: string; executive_summary: string } }
  | {
      event: 'meeting_action_item_deleted';
      payload: { meeting_id: string; action_id: string };
    }
  | { event: 'voice_typing_state_changed'; payload: VoiceTypingStatePayload }
  | { event: 'voice_typing_audio_level'; payload: { level: number } }
  | { event: 'dictation_word_auto_added'; payload: DictationWordAutoAddedPayload }
  | {
      event: 'meeting_notes_updated';
      payload: { meeting_id: string; enhanced_markdown: string };
    }
  | { event: string; payload: unknown };
