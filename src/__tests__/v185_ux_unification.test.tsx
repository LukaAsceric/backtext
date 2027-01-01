import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi } from 'vitest';
import { TodayView } from '../views/TodayView';
import { PeopleAndProjectsView } from '../views/PeopleAndProjectsView';
import { UnifiedCommandDock } from '../components/UnifiedCommandDock';
import { SettingsView } from '../views/SettingsView';
import type {
  AiProviderSettings,
  ChatThreadSummary,
  DaemonTelemetry,
  Meeting,
  PermissionStatus,
  Person,
  PrivacyShieldState,
  UserProfile,
} from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ALL_PERMS: PermissionStatus = {
  platform: 'macos',
  screen_capture_granted: true,
  microphone_granted: true,
  accessibility_granted: true,
  calendar_granted: true,
};

const BASE_TELEMETRY: DaemonTelemetry = {
  loop_running: true,
  poll_interval_secs: 5,
  ticks_processed: 12,
  snapshots_accepted: 4,
  snapshots_filtered: 2,
  last_window_app: 'Arc',
  last_window_title: 'backtext',
  last_tick_at: '2026-12-04T10:00:00Z',
  meeting_detector_phase: 'idle',
  db_encrypted: true,
  keychain_backend: 'macos-keychain',
  autostart_enabled: false,
  global_shortcut: 'Alt+Space',
  voice_typing_shortcut: 'Alt+Shift+D',
  demo_data_present: false,
  whisper_cli_detected: false,
  whisper_server_detected: false,
  crispasr_detected: true,
  speakrs_detected: true,
  neural_voiceprint_backend: 'Apple CoreML (WeSpeaker ResNet34)',
  persistent_signing_ready: true,
  local_granola_cache_detected: false,
};

function sampleMeeting(overrides?: Partial<Meeting>): Meeting {
  return {
    id: 'mtg_q4',
    title: 'Q4 Produktplanung',
    calendar_event_id: null,
    status: 'completed',
    started_at: '2026-12-04T09:00:00Z',
    ended_at: '2026-12-04T09:45:00Z',
    detected_app: 'Microsoft Teams',
    project_tag: null,
    template_id: 'general',
    series_key: null,
    folder_ids: [],
    prep_brief: null,
    raw_user_notes: '',
    executive_summary: '### Entscheidungen\n- **Kontakte** vereinfachen und Chat vereinheitlichen.',
    enhanced_markdown: '',
    action_items: [
      {
        id: 'act_1',
        task: 'Kontakte-Ansicht finalisieren',
        owner: 'Luka',
        due_hint: null,
        completed: false,
      },
      {
        id: 'act_other',
        task: 'Design-Review vorbereiten',
        owner: 'Anna',
        due_hint: null,
        completed: false,
      },
      {
        id: 'act_future',
        task: 'Jahresplanung prüfen',
        owner: 'Luka',
        due_hint: '2099-01-15',
        completed: false,
      },
      {
        id: 'act_done',
        task: 'Bereits erledigt',
        owner: 'Luka',
        due_hint: null,
        completed: true,
      },
    ],
    participants: [
      {
        speaker_label: 'SPEAKER_1',
        display_name: 'Anna Weber',
        email: 'anna@acme.de',
        person_id: 'per_anna',
        is_self: false,
        talk_time_ms: 42000,
        identification_source: 'manual',
        confidence: 1,
      },
    ],
    transcript_count: 12,
    screenshare_count: 1,
    duration_ms: 2700000,
    ...overrides,
  };
}

describe('Decluttered TodayView', () => {
  it('omits redundant sensor/search/chat blocks and renders only own undated/today open action items', async () => {
    const toggled: Array<[string, string]> = [];
    const openedContext = vi.fn();

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <TodayView
          lang="de"
          currentUserName="Luka Asceric"
          permissions={ALL_PERMS}
          telemetry={BASE_TELEMETRY}
          meetings={[sampleMeeting()]}
          episodes={[
            {
              id: 'ep_1',
              started_at: '2026-12-04T08:00:00Z',
              ended_at: '2026-12-04T08:40:00Z',
              title: 'Coding',
              summary: 'UI Arbeit',
              primary_apps: ['Cursor'],
              urls: [],
              project_tag: null,
              importance_score: 0.8,
              snapshot_count: 4,
            },
          ]}
          onStartAdhocMeeting={async () => {}}
          onStartScheduledMeeting={async () => {}}
          onOpenMeeting={vi.fn()}
          onToggleActionItem={async (mid, aid) => {
            toggled.push([mid, aid]);
          }}
          onOpenContext={openedContext}
          onRequestPermission={async () => {}}
          onRefreshPermissions={async () => {}}
          onClearDemoData={async () => {}}
          onSyncCalendars={async () => {}}
        />,
      );
    });

    // No notice strip when permissions ok & no demo data
    expect(container.querySelector('#today-notice-strip')).toBeNull();
    // No inline search bar or bottom chat bar
    expect(container.querySelector('#global-memory-search-input')).toBeNull();
    expect(container.querySelector('#recipe-chat-input')).toBeNull();

    // Only own uncompleted undated/today action items are listed
    expect(container.textContent).toContain('Kontakte-Ansicht finalisieren');
    expect(container.textContent).not.toContain('Design-Review vorbereiten');
    expect(container.textContent).not.toContain('Jahresplanung prüfen');
    expect(container.textContent).not.toContain('Bereits erledigt');

    const checkBtn = container.querySelector<HTMLButtonElement>('.today-action-check');
    await act(async () => {
      checkBtn?.click();
    });
    expect(toggled).toEqual([['mtg_q4', 'act_1']]);

    const ctxBtn = container.querySelector<HTMLButtonElement>('#today-open-context-btn');
    act(() => {
      ctxBtn?.click();
    });
    expect(openedContext).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
    container.remove();
  });
});

describe('Unified Company-Grouped Kontakte View', () => {
  it('renders unified Kontakte header without tabs or toggle, groups by company, and switches between Person & Company dossiers', () => {
    const anna: Person = {
      id: 'per_anna',
      full_name: 'Anna Weber',
      email: 'anna@acme.de',
      company: 'Acme GmbH',
      role_notes: 'Product Lead',
      voiceprint_samples: 2,
      voiceprint_confidence: 0.94,
      voiceprint_model: 'wespeaker_v2',
      meeting_count: 1,
      open_commitments: [],
      last_seen_at: '2026-12-04T09:00:00Z',
    };
    const solo: Person = {
      id: 'per_solo',
      full_name: 'Max Privat',
      email: 'max@gmail.com',
      company: null,
      role_notes: '',
      voiceprint_samples: 0,
      voiceprint_confidence: 0,
      voiceprint_model: '',
      meeting_count: 0,
      open_commitments: [],
      last_seen_at: '2026-12-04T09:00:00Z',
    };
    const onChatCompany = vi.fn();

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <PeopleAndProjectsView
          lang="de"
          persons={[anna, solo]}
          meetings={[sampleMeeting()]}
          onUpsertPerson={async () => {}}
          onDeletePerson={async () => {}}
          onChatWithPerson={vi.fn()}
          onChatWithCompany={onChatCompany}
          onOpenMeeting={vi.fn()}
        />,
      );
    });

    expect(container.querySelector('.page-title')?.textContent).toBe('Kontakte');
    // Zero tabs (no Personen / Firmen / Projekte tabs)
    expect(container.querySelector('#people-tab-persons')).toBeNull();
    expect(container.querySelector('#people-tab-companies')).toBeNull();
    expect(container.querySelector('#people-tab-projects')).toBeNull();

    // Grouped directly by company + unassigned group
    expect(container.textContent).toContain('Acme GmbH');
    expect(container.textContent).toContain('Weitere Kontakte');
    expect(container.textContent).toContain('Max Privat');

    // Clicking the company header shows Company Dossier and triggers company chat
    const compHeader = container.querySelector<HTMLButtonElement>('#company-list-item-acme\\ gmbh');
    expect(compHeader).not.toBeNull();
    act(() => {
      compHeader?.click();
    });
    expect(container.querySelector('#company-detail-pane')).not.toBeNull();

    const chatCompBtn = container.querySelector<HTMLButtonElement>('#chat-company-btn');
    act(() => {
      chatCompBtn?.click();
    });
    expect(onChatCompany).toHaveBeenCalledWith('Acme GmbH', ['mtg_q4']);

    act(() => root.unmount());
    container.remove();
  });
});

describe('UnifiedCommandDock (Variant C)', () => {
  it('opens from quiet floating pill without search UI, clears scope, lists threads, and cancels running chat AI', async () => {
    const onOpenChange = vi.fn();
    const onClearScope = vi.fn();
    const onOpenMeeting = vi.fn();
    const onCancelChat = vi.fn();
    const threads: ChatThreadSummary[] = [
      {
        thread_id: 'global:workspace',
        title: 'Was steht heute an?',
        meeting_id: null,
        message_count: 4,
        last_message_at: '2026-12-04T09:30:00Z',
      },
    ];

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    // 1. Collapsed quiet pill state (no search trigger button)
    act(() => {
      root.render(
        <UnifiedCommandDock
          lang="de"
          open={false}
          onOpenChange={onOpenChange}
          scopeLabel="Q4 Produktplanung"
          isScoped={true}
          onClearScope={onClearScope}
          meetingId="mtg_q4"
          onOpenMeeting={onOpenMeeting}
          recipes={[]}
          messages={[]}
          threads={threads}
          activeThreadId="meeting:mtg_q4"
          onSelectThread={async () => {}}
          onNewThread={vi.fn()}
          onDeleteThread={async () => {}}
          busy={false}
          onExecuteChat={async () => {}}
          onCancelChat={onCancelChat}
        />,
      );
    });

    expect(container.querySelector('#unified-command-dock-pill')).not.toBeNull();
    expect(container.querySelector('#unified-dock-search-trigger')).toBeNull();
    expect(container.querySelector('#unified-dock-pill-scope')?.textContent).toContain('Q4 Produktplanung');
    act(() => {
      container.querySelector<HTMLButtonElement>('#unified-dock-open-chat-btn')?.click();
    });
    expect(onOpenChange).toHaveBeenCalledWith(true);

    // 2. Expanded Chat state with Scope clear, Thread popover, and zero search UI
    act(() => {
      root.render(
        <UnifiedCommandDock
          lang="de"
          open={true}
          onOpenChange={onOpenChange}
          scopeLabel="Q4 Produktplanung"
          isScoped={true}
          onClearScope={onClearScope}
          meetingId="mtg_q4"
          onOpenMeeting={onOpenMeeting}
          recipes={[]}
          messages={[]}
          threads={threads}
          activeThreadId="meeting:mtg_q4"
          onSelectThread={async () => {}}
          onNewThread={vi.fn()}
          onDeleteThread={async () => {}}
          busy={false}
          onExecuteChat={async () => {}}
          onCancelChat={onCancelChat}
        />,
      );
    });

    expect(container.querySelector('#unified-command-sheet')).not.toBeNull();
    expect(container.querySelector('#unified-dock-tab-search')).toBeNull();
    expect(container.querySelector('#unified-dock-search-input')).toBeNull();
    act(() => {
      container.querySelector<HTMLButtonElement>('#unified-dock-clear-scope-btn')?.click();
    });
    expect(onClearScope).toHaveBeenCalledTimes(1);

    act(() => {
      container.querySelector<HTMLButtonElement>('#unified-dock-threads-btn')?.click();
    });
    expect(container.querySelector('#unified-dock-threads-popover')?.textContent).toContain(
      'Was steht heute an?',
    );

    // 3. Busy chat state surfaces exactly one Stop button (in the composer)
    act(() => {
      root.render(
        <UnifiedCommandDock
          lang="de"
          open={true}
          onOpenChange={onOpenChange}
          scopeLabel="Gesamter Workspace"
          isScoped={false}
          onOpenMeeting={onOpenMeeting}
          recipes={[]}
          messages={[]}
          threads={threads}
          activeThreadId="global:workspace"
          onSelectThread={async () => {}}
          onNewThread={vi.fn()}
          onDeleteThread={async () => {}}
          busy={true}
          streamingText="Erste Antwort-Zeile…"
          onExecuteChat={async () => {}}
          onCancelChat={onCancelChat}
        />,
      );
    });

    const composerStopBtn = container.querySelector<HTMLButtonElement>('#recipe-chat-stop-btn');
    expect(composerStopBtn).not.toBeNull();
    expect(container.querySelector('#chat-stream-stop-btn')).toBeNull();
    act(() => {
      composerStopBtn?.click();
    });
    expect(onCancelChat).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
    container.remove();
  });
});

describe('Reduced chat thread', () => {
  it('renders answers without author headers, keeps actions & sources, and never submits the draft from the model field', async () => {
    const onOpenMeeting = vi.fn();
    const onApplyToNotes = vi.fn(async () => {});
    const onExecuteChat = vi.fn(async () => {});
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    const base = { thread_id: 't', meeting_id: 'mtg_q4', recipe_slug: null };

    act(() => {
      root.render(
        <UnifiedCommandDock
          lang="de"
          open={true}
          onOpenChange={vi.fn()}
          scopeLabel="Gesamter Workspace"
          isScoped={false}
          onOpenMeeting={onOpenMeeting}
          onApplyToNotes={onApplyToNotes}
          recipes={[]}
          messages={[
            { ...base, id: 'u', role: 'user', content: 'Wann ist Launch?', sources: [], created_at: '2026-12-04T09:30:00Z' },
            {
              ...base,
              id: 'a',
              role: 'assistant',
              content: 'Am 14. Januar.',
              sources: [{ kind: 'meeting', ref_id: 'mtg_q4', label: 'Q4 Produktplanung', snippet: 'Launch' }],
              created_at: '2026-12-04T09:30:10Z',
            },
          ]}
          threads={[]}
          activeThreadId="global:workspace"
          onSelectThread={async () => {}}
          onNewThread={vi.fn()}
          onDeleteThread={async () => {}}
          busy={false}
          onExecuteChat={onExecuteChat}
          aiSettings={{ llm_provider: 'claude_cli', llm_model: 'sonnet' } as AiProviderSettings}
          onSaveAiSettings={async () => {}}
          onFetchProviderModels={async () => []}
        />,
      );
    });

    // Workspace-wide scope is the default and stays out of the collapsed pill
    expect(container.querySelector('#unified-dock-pill-scope')).toBeNull();
    expect(container.querySelector('.chat-bubble-header')).toBeNull();
    expect(container.textContent).not.toContain('backtext AI');

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button.chat-source-link')?.click();
      container.querySelector<HTMLButtonElement>('.chat-msg-actions button')?.click();
    });
    expect(onOpenMeeting).toHaveBeenCalledWith('mtg_q4');
    expect(onApplyToNotes).toHaveBeenCalledWith('Am 14. Januar.');

    await act(async () => {
      container.querySelector<HTMLButtonElement>('#dock-chat-model-switcher-btn')?.click();
    });
    const modelInput = container.querySelector<HTMLInputElement>('#dock-chat-model-popover input');
    const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
    act(() => {
      modelInput?.dispatchEvent(enter);
    });
    expect(modelInput).not.toBeNull();
    expect(enter.defaultPrevented).toBe(true);
    expect(onExecuteChat).not.toHaveBeenCalled();

    act(() => root.unmount());
    container.remove();
  });
});

describe('SettingsView Provider-Agnostic LLM Transcript Polish', () => {
  it('shows KI-Transkript-Korrektur powered by configured standard LLM without requiring OpenRouter', async () => {
    const savedPatches: AiProviderSettings[] = [];
    const aiSettings: AiProviderSettings = {
      stt_provider: 'local_nemotron',
      stt_model: 'High-Accuracy Metal',
      whisper_model_id: 'ggml-large-v3-turbo-q5_0',
      nemotron_model_id: 'cohere-transcribe-2-q8_0',
      llm_transcript_polish: false,
      stt_max_chunk_secs: 12,
      stt_language: 'profile',
      llm_provider: 'anthropic',
      llm_model: 'claude-sonnet-4-20250514',
      embedding_provider: 'local_hybrid',
      embedding_model: 'hash-256',
      ollama_url: 'http://127.0.0.1:11434',
      hover_shortcut: 'Alt+Space',
      voice_typing_enabled: true,
      voice_typing_shortcut: 'Alt+Shift+D',
      voice_typing_ai_polish: true,
      openai_api_key_set: false,
      anthropic_api_key_set: true,
      gemini_api_key_set: false,
      openrouter_api_key_set: false,
      primalabs_api_key_set: false,
      deepgram_api_key_set: false,
      groq_api_key_set: false,
    };
    const profile: UserProfile = {
      id: 'default',
      display_name: 'Luka',
      email: 'luka@backtext.de',
      role: 'Founder',
      organization: 'backtext',
      ui_language: 'de',
      preferred_output_language: 'de',
      writing_style: 'concise',
      tone_instructions: '',
      active_projects: [],
      has_self_voiceprint: false,
      auto_record_meetings: true,
      consent_reminder_enabled: false,
      retention_days: 90,
      meeting_content_width: 'standard',
      updated_at: '2026-12-04T09:00:00Z',
    };
    const shield: PrivacyShieldState = {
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

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <SettingsView
          lang="de"
          initialTab="local"
          profile={profile}
          aiSettings={aiSettings}
          permissions={ALL_PERMS}
          telemetry={BASE_TELEMETRY}
          nemotronModels={[]}
          ollamaModels={[]}
          calendarFeeds={[]}
          dictations={[]}
          voiceTypingActive={false}
          updateInfo={null}
          updateProgress={null}
          mcpPolicy={{
            enabled: true,
            http_port: 39422,
            allow_live_context: true,
            allow_raw_transcripts: false,
            allow_screenshare_ocr: true,
            allow_clipboard: false,
            allow_agent_writeback: false,
            max_history_days: 30,
          }}
          mcpSnippets={{
            stdio_binary_path: '/usr/local/bin/backtext-mcp',
            streamable_http_url: 'http://127.0.0.1:39422/mcp',
            claude_desktop_json: '{}',
            cursor_mcp_json: '{}',
            claude_code_cli: 'claude mcp add backtext',
          }}
          mcpAuditLogs={[]}
          privacyShield={shield}
          onSaveProfile={async () => {}}
          onSaveAiSettings={async (next: AiProviderSettings) => {
            savedPatches.push(next);
          }}
          onSetApiKey={async () => {}}
          onDeleteApiKey={async () => {}}
          onTestProvider={async () => ({ provider: 'anthropic', ok: true, message: 'OK', latency_ms: 42 })}
          onFetchProviderModels={async () => []}
          onDownloadNemotronModel={async () => {}}
          onSetGlobalShortcut={async (s: string) => s}
          onSetVoiceTypingShortcut={async (s: string) => s}
          onSetVoiceTypingTriggerMode={async (m) => m}
          onToggleVoiceTyping={async () => {}}
          onAddCalendarFeed={async () => {}}
          onDeleteCalendarFeed={async () => {}}
          onSyncCalendars={async () => {}}
          onOpenGranolaImport={vi.fn()}
          onToggleAutostart={async () => {}}
          onCheckUpdates={async () => ({
            current_version: '1.8.4',
            latest_version: '1.8.4',
            update_available: false,
            release_url: '',
            release_notes: '',
          })}
          onInstallUpdate={async () => {}}
          onRequestPermission={async () => {}}
          onRefreshPermissions={async () => {}}
          onClearDemoData={async () => {}}
          onSaveMcpPolicy={async () => {}}
          onUpdatePrivacyShieldSettings={async () => {}}
          onTogglePrivacyApp={async () => {}}
          onTogglePrivacyWebsite={async () => {}}
          onAddPrivacyApp={async () => {}}
          onAddPrivacyWebsite={async () => {}}
          onRemovePrivacyCustomItem={async () => {}}
          onTogglePrivacyRule={async () => {}}
          onAddPrivacyRule={async () => {}}
          onDeletePrivacyRule={async () => {}}
        />,
      );
    });

    expect(container.querySelector('#nemotron-post-transcribe-card')).toBeNull();
    const polishCard = container.querySelector('#llm-transcript-polish-card');
    expect(polishCard).not.toBeNull();
    expect(polishCard?.textContent).toContain('KI-Transkript-Korrektur nach Meeting-Ende');
    expect(polishCard?.textContent).toContain('Anthropic bereit');

    const toggle = container.querySelector<HTMLInputElement>('#llm-transcript-polish-toggle');
    await act(async () => {
      toggle?.click();
    });
    expect(savedPatches.length).toBe(1);
    expect(savedPatches[0].llm_transcript_polish).toBe(true);

    act(() => root.unmount());
    container.remove();
  });
});
