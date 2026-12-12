import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi } from 'vitest';
import { PrivacyShieldView } from '../views/PrivacyShieldView';
import { McpAndPrivacyView } from '../views/McpAndPrivacyView';
import { PeopleAndProjectsView } from '../views/PeopleAndProjectsView';
import { SetupGuide, type SetupGuideCloseMode } from '../components/SetupGuide';
import type { BootstrapPayload, Person, PrivacyShieldState } from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makePrivacyState(capture_mode: 'all_except_excluded' | 'only_included'): PrivacyShieldState {
  return {
    settings: {
      capture_mode,
      scrub_secrets_enabled: true,
      included_apps: ['com.tinyspeck.slackmacgap'],
      included_domains: ['github.com'],
    },
    apps: [
      {
        id: 'app_1pass',
        name: '1Password',
        bundle_id: 'com.1password.1password',
        category: 'security',
        included: false,
        is_custom: false,
        rule_id: 'r_1',
        seen_in_context: false,
      },
      {
        id: 'app_whatsapp',
        name: 'WhatsApp',
        bundle_id: 'net.whatsapp.WhatsApp',
        category: 'messaging',
        included: false,
        is_custom: false,
        rule_id: 'r_2',
        seen_in_context: true,
      },
      {
        id: 'app_slack',
        name: 'Slack',
        bundle_id: 'com.tinyspeck.slackmacgap',
        category: 'work',
        included: true,
        is_custom: false,
        rule_id: null,
        seen_in_context: true,
      },
    ],
    websites: [
      {
        id: 'site_bank',
        domain: 'online-banking.de',
        description: 'Banking',
        included: false,
        is_custom: false,
        rule_id: 'rw_1',
        seen_in_context: false,
      },
      {
        id: 'site_gh',
        domain: 'github.com',
        description: 'Code',
        included: true,
        is_custom: false,
        rule_id: null,
        seen_in_context: true,
      },
    ],
    window_rules: [],
  };
}

describe('PrivacyShieldView exceptions-only mode', () => {
  it('shows ONLY excluded apps and websites at rest in all_except_excluded mode', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    const noop = async () => {};

    act(() => {
      root.render(
        <PrivacyShieldView
          lang="de"
          state={makePrivacyState('all_except_excluded')}
          onUpdateSettings={noop}
          onToggleApp={noop}
          onToggleWebsite={noop}
          onAddApp={noop}
          onAddWebsite={noop}
          onRemoveCustomItem={noop}
          onToggleWindowRule={noop}
          onAddWindowRule={noop}
          onDeleteWindowRule={noop}
        />,
      );
    });

    const listText = container.querySelector('#privacy-items-list')?.textContent ?? '';
    expect(listText).toContain('1Password');
    expect(listText).toContain('WhatsApp');
    expect(listText).not.toContain('Slack');
    expect(container.querySelector('[data-privacy-app="WhatsApp"]')?.textContent).not.toContain('Erfasst');
    expect(container.querySelector('#privacy-filter-all')).toBeNull();
    expect(container.querySelector('#privacy-included-counter')?.textContent).toContain('2 Ausnahmen');

    // Switch to Websites tab -> must show only online-banking.de, NOT github.com
    act(() => {
      container.querySelector<HTMLButtonElement>('#privacy-subtab-websites')?.click();
    });
    const siteListText = container.querySelector('#privacy-items-list')?.textContent ?? '';
    expect(siteListText).toContain('online-banking.de');
    expect(siteListText).not.toContain('github.com');

    act(() => root.unmount());
    container.remove();
  });

  it('shows included & excluded apps with filter controls in only_included mode', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    const noop = async () => {};

    act(() => {
      root.render(
        <PrivacyShieldView
          lang="de"
          state={makePrivacyState('only_included')}
          onUpdateSettings={noop}
          onToggleApp={noop}
          onToggleWebsite={noop}
          onAddApp={noop}
          onAddWebsite={noop}
          onRemoveCustomItem={noop}
          onToggleWindowRule={noop}
          onAddWindowRule={noop}
          onDeleteWindowRule={noop}
        />,
      );
    });

    const listText = container.querySelector('#privacy-items-list')?.textContent ?? '';
    expect(listText).toContain('Slack');
    expect(listText).toContain('1Password');
    expect(container.querySelector('[data-privacy-app="Slack"]')?.textContent).toContain('Erfasst');
    expect(container.querySelector('[data-privacy-app="WhatsApp"]')?.textContent).not.toContain('Erfasst');
    expect(container.querySelector('#privacy-filter-all')).not.toBeNull();

    act(() => root.unmount());
    container.remove();
  });
});

describe('McpAndPrivacyView Audit Log feed', () => {
  it('renders all entries in a structured non-table list without truncating at 15', () => {
    const logs = Array.from({ length: 18 }, (_, i) => ({
      id: `log_${i}`,
      client_name: 'mcp-stdio-client',
      transport: 'stdio',
      tool_name: i % 2 === 0 ? 'search_memory' : 'get_meeting_transcript',
      query_summary: `meeting_id='mtg_${i}_abcdef1234567890'`,
      allowed: i !== 3,
      items_returned: 5,
      duration_ms: 4 + i,
      created_at: new Date().toISOString(),
    }));

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <McpAndPrivacyView
          lang="de"
          embedded
          policy={{
            enabled: true,
            http_port: 39421,
            allow_live_context: true,
            allow_raw_transcripts: true,
            allow_screenshare_ocr: true,
            allow_clipboard: false,
            allow_agent_writeback: true,
            max_history_days: 90,
          }}
          snippets={{
            stdio_binary_path: '/Applications/backtext.app/Contents/MacOS/backtext-mcp',
            streamable_http_url: 'http://127.0.0.1:39421/mcp',
            claude_desktop_json: '{}',
            cursor_mcp_json: '{}',
            claude_code_cli: 'claude mcp add backtext',
          }}
          auditLogs={logs}
          onSavePolicy={async () => {}}
        />,
      );
    });

    act(() => {
      container.querySelector<HTMLButtonElement>('#mcp-subtab-audit')?.click();
    });

    expect(container.querySelector('#mcp-audit-log-section table')).toBeNull();
    const rows = container.querySelectorAll('.mcp-audit-row');
    expect(rows.length).toBe(18);
    expect(rows[0].textContent).toContain('search_memory');
    expect(rows[0].textContent).toContain('mcp-stdio-client');

    // Click row to expand query
    act(() => {
      (rows[0] as HTMLElement).click();
    });
    expect(rows[0].classList.contains('is-expanded')).toBe(true);

    act(() => root.unmount());
    container.remove();
  });
});

describe('SetupGuide Später vs Nicht mehr zeigen close modes', () => {
  it('passes later on Später click and dismiss on Nicht mehr zeigen click', () => {
    const closedModes: SetupGuideCloseMode[] = [];
    const data = {
      capture_status: { mode: 'active' },
      permissions: {
        platform: 'macos',
        screen_capture_granted: false,
        microphone_granted: false,
        accessibility_granted: false,
        calendar_granted: false,
      },
      telemetry: {
        loop_running: true,
        poll_interval_secs: 4,
        ticks_processed: 0,
        snapshots_accepted: 0,
        snapshots_filtered: 0,
        last_window_app: null,
        last_window_title: null,
        last_tick_at: null,
        meeting_detector_phase: 'idle',
        db_encrypted: true,
        keychain_backend: 'macos',
        autostart_enabled: false,
        global_shortcut: 'Option+Space',
        voice_typing_shortcut: 'RightCommand',
        voice_typing_trigger_mode: 'hold',
        demo_data_present: true,
        whisper_cli_detected: false,
        whisper_server_detected: false,
        persistent_signing_ready: false,
      },
      profile: {
        id: 'default',
        display_name: 'Du',
        email: null,
        role: '',
        organization: '',
        ui_language: 'de',
        preferred_output_language: 'de',
        writing_style: 'concise',
        tone_instructions: '',
        active_projects: [],
        has_self_voiceprint: false,
        auto_record_meetings: true,
        consent_reminder_enabled: true,
        retention_days: 90,
        updated_at: '2026-01-01T00:00:00Z',
      },
      meetings: [],
      templates: [],
      folders: [],
      dictations: [],
      episodes: [],
      snapshots: [],
      clipboard: [],
      persons: [],
      recipes: [],
      privacy_rules: [],
      privacy_shield: makePrivacyState('all_except_excluded'),
      vocabulary: [],
      learned_preferences: [],
      calendar_feeds: [],
      whisper_models: [],
      nemotron_models: [],
      ollama_models: [],
      mcp_policy: {
        enabled: true,
        http_port: 39421,
        allow_live_context: true,
        allow_raw_transcripts: true,
        allow_screenshare_ocr: true,
        allow_clipboard: false,
        allow_agent_writeback: true,
        max_history_days: 90,
      },
      mcp_snippets: {
        stdio_binary_path: '',
        streamable_http_url: '',
        claude_desktop_json: '',
        cursor_mcp_json: '',
        claude_code_cli: '',
      },
      mcp_audit_logs: [],
      ai_settings: {
        stt_provider: 'local_nemotron',
        stt_model: '',
        whisper_model_id: 'small',
        stt_max_chunk_secs: 12,
        llm_provider: 'openrouter',
        llm_model: '',
        embedding_provider: 'local_hybrid',
        embedding_model: '',
        ollama_url: 'http://127.0.0.1:11434',
        hover_shortcut: 'Option+Space',
        voice_typing_enabled: true,
        voice_typing_shortcut: 'RightCommand',
        voice_typing_ai_polish: true,
        openai_api_key_set: false,
        anthropic_api_key_set: false,
        gemini_api_key_set: false,
        openrouter_api_key_set: false,
        primalabs_api_key_set: false,
        deepgram_api_key_set: false,
        groq_api_key_set: false,
      },
    } as BootstrapPayload;

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <SetupGuide
          lang="de"
          open
          data={data}
          voiceTypingActive={false}
          onClose={(mode) => closedModes.push(mode)}
          onNavigate={vi.fn()}
          onRequestPermission={async () => {}}
          onRefreshPermissions={async () => {}}
          onToggleVoiceTyping={async () => {}}
          onOpenGranolaImport={vi.fn()}
          onStartAdhocMeeting={async () => {}}
        />,
      );
    });

    act(() => {
      container.querySelector<HTMLButtonElement>('#setup-guide-later-btn')?.click();
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('#setup-guide-dismiss-btn')?.click();
    });

    expect(closedModes).toEqual(['later', 'dismiss']);

    act(() => root.unmount());
    container.remove();
  });
});

describe('PeopleAndProjectsView Reset Voiceprint control', () => {
  it('shows Reset Voiceprint button when voiceprint samples exist and invokes callback', async () => {
    const resetIds: string[] = [];
    const person: Person = {
      id: 'per_clara',
      full_name: 'Clara Test',
      email: 'clara@firma.de',
      company: 'Firma GmbH',
      role_notes: 'Lead',
      voiceprint_samples: 2,
      voiceprint_confidence: 0.94,
      voiceprint_model: 'wespeaker_v2',
      meeting_count: 3,
      open_commitments: [],
      last_seen_at: '2026-12-03T00:00:00Z',
    };

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <PeopleAndProjectsView
          lang="de"
          persons={[person]}
          projects={[]}
          meetings={[]}
          episodes={[]}
          onUpsertPerson={async () => {}}
          onDeletePerson={async () => {}}
          onResetPersonVoiceprint={async (id) => {
            resetIds.push(id);
          }}
          onChatWithPerson={vi.fn()}
          onChatWithCompany={vi.fn()}
          onOpenMeeting={vi.fn()}
        />,
      );
    });

    const resetBtn = container.querySelector<HTMLButtonElement>('#reset-person-voiceprint-btn');
    expect(resetBtn).not.toBeNull();

    await act(async () => {
      resetBtn?.click();
    });
    expect(resetIds).toEqual(['per_clara']);

    act(() => root.unmount());
    container.remove();
  });
});

