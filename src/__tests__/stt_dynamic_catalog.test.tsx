import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi } from 'vitest';
import { SettingsView } from '../views/SettingsView';
import type {
  AiProviderSettings,
  DaemonTelemetry,
  PermissionStatus,
  PrivacyShieldState,
  UserProfile,
  WhisperModelInfo,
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
  last_tick_at: '2026-12-08T10:00:00Z',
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

function setNativeValue(
  element: HTMLInputElement | HTMLSelectElement,
  value: string,
): void {
  const proto =
    element instanceof HTMLSelectElement
      ? HTMLSelectElement.prototype
      : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
  setter?.call(element, value);
  element.dispatchEvent(new Event('input', { bubbles: true }));
  element.dispatchEvent(new Event('change', { bubbles: true }));
}

describe('SettingsView dynamic STT catalog & custom GGUF importer', () => {
  it('renders Cohere 2 models, deletes installed built-in models, refreshes catalog, adds & removes custom GGUF', async () => {
    const models: WhisperModelInfo[] = [
      {
        id: 'cohere-transcribe-2-q8_0',
        name: 'Cohere Transcribe 2 (2B Q8_0 · Höchste Genauigkeit)',
        size_mb: 2355,
        language_support: '14 Sprachen + Auto-LID (DE/EN) · Metal',
        download_url:
          'https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF/resolve/main/cohere-transcribe-2-q8_0.gguf',
        installed: true,
        local_path: '/tmp/cohere-transcribe-2-q8_0.gguf',
        downloading: false,
        progress_pct: 100,
        backend: 'cohere_v2',
        source: 'builtin',
        backend_supported: true,
      },
      {
        id: 'cohere-transcribe-2-nano-q8_0',
        name: 'Cohere Transcribe 2 Nano (0.45B Q8_0 · Schnell & Kompakt)',
        size_mb: 504,
        language_support: '14 Sprachen + Auto-LID (DE/EN) · Metal',
        download_url:
          'https://huggingface.co/cstr/cohere-transcribe-2.0-nano-GGUF/resolve/main/cohere-transcribe-2-nano-q8_0.gguf',
        installed: false,
        local_path: null,
        downloading: false,
        progress_pct: 0,
        backend: 'cohere_v2',
        source: 'remote',
        backend_supported: true,
      },
      {
        id: 'future-asr-model-q8_0',
        name: 'Future Engine ASR',
        size_mb: 1400,
        language_support: 'Multilingual',
        download_url: 'https://huggingface.co/cstr/future-asr-gguf/resolve/main/future.gguf',
        installed: false,
        local_path: null,
        downloading: false,
        progress_pct: 0,
        backend: 'future_arch',
        source: 'remote',
        backend_supported: false,
      },
      {
        id: 'custom-my-local-model',
        name: 'Mein eigenes GGUF',
        size_mb: 512,
        language_support: 'Eigenes GGUF (cohere_v2)',
        download_url: '/tmp/custom.gguf',
        installed: true,
        local_path: '/tmp/custom-my-local-model.gguf',
        downloading: false,
        progress_pct: 100,
        backend: 'cohere_v2',
        source: 'custom',
        backend_supported: true,
      },
    ];

    const onDeleteNemotronModel = vi.fn(async () =>
      models.map((m) =>
        m.id === 'cohere-transcribe-2-q8_0' ? { ...m, installed: false, local_path: null } : m,
      ),
    );
    const onRefreshSttCatalog = vi.fn(async () => models);
    const onAddCustomGgufModel = vi.fn(
      async (opts: {
        source: string;
        name?: string | null;
        backend?: string | null;
      }): Promise<WhisperModelInfo> => ({
        id: 'custom-cohere-imported',
        name: opts.name || 'Imported Cohere',
        size_mb: 1650,
        language_support: `Eigenes GGUF (${opts.backend || 'cohere_v2'})`,
        download_url: opts.source,
        installed: true,
        local_path: '/tmp/custom-cohere-imported.gguf',
        downloading: false,
        progress_pct: 100,
        backend: opts.backend || 'cohere_v2',
        source: 'custom',
        backend_supported: true,
      }),
    );
    const onRemoveCustomGgufModel = vi.fn(async () => models.slice(0, 3));
    const onSaveAiSettings = vi.fn(async () => {});

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <SettingsView
          lang="de"
          initialTab="local"
          profile={BASE_PROFILE}
          aiSettings={BASE_AI_SETTINGS}
          permissions={ALL_PERMS}
          telemetry={BASE_TELEMETRY}
          nemotronModels={models}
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
          onDeleteNemotronModel={onDeleteNemotronModel}
          onRefreshSttCatalog={onRefreshSttCatalog}
          onAddCustomGgufModel={onAddCustomGgufModel}
          onRemoveCustomGgufModel={onRemoveCustomGgufModel}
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

    const card = container.querySelector('#settings-nemotron-local-card');
    expect(card).not.toBeNull();
    expect(card?.textContent).toContain('Online-Katalog');
    expect(card?.textContent).toContain('Eigenes GGUF');
    expect(card?.textContent).toContain('Engine-Update nötig');

    // Installed built-in model can be deleted; uninstalled model has no delete button
    const deleteBuiltinBtn = container.querySelector<HTMLButtonElement>(
      '#delete-crispasr-cohere-transcribe-2-q8_0',
    );
    expect(deleteBuiltinBtn).not.toBeNull();
    expect(
      container.querySelector('#delete-crispasr-cohere-transcribe-2-nano-q8_0'),
    ).toBeNull();
    await act(async () => {
      deleteBuiltinBtn?.click();
    });
    expect(onDeleteNemotronModel).toHaveBeenCalledWith('cohere-transcribe-2-q8_0');
    expect(container.querySelector('#stt-catalog-feedback')?.textContent).toContain(
      'Modell gelöscht',
    );

    const unsupportedDownloadBtn = container.querySelector<HTMLButtonElement>(
      '#download-crispasr-future-asr-model-q8_0',
    );
    expect(unsupportedDownloadBtn?.disabled).toBe(true);

    const refreshBtn = container.querySelector<HTMLButtonElement>('#refresh-stt-catalog-btn');
    await act(async () => {
      refreshBtn?.click();
    });
    expect(onRefreshSttCatalog).toHaveBeenCalledTimes(1);

    const toggleFormBtn = container.querySelector<HTMLButtonElement>('#toggle-add-custom-gguf-btn');
    act(() => {
      toggleFormBtn?.click();
    });

    const sourceInput = container.querySelector<HTMLInputElement>('#custom-gguf-source-input');
    const nameInput = container.querySelector<HTMLInputElement>('#custom-gguf-name-input');
    const backendSelect = container.querySelector<HTMLSelectElement>('#custom-gguf-backend-select');
    const form = container.querySelector<HTMLFormElement>('#custom-gguf-form');

    expect(sourceInput).not.toBeNull();
    expect(nameInput).not.toBeNull();
    expect(backendSelect).not.toBeNull();
    expect(form).not.toBeNull();

    act(() => {
      if (sourceInput) {
        setNativeValue(
          sourceInput,
          'https://huggingface.co/cstr/cohere-transcribe-2-gguf/resolve/main/model.gguf',
        );
      }
      if (nameInput) {
        setNativeValue(nameInput, 'Cohere Custom Build');
      }
      if (backendSelect) {
        setNativeValue(backendSelect, 'cohere_v2');
      }
    });

    await act(async () => {
      form?.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    });

    expect(onAddCustomGgufModel).toHaveBeenCalledWith({
      source: 'https://huggingface.co/cstr/cohere-transcribe-2-gguf/resolve/main/model.gguf',
      name: 'Cohere Custom Build',
      backend: 'cohere_v2',
    });
    expect(onSaveAiSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        stt_provider: 'local_nemotron',
        nemotron_model_id: 'custom-cohere-imported',
      }),
    );

    const deleteBtn = container.querySelector<HTMLButtonElement>(
      '#delete-custom-gguf-custom-my-local-model',
    );
    expect(deleteBtn).not.toBeNull();
    await act(async () => {
      deleteBtn?.click();
    });
    expect(onRemoveCustomGgufModel).toHaveBeenCalledWith('custom-my-local-model');

    act(() => root.unmount());
    container.remove();
  });
});
