import type {
  ActionItem,
  AiProviderSettings,
  BootstrapPayload,
  CalendarFeedConfig,
  CaptureStatus,
  ChatMessage,
  ChatScope,
  ChatThreadSummary,
  CheatSheet,
  CheatSheetOverlayState,
  CloudSyncRunResult,
  CloudSyncSettings,
  CloudSyncStateResponse,
  CloudSyncTestResult,
  ContextDiagnosticEntry,
  ContextTask,
  DaemonTelemetry,
  DictationEntry,
  GranolaImportFile,
  GranolaImportResult,
  Language,
  LearnedPreference,
  LiveAssistSettings,
  LiveAssistState,
  McpAuditEntry,
  McpGovernancePolicy,
  MediaImportState,
  Meeting,
  MeetingDetail,
  MeetingFolder,
  MeetingTemplate,
  MemorySearchHit,
  NeuralVoiceprintModelStatus,
  PermissionStatus,
  Person,
  PrivacyRule,
  PrivacyShieldState,
  ProviderTestResult,
  Recipe,
  RecipeScheduleView,
  ScrubberPreview,
  TextSearchHit,
  TrashItem,
  UpdateCheckResult,
  UsageStatsInfo,
  UserProfile,
  VocabularyEntry,
  VocabularyUpsert,
  WhisperModelInfo,
} from '../types';

export type EmptyRpcArgs = Record<never, never>;

export interface MeetingTemplateSaveInput {
  id?: string;
  name_de: string;
  name_en?: string;
  description_de?: string;
  description_en?: string;
  icon_key?: string;
  sections_prompt: string;
}

export interface MeetingFolderSaveInput {
  id?: string;
  name: string;
  color: string;
  description?: string;
  auto_series_keys?: string[];
}

export interface EnhancedMeetingOutput {
  executive_summary: string;
  enhanced_markdown: string;
  action_items: ActionItem[];
  model?: string;
}

export interface PrivacyShieldMutationResult {
  privacy_shield: PrivacyShieldState;
  privacy_rules: PrivacyRule[];
}

export interface RpcContract {
  get_bootstrap: { args: EmptyRpcArgs; result: BootstrapPayload };
  get_daemon_telemetry: { args: EmptyRpcArgs; result: DaemonTelemetry };
  check_permissions: { args: EmptyRpcArgs; result: PermissionStatus };
  request_permission: { args: { kind: string }; result: PermissionStatus };
  open_permission_settings: { args: { kind: string }; result: { ok: boolean } };
  clear_demo_data: { args: EmptyRpcArgs; result: { removed: number } };
  set_capture_pause: {
    args: { minutes: number | null; reason?: string | null };
    result: CaptureStatus;
  };
  get_meeting_detail: { args: { meetingId: string }; result: MeetingDetail | null };
  start_live_meeting: {
    args: { existingMeetingId?: string; title?: string; detectedApp?: string };
    result: MeetingDetail;
  };
  simulate_live_meeting_activity: { args: { meetingId: string }; result: MeetingDetail };
  capture_real_dual_audio_turn: {
    args: { meetingId: string; durationSecs?: number };
    result: MeetingDetail;
  };
  stop_and_summarize_meeting: { args: { meetingId: string }; result: MeetingDetail };
  update_meeting_notes: {
    args: { meetingId: string; rawNotes: string };
    result: { ok: boolean };
  };
  update_meeting_enhanced_notes: {
    args: { meetingId: string; enhancedMarkdown: string };
    result: MeetingDetail | null;
  };
  restore_meeting_note_revision: {
    args: { meetingId: string; revisionId: string };
    result: MeetingDetail | null;
  };
  set_meeting_template: {
    args: { meetingId: string; templateId: string; regenerate?: boolean };
    result: { detail: MeetingDetail | null; meetings: Meeting[] };
  };
  rewrite_meeting_notes: {
    args: { meetingId: string; instruction?: string };
    result: MeetingDetail | null;
  };
  save_meeting_template: {
    args: { template: MeetingTemplateSaveInput };
    result: MeetingTemplate[];
  };
  delete_meeting_template: { args: { id: string }; result: MeetingTemplate[] };
  reset_meeting_template: { args: { id: string }; result: MeetingTemplate[] };
  save_meeting_folder: {
    args: { folder: MeetingFolderSaveInput };
    result: MeetingFolder[];
  };
  delete_meeting_folder: {
    args: { id: string };
    result: { folders: MeetingFolder[]; meetings: Meeting[] };
  };
  set_meeting_folders: {
    args: { meetingId: string; folderIds: string[] };
    result: { detail: MeetingDetail | null; folders: MeetingFolder[]; meetings: Meeting[] };
  };
  add_meetings_to_folder: {
    args: { meetingIds: string[]; folderId: string };
    result: { folders: MeetingFolder[]; meetings: Meeting[] };
  };
  add_series_auto_folder: {
    args: { folderId: string; seriesKey: string };
    result: { folders: MeetingFolder[]; meetings: Meeting[] };
  };
  update_meeting_title: {
    args: { meetingId: string; title: string };
    result: MeetingDetail | null;
  };
  delete_meeting: {
    args: { meetingId: string };
    result: { trash_item: TrashItem | null; meetings: Meeting[] };
  };
  enhance_meeting: { args: { meetingId: string }; result: EnhancedMeetingOutput };
  toggle_action_item: {
    args: { meetingId: string; actionId: string };
    result: MeetingDetail;
  };
  edit_action_item: {
    args: {
      meetingId: string;
      actionId: string;
      task: string;
      dueHint: string | null;
      owner: string;
    };
    result: MeetingDetail;
  };
  delete_action_item: {
    args: { meetingId: string; actionId: string };
    result: MeetingDetail;
  };
  assign_speaker: {
    args: {
      meetingId: string;
      speakerLabel: string;
      personName: string;
      email?: string | null;
      company?: string | null;
    };
    result: MeetingDetail | null;
  };
  merge_meeting_speakers: {
    args: { meetingId: string; sourceSpeakerLabel: string; targetSpeakerLabel: string };
    result: { detail: MeetingDetail | null; persons: Person[] };
  };
  undo_speaker_merge: {
    args: { meetingId: string; mergeId: string };
    result: { detail: MeetingDetail | null; persons: Person[] };
  };
  reassign_transcript_segments_speaker: {
    args: {
      meetingId: string;
      segmentIds: string[];
      personName?: string;
      email?: string;
      company?: string;
      targetSpeakerLabel?: string;
    };
    result: { detail: MeetingDetail | null; persons: Person[] };
  };
  capture_meeting_screenshare: {
    args: { meetingId: string; preferredApp?: string };
    result: { captured: boolean; detail: MeetingDetail | null };
  };
  delete_screenshare_frame: {
    args: { meetingId: string; frameId: string };
    result: MeetingDetail | null;
  };
  add_meeting_participant: {
    args: {
      meetingId: string;
      displayName: string;
      email?: string;
      company?: string;
      personId?: string;
    };
    result: { detail: MeetingDetail | null; persons: Person[] };
  };
  remove_meeting_participant: {
    args: { meetingId: string; speakerLabel: string };
    result: MeetingDetail | null;
  };
  upsert_person: {
    args: {
      id?: string;
      fullName: string;
      email?: string | null;
      company?: string | null;
      roleNotes?: string;
    };
    result: Person[];
  };
  reset_person_voiceprint: { args: { personId: string }; result: Person[] };
  delete_person: {
    args: { personId: string };
    result: { trash_item: TrashItem | null; persons: Person[] };
  };
  get_live_assist_state: {
    args: EmptyRpcArgs;
    result: { answer: LiveAssistState; cheat_sheet: CheatSheetOverlayState; language: Language };
  };
  start_live_assist: { args: { force_ai?: boolean }; result: { started: boolean } };
  close_live_assist: { args: EmptyRpcArgs; result: { closed: boolean } };
  toggle_cheat_sheet_overlay: {
    args: { meeting_id?: string };
    result: CheatSheetOverlayState;
  };
  get_cheat_sheet: { args: { meeting_id: string }; result: CheatSheet };
  save_cheat_sheet: { args: { sheet: CheatSheet }; result: CheatSheet };
  generate_cheat_sheet: { args: { meeting_id: string }; result: CheatSheet };
  get_live_assist_settings: { args: EmptyRpcArgs; result: LiveAssistSettings };
  save_live_assist_settings: {
    args: { settings: LiveAssistSettings };
    result: LiveAssistSettings;
  };
  list_trash: { args: EmptyRpcArgs; result: TrashItem[] };
  restore_trash_item: {
    args: { id: string };
    result: { restored: boolean; meetings: Meeting[]; persons: Person[]; trash: TrashItem[] };
  };
  delete_trash_item: { args: { id: string }; result: TrashItem[] };
  empty_trash: { args: EmptyRpcArgs; result: TrashItem[] };
  run_chat_or_recipe: {
    args: {
      meetingId?: string;
      input: string;
      recipeSlug?: string;
      threadId?: string;
      scope?: ChatScope;
    };
    result: ChatMessage;
  };
  toggle_voice_typing: {
    args: { mode?: 'system' | 'chat' | string; withScreenContext?: boolean };
    result: {
      active: boolean;
      with_screen_context?: boolean;
      entry?: DictationEntry;
      dictations?: DictationEntry[];
    };
  };
  set_dictation_session_template: {
    args: {
      templateId: string | null;
      page?: number;
      source?: 'pointer' | 'click' | 'wheel';
      pageOnly?: boolean;
    };
    result: { ok: boolean };
  };
  cancel_dictation: { args: EmptyRpcArgs; result: { cancelled: boolean } };
  get_ai_settings: { args: EmptyRpcArgs; result: AiProviderSettings };
  get_chat_messages: { args: { threadId?: string }; result: ChatMessage[] };
  list_chat_threads: { args: { limit?: number }; result: ChatThreadSummary[] };
  delete_chat_thread: { args: { threadId: string }; result: ChatThreadSummary[] };
  save_recipe: { args: { recipe: Recipe }; result: Recipe[] };
  delete_recipe: { args: { id: string }; result: Recipe[] };
  list_recipe_schedules: { args: EmptyRpcArgs; result: RecipeScheduleView[] };
  save_recipe_schedule: {
    args: {
      schedule: {
        id?: string;
        recipe_id: string;
        time: string;
        weekdays: number[];
        enabled: boolean;
      };
    };
    result: RecipeScheduleView[];
  };
  delete_recipe_schedule: { args: { id: string }; result: RecipeScheduleView[] };
  run_recipe_schedule_now: { args: { id: string }; result: { thread_id: string } };
  search_memory: {
    args: { query: string; sourceKind?: string; project?: string };
    result: MemorySearchHit[];
  };
  search_text: {
    args: { query: string; sourceKinds?: string[]; limit?: number };
    result: TextSearchHit[];
  };
  get_company_logos_enabled: { args: EmptyRpcArgs; result: { enabled: boolean } };
  set_company_logos_enabled: { args: { enabled: boolean }; result: { enabled: boolean } };
  capture_ambient_sample: {
    args: {
      appName: string;
      windowTitle: string;
      browserUrl?: string;
      visibleText: string;
      clipboardText?: string;
    };
    result: unknown;
  };
  preview_privacy_filter: {
    args: { appName: string; windowTitle: string; browserUrl?: string; rawText: string };
    result: ScrubberPreview;
  };
  purge_recent_context: { args: { minutes?: number }; result: { deleted: number } };
  list_context_diagnostics: { args: EmptyRpcArgs; result: ContextDiagnosticEntry[] };
  clear_context_diagnostics: { args: EmptyRpcArgs; result: { cleared: boolean } };
  save_user_profile: { args: { profile: UserProfile }; result: UserProfile };
  enroll_self_voiceprint: { args: { durationSecs?: number }; result: UserProfile };
  get_neural_voiceprint_status: { args: EmptyRpcArgs; result: NeuralVoiceprintModelStatus };
  download_neural_voiceprint_models: {
    args: EmptyRpcArgs;
    result: NeuralVoiceprintModelStatus;
  };
  set_api_key: { args: { provider: string; apiKey: string }; result: AiProviderSettings };
  delete_api_key: { args: { provider: string }; result: AiProviderSettings };
  test_provider_connection: { args: { provider: string }; result: ProviderTestResult };
  list_provider_models: { args: { provider: string }; result: string[] };
  set_hover_shortcut: {
    args: { shortcut: string };
    result: { shortcut: string; display: string };
  };
  set_voice_typing_shortcut: {
    args: { shortcut: string };
    result: { shortcut: string; display: string };
  };
  set_voice_typing_context_shortcut: {
    args: { shortcut: string };
    result: { shortcut: string; display: string };
  };
  set_voice_typing_trigger_mode: {
    args: { mode: 'toggle' | 'hold' | string };
    result: { mode: string };
  };
  set_hide_dock_icon: {
    args: { hidden: boolean };
    result: { hidden: boolean };
  };
  get_usage_stats: { args: EmptyRpcArgs; result: UsageStatsInfo };
  set_usage_stats_enabled: { args: { enabled: boolean }; result: UsageStatsInfo };
  list_ollama_models: { args: EmptyRpcArgs; result: string[] };
  list_whisper_models: { args: EmptyRpcArgs; result: WhisperModelInfo[] };
  download_whisper_model: { args: { modelId?: string }; result: WhisperModelInfo };
  list_nemotron_models: { args: EmptyRpcArgs; result: WhisperModelInfo[] };
  download_nemotron_model: { args: { modelId?: string }; result: WhisperModelInfo };
  delete_nemotron_model: { args: { modelId: string }; result: WhisperModelInfo[] };
  refresh_stt_model_catalog: { args: EmptyRpcArgs; result: WhisperModelInfo[] };
  list_crispasr_backends: { args: EmptyRpcArgs; result: string[] };
  add_custom_gguf_model: {
    args: { source: string; name?: string | null; backend?: string | null };
    result: { model: WhisperModelInfo; models: WhisperModelInfo[] };
  };
  remove_custom_gguf_model: {
    args: { modelId: string };
    result: WhisperModelInfo[];
  };
  sync_calendars: {
    args: EmptyRpcArgs;
    result: { imported: number; meetings: Meeting[]; feeds: CalendarFeedConfig[] };
  };
  add_calendar_feed: {
    args: { name?: string; icsUrl: string };
    result: CalendarFeedConfig[];
  };
  delete_calendar_feed: { args: { id: string }; result: CalendarFeedConfig[] };
  check_for_updates: { args: EmptyRpcArgs; result: UpdateCheckResult };
  install_update: { args: { downloadUrl: string; assetName?: string | null }; result: unknown };
  setup_persistent_signing: {
    args: EmptyRpcArgs;
    result: { result: unknown; telemetry: DaemonTelemetry };
  };
  upsert_vocabulary: {
    args: VocabularyUpsert;
    result: VocabularyEntry[];
  };
  undo_auto_added_vocabulary: {
    args: { entryId: string; term?: string; addedMisspellingOnly?: string | null };
    result: VocabularyEntry[];
  };
  delete_vocabulary: { args: { id: string }; result: VocabularyEntry[] };
  toggle_learned_preference: {
    args: { id: string; isActive: boolean };
    result: LearnedPreference[];
  };
  add_learned_preference: {
    args: { category?: string; factText: string };
    result: LearnedPreference[];
  };
  delete_learned_preference: { args: { id: string }; result: LearnedPreference[] };
  prune_expired_calendar_meetings: {
    args: { graceMinutes?: number };
    result: { pruned: string[]; meetings: Meeting[] };
  };
  toggle_privacy_rule: { args: { id: string; isEnabled: boolean }; result: PrivacyRule[] };
  upsert_privacy_rule: {
    args: { kind: string; pattern: string; description?: string };
    result: PrivacyRule[];
  };
  delete_privacy_rule: { args: { id: string }; result: PrivacyRule[] };
  get_privacy_shield_state: { args: EmptyRpcArgs; result: PrivacyShieldState };
  save_privacy_shield_settings: {
    args: { captureMode?: 'all_except_excluded' | 'only_included' | string; scrubSecretsEnabled?: boolean };
    result: PrivacyShieldMutationResult;
  };
  set_privacy_app_included: {
    args: { name: string; bundleId: string; included: boolean };
    result: PrivacyShieldMutationResult;
  };
  set_privacy_website_included: {
    args: { domain: string; included: boolean };
    result: PrivacyShieldMutationResult;
  };
  add_privacy_app: {
    args: { name: string; bundleId?: string | null; included?: boolean };
    result: PrivacyShieldMutationResult;
  };
  add_privacy_website: {
    args: { domain: string; included?: boolean };
    result: PrivacyShieldMutationResult;
  };
  remove_privacy_custom_item: {
    args: { kind: 'app' | 'website' | string; ruleId?: string | null; identifier: string };
    result: PrivacyShieldMutationResult;
  };
  import_granola_files: {
    args: { files: GranolaImportFile[]; targetFolderId?: string | null };
    result: {
      result: GranolaImportResult;
      meetings: Meeting[];
      folders: MeetingFolder[];
      persons: Person[];
    };
  };
  import_local_granola_cache: {
    args: { targetFolderId?: string | null };
    result: {
      result: GranolaImportResult;
      meetings: Meeting[];
      folders: MeetingFolder[];
      persons: Person[];
    };
  };
  save_mcp_policy: { args: { policy: McpGovernancePolicy }; result: McpGovernancePolicy };
  get_cloud_sync_state: { args: EmptyRpcArgs; result: CloudSyncStateResponse };
  save_cloud_sync_settings: {
    args: { settings: CloudSyncSettings; syncToken?: string; clearSyncToken?: boolean };
    result: CloudSyncStateResponse;
  };
  test_cloud_sync_connection: {
    args: { serverUrl?: string; allowInsecureHttp?: boolean; syncToken?: string };
    result: CloudSyncTestResult;
  };
  trigger_cloud_sync_now: { args: { force?: boolean }; result: CloudSyncRunResult };
  purge_cloud_sync_remote: { args: EmptyRpcArgs; result: CloudSyncStateResponse };
  save_ai_settings: { args: { settings: AiProviderSettings }; result: AiProviderSettings };
  set_voice_typing_polish: {
    args: { mode?: string; style?: string };
    result: AiProviderSettings;
  };
  invoke_mcp_inspector: {
    args: { toolName: string; arguments?: Record<string, unknown>; clientName?: string };
    result: { result: unknown; audit_logs: McpAuditEntry[] };
  };
  list_context_tasks: {
    args: { status?: string; limit?: number };
    result: ContextTask[];
  };
  update_context_task_status: {
    args: { id: string; status: string };
    result: ContextTask[];
  };
  create_manual_task: {
    args: {
      task: string;
      dueDate?: string | null;
      owner?: string | null;
      projectTag?: string | null;
    };
    result: ContextTask;
  };
  edit_context_task: {
    args: {
      id: string;
      task: string;
      dueHint: string | null;
      owner: string;
      projectTag: string | null;
    };
    result: ContextTask;
  };
  delete_context_task: {
    args: { id: string };
    result: ContextTask[];
  };
  scan_context_tasks_now: {
    args: EmptyRpcArgs;
    result: {
      created: ContextTask[];
      completed_count?: number;
      tasks: ContextTask[];
      meetings?: Meeting[];
    };
  };
  refresh_meeting_prep_brief: {
    args: { meetingId: string };
    result: MeetingDetail | null;
  };
  upsert_custom_llm_endpoint: {
    args: {
      id?: string;
      name: string;
      baseUrl: string;
      apiFormat: string;
      defaultModel?: string;
      apiKey?: string;
      clearApiKey?: boolean;
    };
    result: AiProviderSettings;
  };
  delete_custom_llm_endpoint: {
    args: { id: string };
    result: AiProviderSettings;
  };
  purge_expired_context_tasks: {
    args: EmptyRpcArgs;
    result: { purged: number; tasks: ContextTask[] };
  };
  get_context_task_screenshot: {
    args: { id: string };
    result: { image_data_url: string | null };
  };
  start_media_import: {
    args: { path: string };
    result: { meeting_id: string };
  };
  cancel_media_import: {
    args: EmptyRpcArgs;
    result: { cancelled: boolean };
  };
  get_media_import: {
    args: EmptyRpcArgs;
    result: MediaImportState | null;
  };
  cancel_ai_run: {
    args: { scope?: 'chat' | 'meeting' | 'all' | string; targetId?: string | null };
    result: { cancelled: boolean };
  };
  get_company_favicons: {
    args: { domains: string[] };
    result: { icons: Record<string, string | null> };
  };
}

export type RpcCommand = keyof RpcContract;
export type RpcArgs<K extends RpcCommand> = RpcContract[K]['args'];
export type RpcResult<K extends RpcCommand> = RpcContract[K]['result'];

type HasRequiredKey<T> = {
  [P in keyof T]-?: EmptyRpcArgs extends Pick<T, P> ? never : P;
}[keyof T] extends never
  ? false
  : true;

export type RpcArgsTuple<K extends RpcCommand> = keyof RpcArgs<K> extends never
  ? [args?: EmptyRpcArgs]
  : HasRequiredKey<RpcArgs<K>> extends true
    ? [args: RpcArgs<K>]
    : [args?: RpcArgs<K>];
