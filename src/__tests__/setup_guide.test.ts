import { describe, expect, it } from 'vitest';
import { computeSetupReadiness } from '../components/SetupGuide';
import type { BootstrapPayload } from '../types';

function makeMinimalBootstrap(overrides?: Partial<BootstrapPayload>): BootstrapPayload {
  const base: BootstrapPayload = {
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
    privacy_shield: {
      settings: {
        capture_mode: 'all_except_excluded',
        scrub_secrets_enabled: true,
        included_apps: [],
        included_domains: [],
      },
      apps: [],
      websites: [],
      window_rules: [],
    },
    vocabulary: [],
    learned_preferences: [],
    calendar_feeds: [],
    whisper_models: [],
    nemotron_models: [],
    ollama_models: [],
    mcp_policy: {
      enabled: true,
      http_port: 39420,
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
      stt_max_chunk_secs: 15,
      llm_provider: 'openrouter',
      llm_model: '',
      embedding_provider: 'local',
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
  };
  return { ...base, ...overrides };
}

describe('computeSetupReadiness', () => {
  it('flags all 5 core onboarding steps open on a fresh unconfigured macOS install', () => {
    const res = computeSetupReadiness(makeMinimalBootstrap());
    expect(res.permissionsDone).toBe(false);
    expect(res.aiDone).toBe(false);
    expect(res.sttDone).toBe(false);
    expect(res.voiceTypingDone).toBe(false);
    expect(res.profileDone).toBe(false);
    expect(res.openCoreCount).toBe(5);
    expect(res.completedCoreCount).toBe(0);
    expect(res.totalCoreCount).toBe(5);
  });

  it('marks setup complete when permissions, AI CLI/key, local STT, Voice Typing, and voiceprint are ready', () => {
    const base = makeMinimalBootstrap();
    const res = computeSetupReadiness(
      makeMinimalBootstrap({
        permissions: {
          ...base.permissions,
          microphone_granted: true,
          screen_capture_granted: true,
          accessibility_granted: true,
        },
        telemetry: {
          ...base.telemetry,
          claude_cli_detected: true,
        },
        nemotron_models: [
          {
            id: 'nemotron-speech-0.6b',
            name: 'Nemotron',
            size_mb: 600,
            language_support: 'de/en',
            download_url: '',
            installed: true,
            local_path: '/tmp/nemotron',
            downloading: false,
            progress_pct: 100,
          },
        ],
        profile: {
          ...base.profile,
          has_self_voiceprint: true,
        },
      }),
    );

    expect(res.permissionsDone).toBe(true);
    expect(res.aiDone).toBe(true);
    expect(res.sttDone).toBe(true);
    expect(res.voiceTypingDone).toBe(true);
    expect(res.profileDone).toBe(true);
    expect(res.openCoreCount).toBe(0);
    expect(res.completedCoreCount).toBe(5);
  });

  it('does not treat legacy whisper_models as active local STT readiness', () => {
    const res = computeSetupReadiness(
      makeMinimalBootstrap({
        whisper_models: [
          {
            id: 'small',
            name: 'Whisper Small',
            size_mb: 488,
            language_support: 'de/en',
            download_url: '',
            installed: true,
            local_path: '/tmp/ggml-small.bin',
            downloading: false,
            progress_pct: 100,
          },
        ],
        nemotron_models: [],
      }),
    );
    expect(res.sttDone).toBe(false);
  });
});
