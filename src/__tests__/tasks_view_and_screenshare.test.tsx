import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TasksView } from '../views/TasksView';
import { MeetingWorkspace } from '../views/MeetingWorkspace';
import { SettingsView } from '../views/SettingsView';
import { buildUnifiedTasks, filterUnifiedTasks } from '../lib/tasksViewModel';
import type {
  AiProviderSettings,
  ContextTask,
  DaemonTelemetry,
  Meeting,
  MeetingDetail,
  PermissionStatus,
  PrivacyShieldState,
  UserProfile,
} from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let mountedRoot: ReturnType<typeof createRoot> | null = null;
let mountedContainer: HTMLDivElement | null = null;

function mount(node: React.ReactNode): HTMLDivElement {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  mountedRoot = root;
  mountedContainer = container;
  return container;
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

afterEach(() => {
  if (mountedRoot) {
    act(() => {
      mountedRoot!.unmount();
    });
    mountedRoot = null;
  }
  if (mountedContainer) {
    mountedContainer.remove();
    mountedContainer = null;
  }
});

const baseProfile: UserProfile = {
  id: 'prof_1',
  display_name: 'Luka Asceric',
  email: 'luka@example.com',
  role: 'Lead',
  organization: 'backtext',
  ui_language: 'de',
  preferred_output_language: 'de',
  writing_style: 'concise',
  tone_instructions: '',
  active_projects: [],
  has_self_voiceprint: false,
  auto_record_meetings: true,
  consent_reminder_enabled: true,
  retention_days: 90,
  updated_at: '2026-12-15T10:00:00Z',
};

const basePerms: PermissionStatus = {
  platform: 'macos',
  accessibility_granted: true,
  screen_capture_granted: true,
  microphone_granted: true,
  calendar_granted: true,
  idle_seconds: 0,
  screen_locked: false,
};

const baseTelemetry: DaemonTelemetry = {
  loop_running: true,
  poll_interval_secs: 4,
  ticks_processed: 10,
  snapshots_accepted: 3,
  snapshots_filtered: 2,
  last_window_app: null,
  last_window_title: null,
  last_tick_at: null,
  meeting_detector_phase: 'idle',
  db_encrypted: true,
  keychain_backend: 'keychain',
  autostart_enabled: false,
  global_shortcut: 'Option+Space',
  voice_typing_shortcut: 'Fn',
  voice_typing_context_shortcut: 'Option+Shift+C',
  voice_typing_trigger_mode: 'hold',
  demo_data_present: false,
  whisper_cli_detected: false,
  whisper_server_detected: false,
  crispasr_detected: true,
  speakrs_detected: true,
  neural_voiceprints_ready: false,
  neural_voiceprint_backend: 'coreml',
  persistent_signing_ready: true,
  claude_cli_detected: false,
  codex_cli_detected: false,
  antigravity_cli_detected: false,
  local_granola_cache_detected: false,
};

const baseAi: AiProviderSettings = {
  stt_provider: 'local_nemotron',
  stt_model: '',
  whisper_model_id: '',
  nemotron_model_id: 'cohere-transcribe-2',
  nemotron_post_transcribe: false,
  llm_transcript_polish: false,
  stt_max_chunk_secs: 20,
  stt_language: 'de',
  llm_provider: 'hybrid_auto',
  llm_model: 'default',
  embedding_provider: 'local_hybrid',
  embedding_model: 'default',
  ollama_url: 'http://localhost:11434',
  hover_shortcut: 'Alt+Space',
  voice_typing_enabled: true,
  voice_typing_shortcut: 'Fn',
  voice_typing_ai_polish: true,
  openai_api_key_set: false,
  anthropic_api_key_set: false,
  gemini_api_key_set: false,
  openrouter_api_key_set: false,
  primalabs_api_key_set: false,
  deepgram_api_key_set: false,
  groq_api_key_set: false,
  context_tasks_enabled: true,
  context_tasks_mode: 'hybrid',
  context_tasks_strictness: 'very_strict',
  context_tasks_auto_accept: false,
  context_tasks_auto_complete: false,
  context_tasks_notify: true,
  context_tasks_sources: ['email', 'chat', 'issue', 'doc', 'dictation'],
};

const basePrivacy: PrivacyShieldState = {
  settings: {
    capture_mode: 'all_except_excluded',
    scrub_secrets_enabled: true,
    included_apps: [],
    included_domains: [],
  },
  apps: [],
  websites: [],
  window_rules: [],
};

const sampleMeeting: Meeting = {
  id: 'mtg_1',
  title: 'Q1 Roadmap Review',
  calendar_event_id: null,
  detected_app: 'Microsoft Teams',
  project_tag: 'Roadmap',
  started_at: '2026-12-15T10:00:00Z',
  ended_at: '2026-12-15T10:30:00Z',
  status: 'completed',
  template_id: 'general',
  prep_brief: null,
  raw_user_notes: '',
  executive_summary: 'Summary',
  enhanced_markdown: '### Summary',
  action_items: [
    {
      id: 'ai_1',
      owner: 'Luka Asceric',
      task: 'Budget-Freigabe einholen',
      due_hint: 'Freitag',
      completed: false,
    },
    {
      id: 'ai_2',
      owner: 'Luka Asceric',
      task: 'Angebot an Max senden',
      due_hint: null,
      completed: true,
      completed_at: '2026-12-15T12:00:00Z',
      completion_source: 'context_auto',
      completion_evidence: 'ich habe das Angebot gerade verschickt',
      completion_app: 'Outlook',
    },
  ],
  participants: [],
  transcript_count: 0,
  screenshare_count: 2,
};

const sampleContextTasks: ContextTask[] = [
  {
    id: 'ct_open',
    task: 'PR #42 reviewen',
    owner: 'Luka Asceric',
    requester: 'Clara',
    due_hint: 'Heute',
    project_tag: 'backtext',
    status: 'accepted',
    confidence: 0.93,
    direction: 'direct_request_to_me',
    extraction_mode: 'hybrid_llm',
    rationale: 'Direkte Review-Bitte in GitHub',
    evidence_quote: 'Kannst du bitte PR #42 heute reviewen?',
    source_kind: 'issue',
    source_app: 'Firefox',
    source_window_title: 'PR #42 — GitHub',
    source_url: 'https://github.com/LukaAsceric/backtext/pull/42',
    source_snapshot_id: 'snap_1',
    source_episode_id: null,
    fingerprint_hash: 'abc',
    notified_at: null,
    created_at: '2026-12-15T09:00:00Z',
    updated_at: '2026-12-15T09:05:00Z',
    expires_at: null,
  },
  {
    id: 'ct_sug',
    task: 'Vertragsentwurf kommentieren',
    owner: 'Luka Asceric',
    requester: 'Anna',
    due_hint: 'Morgen',
    project_tag: 'Legal',
    status: 'suggested',
    confidence: 0.89,
    direction: 'direct_request_to_me',
    extraction_mode: 'offline_rules',
    rationale: 'Klare Bitte per Mail',
    evidence_quote: 'Bitte kommentiere den Vertragsentwurf bis morgen.',
    source_kind: 'email',
    source_app: 'Outlook',
    source_window_title: 'Vertrag Q1',
    source_url: null,
    source_snapshot_id: 'snap_2',
    source_episode_id: null,
    fingerprint_hash: 'def',
    notified_at: null,
    created_at: '2026-12-15T11:00:00Z',
    updated_at: '2026-12-15T11:00:00Z',
    expires_at: '2026-12-22T11:00:00Z',
  },
];

describe('TasksView & unified task view model', () => {
  it('aggregates and filters meeting and context tasks accurately', () => {
    const all = buildUnifiedTasks([sampleMeeting], sampleContextTasks);
    expect(all).toHaveLength(4);
    expect(filterUnifiedTasks(all, 'open', 'all', '')).toHaveLength(2);
    expect(filterUnifiedTasks(all, 'open', 'meeting', '')).toHaveLength(1);
    expect(filterUnifiedTasks(all, 'suggested', 'context', '')).toHaveLength(1);
    expect(filterUnifiedTasks(all, 'completed', 'all', 'verschickt')).toHaveLength(1);
  });

  it('shows provenance detail, auto-complete proof, lazy dismissed list, and quick actions', async () => {
    const onToggleMeeting = vi.fn().mockResolvedValue(undefined);
    const onUpdateCtx = vi.fn().mockResolvedValue(undefined);
    const onDeleteCtx = vi.fn().mockResolvedValue(undefined);
    const onLoadDismissed = vi.fn().mockResolvedValue([
      {
        ...sampleContextTasks[1],
        id: 'ct_dis',
        task: 'Alte verworfene Aufgabe',
        status: 'dismissed',
      },
    ]);

    const container = mount(
      <TasksView
        lang="de"
        meetings={[sampleMeeting]}
        contextTasks={sampleContextTasks}
        onToggleMeetingActionItem={onToggleMeeting}
        onUpdateContextTaskStatus={onUpdateCtx}
        onDeleteContextTask={onDeleteCtx}
        onLoadDismissedContextTasks={onLoadDismissed}
        onScanContextTasks={vi.fn().mockResolvedValue({ created: 0, completed: 1 })}
        onOpenMeeting={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    expect(container.textContent).toContain('Budget-Freigabe einholen');
    expect(container.textContent).toContain('PR #42 reviewen');

    // Select context task and verify evidence quote + safe URL link
    const ctxRow = container.querySelector('[data-task-key="ctx:ct_open"]') as HTMLElement;
    expect(ctxRow).toBeTruthy();
    act(() => {
      ctxRow.click();
    });
    expect(container.textContent).toContain('Kannst du bitte PR #42 heute reviewen?');
    const link = container.querySelector('a.tasks-safe-link') as HTMLAnchorElement;
    expect(link?.getAttribute('href')).toBe('https://github.com/LukaAsceric/backtext/pull/42');

    // Completed tab displays Auto-erledigt badge & completion evidence
    act(() => {
      (container.querySelector('#tasks-filter-completed') as HTMLButtonElement).click();
    });
    expect(container.textContent).toContain('Auto-erledigt');
    expect(container.textContent).toContain('ich habe das Angebot gerade verschickt');

    // Reopen meeting action item calls toggle handler
    act(() => {
      (container.querySelector('#task-detail-reopen-btn') as HTMLButtonElement).click();
    });
    await flushMicrotasks();
    expect(onToggleMeeting).toHaveBeenCalledWith('mtg_1', 'ai_2');

    // Suggestions tab accepts suggestion
    act(() => {
      (container.querySelector('#tasks-filter-suggested') as HTMLButtonElement).click();
    });
    act(() => {
      (container.querySelector('#task-detail-accept-btn') as HTMLButtonElement).click();
    });
    await flushMicrotasks();
    expect(onUpdateCtx).toHaveBeenCalledWith('ct_sug', 'accepted');

    // Dismissed tab lazily loads dismissed context tasks
    act(() => {
      (container.querySelector('#tasks-filter-dismissed') as HTMLButtonElement).click();
    });
    await flushMicrotasks();
    expect(onLoadDismissed).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain('Alte verworfene Aufgabe');
  });
});

describe('MeetingWorkspace Screen-Captures tab', () => {
  it('hides inline OCR text and opens/navigates/closes lightbox viewer', () => {
    const detail: MeetingDetail = {
      meeting: sampleMeeting,
      transcript: [],
      screenshares: [
        {
          id: 'fr_1',
          meeting_id: 'mtg_1',
          captured_at_ms: 10000,
          presenter_name: 'Geteilter Bildschirm — Anna',
          dhash_hex: '0011223344556677',
          image_data_url: 'data:image/jpeg;base64,aGVsbG8=',
          ocr_text: 'SECRET_INLINE_OCR_SHOULD_BE_HIDDEN',
          slide_title: 'Slide One Title',
        },
        {
          id: 'fr_2',
          meeting_id: 'mtg_1',
          captured_at_ms: 25000,
          presenter_name: 'Eigene Freigabe — Keynote',
          dhash_hex: '7766554433221100',
          image_data_url: 'data:image/jpeg;base64,d29ybGQ=',
          ocr_text: 'SECOND_OCR_TEXT_HIDDEN',
          slide_title: 'Slide Two Title',
        },
      ],
      chat_messages: [],
      note_revisions: [],
      speaker_merges: [],
    };

    const container = mount(
      <MeetingWorkspace
        lang="de"
        platform="macos"
        contentWidth="standard"
        meetings={[sampleMeeting]}
        templates={[]}
        defaultTemplateId="general"
        folders={[]}
        persons={[]}
        selectedDetail={detail}
        recordingLevel={null}
        jumpToTranscriptSignal={null}
        busy={false}
        navCollapsed={false}
        onSetNavCollapsed={vi.fn()}
        onSelectMeeting={vi.fn().mockResolvedValue(undefined)}
        onStartAdhocMeeting={vi.fn().mockResolvedValue(undefined)}
        onStartScheduledMeeting={vi.fn().mockResolvedValue(undefined)}
        onDeleteMeeting={vi.fn().mockResolvedValue(undefined)}
        onRenameMeeting={vi.fn().mockResolvedValue(undefined)}
        onSimulateLiveStep={vi.fn().mockResolvedValue(undefined)}
        onStopMeeting={vi.fn().mockResolvedValue(undefined)}
        onSaveUserNotes={vi.fn().mockResolvedValue(undefined)}
        onSaveEnhancedNotes={vi.fn().mockResolvedValue(undefined)}
        onRestoreNoteRevision={vi.fn().mockResolvedValue(undefined)}
        onEnhanceMeeting={vi.fn().mockResolvedValue(undefined)}
        onSetMeetingTemplate={vi.fn().mockResolvedValue(undefined)}
        onSaveTemplate={vi.fn().mockResolvedValue(undefined)}
        onDeleteTemplate={vi.fn().mockResolvedValue(undefined)}
        onResetTemplate={vi.fn().mockResolvedValue(undefined)}
        onSetDefaultTemplate={vi.fn().mockResolvedValue(undefined)}
        onOpenTemplateManager={vi.fn()}
        onSaveFolder={vi.fn().mockResolvedValue(undefined)}
        onDeleteFolder={vi.fn().mockResolvedValue(undefined)}
        onSetMeetingFolders={vi.fn().mockResolvedValue(undefined)}
        onAddMeetingsToFolder={vi.fn().mockResolvedValue(undefined)}
        onAddSeriesAutoFolder={vi.fn().mockResolvedValue(undefined)}
        onStartScopedChat={vi.fn()}
        onToggleActionItem={vi.fn().mockResolvedValue(undefined)}
        onAssignSpeaker={vi.fn().mockResolvedValue(undefined)}
        onMergeSpeakers={vi.fn().mockResolvedValue(undefined)}
        onAddParticipant={vi.fn().mockResolvedValue(undefined)}
        onRemoveParticipant={vi.fn().mockResolvedValue(undefined)}
        onOpenSettings={vi.fn()}
      />,
    );

    const slidesTab = Array.from(container.querySelectorAll('button')).find((b) =>
      (b.textContent ?? '').includes('Screen-Captures'),
    );
    expect(slidesTab).toBeTruthy();
    act(() => {
      slidesTab!.click();
    });

    // OCR text must NOT be rendered in cards
    expect(container.textContent).not.toContain('SECRET_INLINE_OCR_SHOULD_BE_HIDDEN');
    expect(container.textContent).not.toContain('SECOND_OCR_TEXT_HIDDEN');

    // Clicking first thumbnail opens lightbox
    const firstImgBtn = container.querySelector('button.slide-card-img-btn') as HTMLButtonElement;
    expect(firstImgBtn).toBeTruthy();
    act(() => {
      firstImgBtn.click();
    });
    expect(container.querySelector('#screenshare-lightbox')).toBeTruthy();
    expect(container.textContent).toContain('1 / 2');

    // Keyboard ArrowRight cycles to frame 2, ArrowLeft back, Escape closes
    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight' }));
    });
    expect(container.textContent).toContain('2 / 2');
    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft' }));
    });
    expect(container.textContent).toContain('1 / 2');
    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    });
    expect(container.querySelector('#screenshare-lightbox')).toBeNull();
  });
});

describe('SettingsView Context-Tasks relocation & auto-complete toggle', () => {
  it('removes context-tasks from Meetings & Calendar and exposes auto-complete toggle under Tasks & Context', async () => {
    const onSaveAiSettings = vi.fn().mockResolvedValue(undefined);
    const container = mount(
      <SettingsView
        lang="de"
        initialTab="meetings"
        profile={baseProfile}
        permissions={basePerms}
        telemetry={baseTelemetry}
        aiSettings={baseAi}
        nemotronModels={[]}
        ollamaModels={[]}
        calendarFeeds={[]}
        dictations={[]}
        voiceTypingActive={false}
        updateInfo={null}
        updateProgress={null}
        mcpPolicy={{
          enabled: true,
          http_port: 39421,
          allow_live_context: true,
          allow_raw_transcripts: false,
          allow_screenshare_ocr: false,
          allow_clipboard: false,
          allow_agent_writeback: false,
          max_history_days: 30,
        }}
        mcpSnippets={{
          stdio_binary_path: '/tmp/backtext-mcp',
          streamable_http_url: 'http://127.0.0.1:39421/mcp',
          claude_desktop_json: '{}',
          cursor_mcp_json: '{}',
          claude_code_cli: 'claude mcp add backtext',
        }}
        mcpAuditLogs={[]}
        privacyShield={basePrivacy}
        onSaveProfile={vi.fn().mockResolvedValue(undefined)}
        onSaveAiSettings={onSaveAiSettings}
        onSetApiKey={vi.fn().mockResolvedValue(undefined)}
        onDeleteApiKey={vi.fn().mockResolvedValue(undefined)}
        onTestProvider={vi.fn().mockResolvedValue({ ok: true, message: 'ok' })}
        onFetchProviderModels={vi.fn().mockResolvedValue([])}
        onDownloadNemotronModel={vi.fn().mockResolvedValue(undefined)}
        onSetGlobalShortcut={vi.fn().mockResolvedValue('Alt+Space')}
        onSetVoiceTypingShortcut={vi.fn().mockResolvedValue('Fn')}
        onSetVoiceTypingTriggerMode={vi.fn().mockResolvedValue('hold')}
        onToggleVoiceTyping={vi.fn().mockResolvedValue(undefined)}
        onAddCalendarFeed={vi.fn().mockResolvedValue(undefined)}
        onDeleteCalendarFeed={vi.fn().mockResolvedValue(undefined)}
        onSyncCalendars={vi.fn().mockResolvedValue(undefined)}
        onOpenGranolaImport={vi.fn()}
        onToggleAutostart={vi.fn().mockResolvedValue(undefined)}
        onCheckUpdates={vi.fn().mockResolvedValue({
          current_version: '1.9.12',
          latest_version: '1.9.12',
          update_available: false,
          release_url: '',
          release_notes: '',
        })}
        onInstallUpdate={vi.fn().mockResolvedValue(undefined)}
        onRequestPermission={vi.fn().mockResolvedValue(undefined)}
        onRefreshPermissions={vi.fn().mockResolvedValue(undefined)}
        onClearDemoData={vi.fn().mockResolvedValue(undefined)}
        onSaveMcpPolicy={vi.fn().mockResolvedValue(undefined)}
        onUpdatePrivacyShieldSettings={vi.fn().mockResolvedValue(undefined)}
        onTogglePrivacyApp={vi.fn().mockResolvedValue(undefined)}
        onTogglePrivacyWebsite={vi.fn().mockResolvedValue(undefined)}
        onAddPrivacyApp={vi.fn().mockResolvedValue(undefined)}
        onAddPrivacyWebsite={vi.fn().mockResolvedValue(undefined)}
        onRemovePrivacyCustomItem={vi.fn().mockResolvedValue(undefined)}
        onTogglePrivacyRule={vi.fn().mockResolvedValue(undefined)}
        onAddPrivacyRule={vi.fn().mockResolvedValue(undefined)}
        onDeletePrivacyRule={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    // Sub-tab must no longer exist under Meetings & Calendar
    expect(container.querySelector('#meetings-subtab-context-tasks')).toBeNull();

    // Switch to dedicated Tasks & Context category
    const tasksTab = container.querySelector('#settings-tab-tasks') as HTMLButtonElement;
    expect(tasksTab).toBeTruthy();
    act(() => {
      tasksTab.click();
    });

    const toggle = container.querySelector(
      '#settings-context-tasks-auto-complete-toggle',
    ) as HTMLInputElement;
    expect(toggle).toBeTruthy();
    expect(toggle.checked).toBe(false);

    act(() => {
      toggle.click();
    });
    await flushMicrotasks();
    expect(onSaveAiSettings).toHaveBeenCalledWith(
      expect.objectContaining({ context_tasks_auto_complete: true }),
    );
  });

  it('exposes the optional hide-dock-icon (menubar-only) toggle under System settings', async () => {
    const onToggleHideDockIcon = vi.fn().mockResolvedValue(undefined);
    const container = mount(
      <SettingsView
        lang="de"
        initialTab="system"
        profile={baseProfile}
        permissions={basePerms}
        telemetry={{ ...baseTelemetry, hide_dock_icon: false }}
        aiSettings={baseAi}
        nemotronModels={[]}
        ollamaModels={[]}
        calendarFeeds={[]}
        dictations={[]}
        voiceTypingActive={false}
        updateInfo={null}
        updateProgress={null}
        mcpPolicy={{
          enabled: true,
          http_port: 39421,
          allow_live_context: true,
          allow_raw_transcripts: false,
          allow_screenshare_ocr: false,
          allow_clipboard: false,
          allow_agent_writeback: false,
          max_history_days: 30,
        }}
        mcpSnippets={{
          stdio_binary_path: '/tmp/backtext-mcp',
          streamable_http_url: 'http://127.0.0.1:39421/mcp',
          claude_desktop_json: '{}',
          cursor_mcp_json: '{}',
          claude_code_cli: 'claude mcp add backtext',
        }}
        mcpAuditLogs={[]}
        privacyShield={basePrivacy}
        onSaveProfile={vi.fn().mockResolvedValue(undefined)}
        onSaveAiSettings={vi.fn().mockResolvedValue(undefined)}
        onSetApiKey={vi.fn().mockResolvedValue(undefined)}
        onDeleteApiKey={vi.fn().mockResolvedValue(undefined)}
        onTestProvider={vi.fn().mockResolvedValue({ ok: true, message: 'ok' })}
        onFetchProviderModels={vi.fn().mockResolvedValue([])}
        onDownloadNemotronModel={vi.fn().mockResolvedValue(undefined)}
        onSetGlobalShortcut={vi.fn().mockResolvedValue('Alt+Space')}
        onSetVoiceTypingShortcut={vi.fn().mockResolvedValue('Fn')}
        onSetVoiceTypingTriggerMode={vi.fn().mockResolvedValue('hold')}
        onToggleVoiceTyping={vi.fn().mockResolvedValue(undefined)}
        onAddCalendarFeed={vi.fn().mockResolvedValue(undefined)}
        onDeleteCalendarFeed={vi.fn().mockResolvedValue(undefined)}
        onSyncCalendars={vi.fn().mockResolvedValue(undefined)}
        onOpenGranolaImport={vi.fn()}
        onToggleAutostart={vi.fn().mockResolvedValue(undefined)}
        onToggleHideDockIcon={onToggleHideDockIcon}
        onCheckUpdates={vi.fn().mockResolvedValue({
          current_version: '1.9.13',
          latest_version: '1.9.13',
          update_available: false,
          release_url: '',
          release_notes: '',
        })}
        onInstallUpdate={vi.fn().mockResolvedValue(undefined)}
        onRequestPermission={vi.fn().mockResolvedValue(undefined)}
        onRefreshPermissions={vi.fn().mockResolvedValue(undefined)}
        onClearDemoData={vi.fn().mockResolvedValue(undefined)}
        onSaveMcpPolicy={vi.fn().mockResolvedValue(undefined)}
        onUpdatePrivacyShieldSettings={vi.fn().mockResolvedValue(undefined)}
        onTogglePrivacyApp={vi.fn().mockResolvedValue(undefined)}
        onTogglePrivacyWebsite={vi.fn().mockResolvedValue(undefined)}
        onAddPrivacyApp={vi.fn().mockResolvedValue(undefined)}
        onAddPrivacyWebsite={vi.fn().mockResolvedValue(undefined)}
        onRemovePrivacyCustomItem={vi.fn().mockResolvedValue(undefined)}
        onTogglePrivacyRule={vi.fn().mockResolvedValue(undefined)}
        onAddPrivacyRule={vi.fn().mockResolvedValue(undefined)}
        onDeletePrivacyRule={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    const dockToggle = container.querySelector('#hide-dock-icon-toggle') as HTMLInputElement;
    expect(dockToggle).toBeTruthy();
    expect(dockToggle.checked).toBe(false);

    act(() => {
      dockToggle.click();
    });
    await flushMicrotasks();
    expect(onToggleHideDockIcon).toHaveBeenCalledWith(true);
  });
});

describe('MeetingWorkspace screenshot deletion', () => {
  it('deletes a captured screenshot from the slide card and from the lightbox header', async () => {
    const onDeleteScreenShare = vi.fn().mockResolvedValue(undefined);
    const detail: MeetingDetail = {
      meeting: sampleMeeting,
      transcript: [],
      screenshares: [
        {
          id: 'frame_del_a',
          meeting_id: 'mtg_1',
          captured_at_ms: 15_000,
          presenter_name: 'Geteilter Bildschirm — Microsoft Teams (PWA)',
          dhash_hex: 'aaaa',
          image_data_url: 'data:image/jpeg;base64,AAA=',
          ocr_text: 'Slide A',
          slide_title: 'Slide A',
        },
        {
          id: 'frame_del_b',
          meeting_id: 'mtg_1',
          captured_at_ms: 35_000,
          presenter_name: 'Geteilter Bildschirm — Microsoft Teams (PWA)',
          dhash_hex: 'bbbb',
          image_data_url: 'data:image/jpeg;base64,BBB=',
          ocr_text: 'Slide B',
          slide_title: 'Slide B',
        },
      ],
      chat_messages: [],
      note_revisions: [],
      speaker_merges: [],
    };

    const container = mount(
      <MeetingWorkspace
        lang="de"
        platform="macos"
        contentWidth="standard"
        meetings={[sampleMeeting]}
        folders={[]}
        templates={[]}
        defaultTemplateId="general"
        persons={[]}
        selectedDetail={detail}
        recordingLevel={null}
        jumpToTranscriptSignal={null}
        busy={false}
        navCollapsed={false}
        onSetNavCollapsed={vi.fn()}
        onSelectMeeting={vi.fn().mockResolvedValue(undefined)}
        onStartAdhocMeeting={vi.fn().mockResolvedValue(undefined)}
        onStartScheduledMeeting={vi.fn().mockResolvedValue(undefined)}
        onDeleteMeeting={vi.fn().mockResolvedValue(undefined)}
        onRenameMeeting={vi.fn().mockResolvedValue(undefined)}
        onSimulateLiveStep={vi.fn().mockResolvedValue(undefined)}
        onStopMeeting={vi.fn().mockResolvedValue(undefined)}
        onSaveUserNotes={vi.fn().mockResolvedValue(undefined)}
        onSaveEnhancedNotes={vi.fn().mockResolvedValue(undefined)}
        onRestoreNoteRevision={vi.fn().mockResolvedValue(undefined)}
        onEnhanceMeeting={vi.fn().mockResolvedValue(undefined)}
        onSetMeetingTemplate={vi.fn().mockResolvedValue(undefined)}
        onSaveTemplate={vi.fn().mockResolvedValue(undefined)}
        onDeleteTemplate={vi.fn().mockResolvedValue(undefined)}
        onResetTemplate={vi.fn().mockResolvedValue(undefined)}
        onSetDefaultTemplate={vi.fn().mockResolvedValue(undefined)}
        onOpenTemplateManager={vi.fn()}
        onSaveFolder={vi.fn().mockResolvedValue(undefined)}
        onDeleteFolder={vi.fn().mockResolvedValue(undefined)}
        onSetMeetingFolders={vi.fn().mockResolvedValue(undefined)}
        onAddMeetingsToFolder={vi.fn().mockResolvedValue(undefined)}
        onAddSeriesAutoFolder={vi.fn().mockResolvedValue(undefined)}
        onStartScopedChat={vi.fn()}
        onToggleActionItem={vi.fn().mockResolvedValue(undefined)}
        onAssignSpeaker={vi.fn().mockResolvedValue(undefined)}
        onMergeSpeakers={vi.fn().mockResolvedValue(undefined)}
        onDeleteScreenShare={onDeleteScreenShare}
        onAddParticipant={vi.fn().mockResolvedValue(undefined)}
        onRemoveParticipant={vi.fn().mockResolvedValue(undefined)}
        onOpenSettings={vi.fn()}
      />,
    );

    const slidesTab = Array.from(container.querySelectorAll('button')).find((b) =>
      (b.textContent ?? '').includes('Screen-Captures'),
    );
    act(() => {
      slidesTab!.click();
    });

    const cardDeleteBtn = container.querySelector('#delete-screenshare-frame_del_a') as HTMLButtonElement;
    expect(cardDeleteBtn).toBeTruthy();
    act(() => {
      cardDeleteBtn.click();
    });
    await flushMicrotasks();
    expect(onDeleteScreenShare).toHaveBeenCalledWith('mtg_1', 'frame_del_a');

    // Open Lightbox on first frame and delete from Lightbox header
    const firstImgBtn = container.querySelector('button.slide-card-img-btn') as HTMLButtonElement;
    act(() => {
      firstImgBtn.click();
    });
    const lightboxDeleteBtn = container.querySelector(
      '#screenshare-lightbox-delete-btn',
    ) as HTMLButtonElement;
    expect(lightboxDeleteBtn).toBeTruthy();
    act(() => {
      lightboxDeleteBtn.click();
    });
    await flushMicrotasks();
    expect(onDeleteScreenShare).toHaveBeenCalledTimes(2);
    expect(onDeleteScreenShare).toHaveBeenLastCalledWith('mtg_1', 'frame_del_a');
  });
});

describe('RecipeChatBar multiline textarea composer', () => {
  it('supports multiline input, ignores Shift+Enter for submission, and submits on Enter', async () => {
    const onExecute = vi.fn().mockResolvedValue(undefined);
    const { RecipeChatBar } = await import('../components/RecipeChatBar');
    const container = mount(
      <RecipeChatBar
        lang="de"
        recipes={[]}
        messages={[]}
        busy={false}
        onExecute={onExecute}
      />,
    );

    const textarea = container.querySelector('#recipe-chat-input') as HTMLTextAreaElement;
    expect(textarea).toBeTruthy();
    expect(textarea.tagName).toBe('TEXTAREA');

    // Simulate multiline text (e.g. Shift+Enter or pasted multiline block)
    const setter = Object.getOwnPropertyDescriptor(
      window.HTMLTextAreaElement.prototype,
      'value',
    )?.set;
    act(() => {
      setter?.call(textarea, 'Zeile 1\nZeile 2');
      textarea.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(textarea.value).toBe('Zeile 1\nZeile 2');

    // Shift+Enter must NOT submit
    act(() => {
      textarea.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    await flushMicrotasks();
    expect(onExecute).not.toHaveBeenCalled();

    // Plain Enter submits with full multiline text preserved
    act(() => {
      textarea.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Enter', shiftKey: false, bubbles: true, cancelable: true }),
      );
    });
    await flushMicrotasks();
    expect(onExecute).toHaveBeenCalledWith('Zeile 1\nZeile 2', undefined);
  });
});
