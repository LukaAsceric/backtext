import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AiProviderSettings,
  DaemonTelemetry,
  PermissionStatus,
  PrivacyShieldState,
  UserProfile,
} from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const { callRpcMock, subscribeBacktextEventsMock } = vi.hoisted(() => ({
  callRpcMock: vi.fn(),
  subscribeBacktextEventsMock: vi.fn(() => () => {}),
}));

vi.mock('../lib/ipc', () => ({
  callRpc: callRpcMock,
  subscribeBacktextEvents: subscribeBacktextEventsMock,
  startNativeShortcutRecording: vi.fn(async () => {}),
  stopNativeShortcutRecording: vi.fn(async () => {}),
  subscribeShortcutRecorderModifiers: vi.fn(async () => () => {}),
}));

import { DictationHud } from '../components/DictationHud';
import { VoiceTypingWebPill } from '../components/VoiceTypingWebPill';
import { SettingsView } from '../views/SettingsView';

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
  ticks_processed: 4,
  snapshots_accepted: 2,
  snapshots_filtered: 0,
  last_window_app: 'Arc',
  last_window_title: 'backtext',
  last_tick_at: '2026-12-08T10:00:00Z',
  meeting_detector_phase: 'idle',
  db_encrypted: true,
  keychain_backend: 'macos-keychain',
  autostart_enabled: false,
  global_shortcut: '⌥ Space',
  voice_typing_shortcut: '⌥⇧ D',
  demo_data_present: false,
  whisper_cli_detected: false,
  whisper_server_detected: false,
  crispasr_detected: true,
  speakrs_detected: true,
  neural_voiceprint_backend: 'Apple CoreML (WeSpeaker ResNet34)',
  persistent_signing_ready: true,
  local_granola_cache_detected: false,
};

const BASE_AI_SETTINGS: AiProviderSettings = {
  stt_provider: 'local_nemotron',
  stt_model: 'High-Accuracy Metal (Cohere Transcribe 2)',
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
  voice_typing_trigger_mode: 'toggle',
  voice_typing_hud_detail: 'minimal',
  voice_typing_ai_polish: true,
  openai_api_key_set: false,
  anthropic_api_key_set: true,
  gemini_api_key_set: false,
  openrouter_api_key_set: false,
  primalabs_api_key_set: false,
  deepgram_api_key_set: false,
  groq_api_key_set: false,
};

const BASE_PROFILE: UserProfile = {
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
  updated_at: '2026-12-08T09:00:00Z',
};

const BASE_SHIELD: PrivacyShieldState = {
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

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

beforeEach(() => {
  localStorage.clear();
  callRpcMock.mockReset();
  subscribeBacktextEventsMock.mockClear();
});

afterEach(() => {
  localStorage.clear();
});

describe('DictationHud detail modes & VoiceTypingWebPill', () => {
  it('renders minimal visual indicator by default without caption box or polish bar', async () => {
    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return { ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'minimal' };
      }
      return null;
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    expect(container.querySelector('#hud-dictation-minimal')).not.toBeNull();
    expect(container.querySelector('#hud-dictation-detailed')).toBeNull();
    expect(container.querySelector('#hud-dictation-caption')).toBeNull();
    expect(container.querySelector('#hud-polish-style-bar')).toBeNull();
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Diktat läuft');

    act(() => root.unmount());
    container.remove();
  });

  it('renders full detailed HUD with live preview and polish bar when voice_typing_hud_detail is detailed', async () => {
    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return { ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'detailed' };
      }
      return null;
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    expect(container.querySelector('#hud-dictation-detailed')).not.toBeNull();
    expect(container.querySelector('#hud-dictation-minimal')).toBeNull();
    expect(container.querySelector('#hud-dictation-caption')).not.toBeNull();
    expect(container.querySelector('#hud-polish-style-bar')).not.toBeNull();
    expect(container.querySelector('#hud-dictation-engine')?.textContent).toBe('Cohere 2 (2B)');

    act(() => root.unmount());
    container.remove();
  });

  it('VoiceTypingWebPill switches cleanly between minimal and detailed layouts', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <VoiceTypingWebPill
          lang="de"
          voiceTypingState={{
            active: true,
            mode: 'system',
            status: 'Diktat · Notes',
            text: 'Hallo Welt',
            target_app: 'Notes',
          }}
          aiSettings={{ ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'minimal' }}
          onCancel={vi.fn()}
          onInsert={vi.fn()}
          onSelectPolish={vi.fn(async () => {})}
        />,
      );
    });

    const minimalPill = container.querySelector('#voice-typing-floating-pill');
    expect(minimalPill?.className).toContain('voice-typing-pill-minimal');
    expect(minimalPill?.textContent).toContain('Diktat läuft');
    expect(minimalPill?.textContent).not.toContain('Hallo Welt');

    act(() => {
      root.render(
        <VoiceTypingWebPill
          lang="de"
          voiceTypingState={{
            active: true,
            mode: 'system',
            status: 'Diktat · Notes',
            text: 'Hallo Welt',
            target_app: 'Notes',
          }}
          aiSettings={{ ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'detailed' }}
          onCancel={vi.fn()}
          onInsert={vi.fn()}
          onSelectPolish={vi.fn(async () => {})}
        />,
      );
    });

    const detailedPill = container.querySelector('#voice-typing-floating-pill');
    expect(detailedPill?.className).not.toContain('voice-typing-pill-minimal');
    expect(detailedPill?.textContent).toContain('Hallo Welt');
    expect(detailedPill?.textContent).toContain('Feinschliff');

    act(() => root.unmount());
    container.remove();
  });
});

describe('SettingsView HUD detail selector & unified Hover Assistant shortcut picker', () => {
  it('defaults HUD detail to minimal, persists detailed toggle, and configures Hover shortcut identically to Dictation', async () => {
    const onSaveAiSettings = vi.fn(async () => {});
    const onSetGlobalShortcut = vi.fn(async (spec: string) => spec);

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <SettingsView
          lang="de"
          initialTab="shortcuts"
          profile={BASE_PROFILE}
          aiSettings={BASE_AI_SETTINGS}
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
          privacyShield={BASE_SHIELD}
          onSaveProfile={async () => {}}
          onSaveAiSettings={onSaveAiSettings}
          onSetApiKey={async () => {}}
          onDeleteApiKey={async () => {}}
          onTestProvider={async () => ({
            provider: 'anthropic',
            ok: true,
            message: 'OK',
            latency_ms: 42,
          })}
          onFetchProviderModels={async () => []}
          onDownloadNemotronModel={async () => {}}
          onSetGlobalShortcut={onSetGlobalShortcut}
          onSetVoiceTypingShortcut={async (s: string) => s}
          onSetVoiceTypingTriggerMode={async (m) => m}
          onToggleVoiceTyping={async () => {}}
          onAddCalendarFeed={async () => {}}
          onDeleteCalendarFeed={async () => {}}
          onSyncCalendars={async () => {}}
          onOpenGranolaImport={vi.fn()}
          onToggleAutostart={async () => {}}
          onCheckUpdates={async () => ({
            current_version: '1.8.8',
            latest_version: '1.8.8',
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

    // HUD detail segmented control defaults to Minimal and saves Detailed on click
    const minimalBtn = container.querySelector<HTMLButtonElement>('#vt-hud-detail-minimal');
    const detailedBtn = container.querySelector<HTMLButtonElement>('#vt-hud-detail-detailed');
    expect(minimalBtn?.getAttribute('aria-checked')).toBe('true');
    expect(detailedBtn?.getAttribute('aria-checked')).toBe('false');

    await act(async () => {
      detailedBtn?.click();
    });
    expect(onSaveAiSettings).toHaveBeenCalledWith(
      expect.objectContaining({ voice_typing_hud_detail: 'detailed' }),
    );
    expect(localStorage.getItem('backtext-hud-detail')).toBe('detailed');

    // Hover Assistant shortcut picker matches Voice Typing picker: zero preset chips + live key recorder
    const hoverPicker = container.querySelector('#hover-shortcut-picker');
    const vtPicker = container.querySelector('#vt-shortcut-picker');
    expect(hoverPicker).not.toBeNull();
    expect(vtPicker).not.toBeNull();
    expect(hoverPicker?.querySelector('.shortcut-preset-row')).toBeNull();
    expect(vtPicker?.querySelector('.shortcut-preset-row')).toBeNull();

    const hoverRecordBtn = container.querySelector<HTMLButtonElement>(
      '#hover-shortcut-picker-record-btn',
    );
    expect(hoverRecordBtn).not.toBeNull();
    act(() => {
      hoverRecordBtn?.click();
    });
    await flushMicrotasks();

    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'k',
          code: 'KeyK',
          metaKey: true,
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });

    expect(onSetGlobalShortcut).toHaveBeenCalledWith('CommandOrControl+Shift+K');

    act(() => root.unmount());
    container.remove();
  });
});
