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

const {
  callRpcMock,
  isTauriRuntimeMock,
  subscribeBacktextEventsMock,
  subscribeHudHiddenMock,
  subscribeRadialPointerMock,
} = vi.hoisted(() => ({
  callRpcMock: vi.fn(),
  isTauriRuntimeMock: vi.fn<() => boolean>(() => false),
  subscribeBacktextEventsMock: vi.fn<
    (cb: (ev: { event: string; payload: unknown }) => void) => () => void
  >(() => () => {}),
  subscribeHudHiddenMock: vi.fn<(cb: () => void) => () => void>(() => () => {}),
  subscribeRadialPointerMock: vi.fn<
    (cb: (pos: { dx: number; dy: number }) => void) => () => void
  >(() => () => {}),
}));

vi.mock('../lib/ipc', () => ({
  callRpc: callRpcMock,
  isTauriRuntime: isTauriRuntimeMock,
  subscribeBacktextEvents: subscribeBacktextEventsMock,
  subscribeHudHidden: subscribeHudHiddenMock,
  subscribeRadialPointer: subscribeRadialPointerMock,
  startNativeShortcutRecording: vi.fn(async () => {}),
  stopNativeShortcutRecording: vi.fn(async () => {}),
  subscribeShortcutRecorderModifiers: vi.fn(async () => () => {}),
}));

import { DictationHud } from '../components/DictationHud';
import {
  DEFAULT_DICTATION_POLISH_TEMPLATES,
  describeRoundedArcPath,
  getNextWheelSelectionId,
  getRadialPageTemplates,
  getRadialSliceIndex,
  isRadialCancelCapDelta,
  isRadialConfirmCapDelta,
  MAX_RADIAL_SLICES,
  RADIAL_HUB_RADIUS,
  RADIAL_INNER_RADIUS,
  RADIAL_VIEWBOX_SIZE,
} from '../components/RadialDictationHud';
import { VoiceTypingWebPill } from '../components/VoiceTypingWebPill';
import { RecipesStudioView } from '../views/RecipesStudioView';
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
  voice_typing_context_shortcut: '⌥⇧ C',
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
  voice_typing_context_shortcut: 'Alt+Shift+C',
  voice_typing_trigger_mode: 'toggle',
  voice_typing_hud_detail: 'minimal',
  voice_typing_ai_polish: true,
  voice_typing_polish_mode: 'router',
  voice_typing_polish_style: 'clean',
  voice_typing_templates: [...DEFAULT_DICTATION_POLISH_TEMPLATES],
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

function setFieldValue(
  el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement,
  value: string,
): void {
  const proto =
    el instanceof HTMLSelectElement
      ? HTMLSelectElement.prototype
      : el instanceof HTMLTextAreaElement
        ? HTMLTextAreaElement.prototype
        : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
  setter?.call(el, value);
  el.dispatchEvent(new Event(el instanceof HTMLSelectElement ? 'change' : 'input', { bubbles: true }));
}

beforeEach(() => {
  localStorage.clear();
  callRpcMock.mockReset();
  isTauriRuntimeMock.mockReset();
  isTauriRuntimeMock.mockReturnValue(false);
  subscribeBacktextEventsMock.mockClear();
  subscribeBacktextEventsMock.mockImplementation(() => () => {});
  subscribeHudHiddenMock.mockClear();
  subscribeHudHiddenMock.mockImplementation(() => () => {});
});

afterEach(() => {
  localStorage.clear();
});

describe('DictationHud detail modes, Radial HUD & VoiceTypingWebPill', () => {
  it('computes clockwise top-anchored radial slice geometry matching Rust', () => {
    expect(getRadialSliceIndex(0, 0, RADIAL_INNER_RADIUS, 4)).toBeNull();
    expect(getRadialSliceIndex(RADIAL_INNER_RADIUS, 0, RADIAL_INNER_RADIUS, 4)).toBeNull();
    expect(getRadialSliceIndex(0, -100, RADIAL_INNER_RADIUS, 0)).toBeNull();

    // 1 slice covers entire ring
    expect(getRadialSliceIndex(0, -80, RADIAL_INNER_RADIUS, 1)).toBe(0);
    expect(getRadialSliceIndex(0, 80, RADIAL_INNER_RADIUS, 1)).toBe(0);

    // 4 slices: 12 o'clock = 0, 3 o'clock = 1, 6 o'clock = 2, 9 o'clock = 3
    expect(getRadialSliceIndex(0, -90, RADIAL_INNER_RADIUS, 4)).toBe(0);
    expect(getRadialSliceIndex(90, 0, RADIAL_INNER_RADIUS, 4)).toBe(1);
    expect(getRadialSliceIndex(0, 90, RADIAL_INNER_RADIUS, 4)).toBe(2);
    expect(getRadialSliceIndex(-90, 0, RADIAL_INNER_RADIUS, 4)).toBe(3);

    // 3 slices: top = 0, bottom-right = 1, bottom-left = 2
    expect(getRadialSliceIndex(0, -90, RADIAL_INNER_RADIUS, 3)).toBe(0);
    expect(getRadialSliceIndex(78, 45, RADIAL_INNER_RADIUS, 3)).toBe(1);
    expect(getRadialSliceIndex(-78, 45, RADIAL_INNER_RADIUS, 3)).toBe(2);
  });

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
    expect(container.querySelector('#hud-dictation-radial')).toBeNull();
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

  it('renders Radial HUD defaulting to raw center, selects custom templates on click/hover, and shows Screen-Context badge', async () => {
    let eventHandler: ((ev: { event: string; payload: unknown }) => void) | null = null;
    subscribeBacktextEventsMock.mockImplementation(
      (cb: (ev: { event: string; payload: unknown }) => void) => {
        eventHandler = cb;
        return () => {};
      },
    );

    const customTemplates = [
      ...DEFAULT_DICTATION_POLISH_TEMPLATES,
      {
        id: 'tpl_email',
        name: 'E-Mail',
        prompt: 'Formuliere als höfliche, knappe geschäftliche E-Mail.',
      },
    ];

    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return {
          ...BASE_AI_SETTINGS,
          voice_typing_hud_detail: 'radial',
          voice_typing_trigger_mode: 'toggle',
          voice_typing_templates: customTemplates,
        };
      }
      return { ok: true };
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    expect(container.querySelector('#hud-dictation-radial')).not.toBeNull();
    expect(container.querySelector('#hud-radial-compass')).not.toBeNull();
    const centerBtn = container.querySelector<HTMLButtonElement>('#hud-radial-center');
    expect(centerBtn?.getAttribute('aria-checked')).toBe('true');
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Rohtext');
    expect(container.querySelector('#hud-radial-slice-tpl_email')).not.toBeNull();
    expect(container.querySelector('#hud-radial-context-badge')).toBeNull();
    // Single page (<= 6 templates) must NOT show pager chrome
    expect(container.querySelector('#hud-radial-pager')).toBeNull();
    // Rounded arc path uses quadratic Bezier corners (Q)
    const slicePath = container.querySelector<SVGPathElement>('#hud-radial-slice-tpl_email path.dictation-radial-slice-path');
    expect(slicePath?.getAttribute('d')).toContain('Q ');

    // Screen-Context dictation event surfaces Screen badge and switches default Center label to Kontext
    act(() => {
      eventHandler?.({
        event: 'voice_typing_state_changed',
        payload: {
          active: true,
          mode: 'system',
          status: 'Kontext-Diktat · Linear',
          text: null,
          target_app: 'Linear',
          with_screen_context: true,
        },
      });
    });
    await flushMicrotasks();
    expect(container.querySelector('#hud-radial-context-badge')?.textContent).toContain('Screen');
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Kontext');

    // Toggle mode: clicking a template slice selects it via set_dictation_session_template
    const emailSlice = container.querySelector<SVGGElement>('#hud-radial-slice-tpl_email');
    await act(async () => {
      emailSlice?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(callRpcMock).toHaveBeenCalledWith('set_dictation_session_template', {
      templateId: 'tpl_email',
    });
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('E-Mail');

    // Clicking the already-selected slice again finishes & inserts
    await act(async () => {
      emailSlice?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(callRpcMock).toHaveBeenCalledWith('toggle_voice_typing', { mode: 'system' });

    // Cancel event immediately triggers the exiting dissolve phase
    act(() => {
      eventHandler?.({
        event: 'voice_typing_state_changed',
        payload: {
          active: false,
          mode: 'system',
          status: 'Abgebrochen',
          text: null,
          target_app: 'Linear',
          with_screen_context: false,
        },
      });
    });
    await flushMicrotasks();
    expect(container.querySelector('#hud-dictation-radial')?.getAttribute('data-phase')).toBe('exiting');

    act(() => root.unmount());
    container.remove();
  });

  it('selects radial template on hover in Hold mode and resets to raw center on hover-back', async () => {
    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') {
        return { ...BASE_TELEMETRY, voice_typing_trigger_mode: 'hold' };
      }
      if (method === 'get_ai_settings') {
        return {
          ...BASE_AI_SETTINGS,
          voice_typing_hud_detail: 'radial',
          voice_typing_trigger_mode: 'hold',
        };
      }
      return { ok: true };
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    const svg = container.querySelector<SVGSVGElement>('svg.dictation-radial-svg');
    expect(svg).not.toBeNull();
    // Mock SVG layout rect so clientX/clientY map 1:1 to 340x340 viewBox (center = 170, 170)
    vi.spyOn(svg!, 'getBoundingClientRect').mockReturnValue({
      x: 0,
      y: 0,
      left: 0,
      top: 0,
      right: RADIAL_VIEWBOX_SIZE,
      bottom: RADIAL_VIEWBOX_SIZE,
      width: RADIAL_VIEWBOX_SIZE,
      height: RADIAL_VIEWBOX_SIZE,
      toJSON: () => ({}),
    });

    // Move pointer into top slice (12 o'clock -> index 0 -> 'clean')
    await act(async () => {
      svg!.dispatchEvent(
        new MouseEvent('pointermove', { bubbles: true, clientX: 170, clientY: 60 }),
      );
    });
    expect(callRpcMock).toHaveBeenCalledWith('set_dictation_session_template', {
      templateId: 'clean',
    });

    // Move pointer back into Center Hub -> resets to null (pure transcription)
    await act(async () => {
      svg!.dispatchEvent(
        new MouseEvent('pointermove', { bubbles: true, clientX: 170, clientY: 170 }),
      );
    });
    expect(callRpcMock).toHaveBeenLastCalledWith('set_dictation_session_template', {
      templateId: null,
    });

    act(() => root.unmount());
    container.remove();
  });

  it('cycles selection via scroll wheel when all templates fit on a single page (<= 6)', async () => {
    expect(MAX_RADIAL_SLICES).toBe(6);
    expect(DEFAULT_DICTATION_POLISH_TEMPLATES.map((t) => t.id)).toEqual([
      'clean',
      'professional',
      'bullets',
      'english',
    ]);
    expect(
      getNextWheelSelectionId(null, DEFAULT_DICTATION_POLISH_TEMPLATES, 1),
    ).toBe('clean');
    expect(
      getNextWheelSelectionId('english', DEFAULT_DICTATION_POLISH_TEMPLATES, 1),
    ).toBeNull();
    expect(
      getNextWheelSelectionId(null, DEFAULT_DICTATION_POLISH_TEMPLATES, -1),
    ).toBe('english');
    expect(describeRoundedArcPath(170, 170, 57, 132, -0.5, 0.5, 12)).toContain('Q ');

    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return {
          ...BASE_AI_SETTINGS,
          voice_typing_hud_detail: 'radial',
          voice_typing_trigger_mode: 'toggle',
          voice_typing_templates: [...DEFAULT_DICTATION_POLISH_TEMPLATES],
        };
      }
      return { ok: true };
    });

    let fakeNow = 1000;
    const nowSpy = vi.spyOn(performance, 'now').mockImplementation(() => fakeNow);

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    const radial = container.querySelector<HTMLDivElement>('#hud-dictation-radial')!;
    expect(radial.getAttribute('data-total-pages')).toBe('1');
    expect(container.querySelector('#hud-radial-pager')).toBeNull();

    // Scroll down once -> selects 'clean' with source='wheel'
    await act(async () => {
      radial.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: 60 }));
    });
    expect(callRpcMock).toHaveBeenLastCalledWith('set_dictation_session_template', {
      templateId: 'clean',
      source: 'wheel',
    });
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Klar');

    // Advance past wheel cooldown and scroll down again -> selects 'professional'
    fakeNow += 250;
    await act(async () => {
      radial.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: 60 }));
    });
    expect(callRpcMock).toHaveBeenLastCalledWith('set_dictation_session_template', {
      templateId: 'professional',
      source: 'wheel',
    });
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Professionell');

    // Scroll back up twice -> returns to 'clean', then Center (null = 'Rohtext')
    fakeNow += 250;
    await act(async () => {
      radial.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: -60 }));
    });
    fakeNow += 250;
    await act(async () => {
      radial.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: -60 }));
    });
    expect(callRpcMock).toHaveBeenLastCalledWith('set_dictation_session_template', {
      templateId: null,
      source: 'wheel',
    });
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Rohtext');

    nowSpy.mockRestore();
    act(() => root.unmount());
    container.remove();
  });

  it('caps slices at 6 per page and uses scroll wheel to flip pages when > 6 templates exist', async () => {
    const eightTemplates = Array.from({ length: 8 }, (_, idx) => ({
      id: `tpl_${idx + 1}`,
      name: `Vorlage ${idx + 1}`,
      prompt: `Prompt ${idx + 1}`,
    }));

    const page0 = getRadialPageTemplates(eightTemplates, 0);
    expect(page0.totalPages).toBe(2);
    expect(page0.pageTemplates.map((t) => t.id)).toEqual([
      'tpl_1',
      'tpl_2',
      'tpl_3',
      'tpl_4',
      'tpl_5',
      'tpl_6',
    ]);
    const page1 = getRadialPageTemplates(eightTemplates, 1);
    expect(page1.pageTemplates.map((t) => t.id)).toEqual(['tpl_7', 'tpl_8']);

    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return {
          ...BASE_AI_SETTINGS,
          voice_typing_hud_detail: 'radial',
          voice_typing_trigger_mode: 'toggle',
          voice_typing_templates: eightTemplates,
        };
      }
      return { ok: true };
    });

    let fakeNow = 2000;
    const nowSpy = vi.spyOn(performance, 'now').mockImplementation(() => fakeNow);

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    const radial = container.querySelector<HTMLDivElement>('#hud-dictation-radial')!;
    expect(radial.getAttribute('data-total-pages')).toBe('2');
    expect(radial.getAttribute('data-page')).toBe('0');
    expect(container.querySelectorAll('.dictation-radial-slice').length).toBe(6);
    expect(container.querySelector('#hud-radial-slice-tpl_1')).not.toBeNull();
    expect(container.querySelector('#hud-radial-slice-tpl_7')).toBeNull();
    expect(container.querySelector('#hud-radial-pager')?.textContent).toContain('1/2');

    // Scroll down flips to Page 2 showing tpl_7 & tpl_8 and syncs pageOnly RPC
    await act(async () => {
      radial.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: 80 }));
    });
    expect(radial.getAttribute('data-page')).toBe('1');
    expect(container.querySelectorAll('.dictation-radial-slice').length).toBe(2);
    expect(container.querySelector('#hud-radial-slice-tpl_7')).not.toBeNull();
    expect(container.querySelector('#hud-radial-slice-tpl_8')).not.toBeNull();
    expect(container.querySelector('#hud-radial-pager')?.textContent).toContain('2/2');
    expect(callRpcMock).toHaveBeenLastCalledWith('set_dictation_session_template', {
      templateId: null,
      page: 1,
      pageOnly: true,
    });

    // Clicking tpl_7 on Page 2 includes page: 1 in the RPC payload
    const slice7 = container.querySelector<SVGGElement>('#hud-radial-slice-tpl_7');
    await act(async () => {
      slice7?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(callRpcMock).toHaveBeenLastCalledWith('set_dictation_session_template', {
      templateId: 'tpl_7',
      page: 1,
    });

    // Scrolling up flips cleanly back to Page 1
    fakeNow += 300;
    await act(async () => {
      radial.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: -80 }));
    });
    expect(radial.getAttribute('data-page')).toBe('0');
    expect(container.querySelectorAll('.dictation-radial-slice').length).toBe(6);

    nowSpy.mockRestore();
    act(() => root.unmount());
    container.remove();
  });

  it('highlights radial slices immediately on native background hover deltas without clicking', async () => {
    let pointerHandler: ((pos: { dx: number; dy: number }) => void) | null = null;
    subscribeRadialPointerMock.mockImplementation((cb) => {
      pointerHandler = cb;
      return () => {
        pointerHandler = null;
      };
    });

    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return {
          ...BASE_AI_SETTINGS,
          voice_typing_hud_detail: 'radial',
          voice_typing_trigger_mode: 'toggle',
          voice_typing_templates: [...DEFAULT_DICTATION_POLISH_TEMPLATES],
        };
      }
      return { ok: true };
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    expect(pointerHandler).not.toBeNull();
    const cleanSlice = container.querySelector<SVGGElement>('#hud-radial-slice-clean')!;
    const profSlice = container.querySelector<SVGGElement>('#hud-radial-slice-professional')!;
    const bulletsSlice = container.querySelector<SVGGElement>('#hud-radial-slice-bullets')!;
    const englishSlice = container.querySelector<SVGGElement>('#hud-radial-slice-english')!;
    expect(cleanSlice.classList.contains('hovered')).toBe(false);

    // Emit native OS cursor delta pointing up (12 o'clock -> 'clean') without any click or DOM pointermove
    act(() => {
      pointerHandler?.({ dx: 0, dy: -95 });
    });
    expect(cleanSlice.classList.contains('hovered')).toBe(true);
    expect(profSlice.classList.contains('hovered')).toBe(false);
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Klar');

    // Sweep cursor right (3 o'clock -> 'professional')
    act(() => {
      pointerHandler?.({ dx: 95, dy: 0 });
    });
    expect(cleanSlice.classList.contains('hovered')).toBe(false);
    expect(profSlice.classList.contains('hovered')).toBe(true);
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Professionell');

    // Sweep cursor down (6 o'clock -> 'bullets') & left (9 o'clock -> 'english')
    act(() => {
      pointerHandler?.({ dx: 0, dy: 95 });
    });
    expect(bulletsSlice.classList.contains('hovered')).toBe(true);
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Stichpunkte');

    act(() => {
      pointerHandler?.({ dx: -95, dy: 0 });
    });
    expect(englishSlice.classList.contains('hovered')).toBe(true);
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Englisch');

    // Return cursor to Center Hub -> clears slice hover and restores 'Rohtext'
    act(() => {
      pointerHandler?.({ dx: 0, dy: 0 });
    });
    expect(englishSlice.classList.contains('hovered')).toBe(false);
    expect(container.querySelector('#hud-dictation-status')?.textContent).toBe('Rohtext');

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

  it('renders always-visible Mini-X in Minimal HUD and VoiceTypingWebPill and triggers cancel without insert', async () => {
    let eventHandler: ((ev: { event: string; payload: unknown }) => void) | null = null;
    subscribeBacktextEventsMock.mockImplementation(
      (cb: (ev: { event: string; payload: unknown }) => void) => {
        eventHandler = cb;
        return () => {};
      },
    );
    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return { ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'minimal' };
      }
      if (method === 'cancel_dictation') return { cancelled: true };
      return null;
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    const cancelBtn = container.querySelector<HTMLButtonElement>('#hud-minimal-cancel-btn');
    expect(cancelBtn).not.toBeNull();

    await act(async () => {
      cancelBtn?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(callRpcMock).toHaveBeenCalledWith('cancel_dictation');

    // Once inactive/cancelled, Mini-X disappears cleanly
    act(() => {
      eventHandler?.({
        event: 'voice_typing_state_changed',
        payload: {
          active: false,
          mode: 'system',
          status: 'Abgebrochen',
          text: null,
          target_app: 'Notes',
          with_screen_context: false,
        },
      });
    });
    await flushMicrotasks();
    expect(container.querySelector('#hud-minimal-cancel-btn')).toBeNull();

    // VoiceTypingWebPill minimal mode renders Mini-X only while active and invokes onCancel
    const onCancelMock = vi.fn();
    act(() => {
      root.render(
        <VoiceTypingWebPill
          lang="de"
          voiceTypingState={{
            active: true,
            mode: 'system',
            status: 'Diktat · Notes',
            text: null,
            target_app: 'Notes',
          }}
          aiSettings={{ ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'minimal' }}
          onCancel={onCancelMock}
          onInsert={vi.fn()}
          onSelectPolish={vi.fn(async () => {})}
        />,
      );
    });
    const webCancelBtn = container.querySelector<HTMLButtonElement>('.dictation-hud-minimal-cancel-btn');
    expect(webCancelBtn).not.toBeNull();
    act(() => {
      webCancelBtn?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(onCancelMock).toHaveBeenCalledTimes(1);

    act(() => {
      root.render(
        <VoiceTypingWebPill
          lang="de"
          voiceTypingState={{
            active: false,
            mode: 'system',
            status: 'Abgebrochen',
            text: null,
            target_app: 'Notes',
          }}
          aiSettings={{ ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'minimal' }}
          onCancel={onCancelMock}
          onInsert={vi.fn()}
          onSelectPolish={vi.fn(async () => {})}
        />,
      );
    });
    expect(container.querySelector('.dictation-hud-minimal-cancel-btn')).toBeNull();

    act(() => root.unmount());
    container.remove();
  });

  it('renders Split-Hub Boden-Kalotte cancel cap in Hold and Toggle modes with pointer hover & cancel RPC', async () => {
    expect(RADIAL_HUB_RADIUS).toBe(46);
    expect(isRadialCancelCapDelta(0, 30)).toBe(true);
    expect(isRadialCancelCapDelta(0, RADIAL_HUB_RADIUS)).toBe(true);
    expect(isRadialCancelCapDelta(0, 0)).toBe(false);
    expect(isRadialCancelCapDelta(0, 80)).toBe(false);

    let pointerHandler: ((pos: { dx: number; dy: number }) => void) | null = null;
    subscribeRadialPointerMock.mockImplementation((cb) => {
      pointerHandler = cb;
      return () => {};
    });

    for (const triggerMode of ['hold', 'toggle'] as const) {
      callRpcMock.mockReset();
      callRpcMock.mockImplementation(async (method: string) => {
        if (method === 'get_daemon_telemetry') {
          return { ...BASE_TELEMETRY, voice_typing_trigger_mode: triggerMode };
        }
        if (method === 'get_ai_settings') {
          return {
            ...BASE_AI_SETTINGS,
            voice_typing_hud_detail: 'radial',
            voice_typing_trigger_mode: triggerMode,
          };
        }
        if (method === 'cancel_dictation') return { cancelled: true };
        return { ok: true };
      });

      const container = document.createElement('div');
      document.body.appendChild(container);
      const root = createRoot(container);

      act(() => {
        root.render(<DictationHud />);
      });
      await flushMicrotasks();

      const centerHub = container.querySelector<HTMLDivElement>('#hud-radial-center');
      const cancelCap = centerHub?.querySelector<HTMLButtonElement>('#hud-radial-cancel-btn');
      expect(centerHub).not.toBeNull();
      expect(cancelCap).not.toBeNull();
      expect(cancelCap?.textContent).toContain('Esc');

      // Native pointer delta over Boden-Kalotte sets hover classes without selecting a slice
      act(() => {
        pointerHandler?.({ dx: 0, dy: 30 });
      });
      expect(cancelCap?.classList.contains('is-hovered')).toBe(true);
      expect(centerHub?.classList.contains('is-cancel-hovered')).toBe(true);

      // Moving pointer back to upper hub clears Boden-Kalotte hover classes
      act(() => {
        pointerHandler?.({ dx: 0, dy: 0 });
      });
      expect(cancelCap?.classList.contains('is-hovered')).toBe(false);
      expect(centerHub?.classList.contains('is-cancel-hovered')).toBe(false);

      // Clicking Boden-Kalotte triggers cancel_dictation without triggering insert
      await act(async () => {
        cancelCap?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      });
      expect(callRpcMock).toHaveBeenCalledWith('cancel_dictation');
      expect(callRpcMock).not.toHaveBeenCalledWith('toggle_voice_typing', expect.anything());
      expect(callRpcMock).not.toHaveBeenCalledWith('stop_dictation');

      act(() => root.unmount());
      container.remove();
    }
  });

  it('stays unmounted with zero timers/RPCs in hidden Tauri dictation window until session starts, and unmounts on hud-hidden', async () => {
    isTauriRuntimeMock.mockReturnValue(true);
    let eventHandler: ((ev: { event: string; payload: unknown }) => void) | null = null;
    let hiddenHandler: (() => void) | null = null;
    subscribeBacktextEventsMock.mockImplementation((cb) => {
      eventHandler = cb;
      return () => {};
    });
    subscribeHudHiddenMock.mockImplementation((cb) => {
      hiddenHandler = cb;
      return () => {};
    });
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

    // Hidden at launch: 0 DOM nodes and 0 startup RPCs
    expect(container.querySelector('#global-dictation-hud')).toBeNull();
    expect(callRpcMock).not.toHaveBeenCalled();

    // System dictation starts -> mounts HUD & fetches metadata
    act(() => {
      eventHandler?.({
        event: 'voice_typing_state_changed',
        payload: {
          active: true,
          mode: 'system',
          status: 'Diktat · Aktive App',
          text: null,
          target_app: 'Notes',
          with_screen_context: false,
        },
      });
    });
    await flushMicrotasks();
    expect(container.querySelector('#hud-dictation-minimal')).not.toBeNull();

    // Backend hides window -> HUD unmounts back to null (zero idle GPU layers/timers)
    act(() => {
      hiddenHandler?.();
    });
    expect(container.querySelector('#global-dictation-hud')).toBeNull();

    act(() => root.unmount());
    container.remove();
  });

  it('does not schedule idle requestAnimationFrame loops in RadialDictationHud when resting on Center Hub', async () => {
    const rafSpy = vi.spyOn(window, 'requestAnimationFrame');
    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return { ...BASE_AI_SETTINGS, voice_typing_hud_detail: 'radial' };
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

    expect(container.querySelector('#hud-dictation-radial')).not.toBeNull();
    // Resting on Center Hub (no slice targeted) schedules zero rAF loops
    expect(rafSpy).not.toHaveBeenCalled();

    rafSpy.mockRestore();
    act(() => root.unmount());
    container.remove();
  });
});

describe('DictationHud auto-learned word toast', () => {
  it.each(['minimal', 'radial', 'detailed'] as const)(
    'shows undo in %s mode and yields to a new dictation',
    async (detail) => {
      isTauriRuntimeMock.mockReturnValue(true);
      callRpcMock.mockImplementation(async (method: string) => {
        if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
        if (method === 'get_ai_settings') {
          return { ...BASE_AI_SETTINGS, voice_typing_hud_detail: detail };
        }
        return null;
      });
      let emit: (ev: { event: string; payload: unknown }) => void = () => {};
      subscribeBacktextEventsMock.mockImplementation((cb) => {
        emit = cb;
        return () => {};
      });
      const learned = {
        event: 'dictation_word_auto_added',
        payload: { entry_id: 'voc_1', term: 'Siobhan', added_misspelling_only: 'Schiwon' },
      };
      const recording = {
        event: 'voice_typing_state_changed',
        payload: { active: true, mode: 'system', status: 'Aufnahme', text: null },
      };
      const container = document.createElement('div');
      document.body.appendChild(container);
      const root = createRoot(container);
      act(() => root.render(<DictationHud />));
      await flushMicrotasks();
      expect(container.innerHTML).toBe('');

      act(() => emit(learned));
      expect(container.querySelector('#hud-auto-word-toast')?.textContent).toContain('Siobhan');
      await act(async () => {
        container.querySelector<HTMLButtonElement>('#hud-undo-auto-word-btn')?.click();
      });
      expect(callRpcMock).toHaveBeenCalledWith('undo_auto_added_vocabulary', {
        entryId: 'voc_1',
        term: 'Siobhan',
        addedMisspellingOnly: 'Schiwon',
      });
      expect(container.querySelector('#hud-auto-word-toast')).toBeNull();

      act(() => emit(learned));
      act(() => emit(recording));
      expect(container.querySelector('#hud-auto-word-toast')).toBeNull();
      expect(container.innerHTML).not.toBe('');
      act(() => emit(learned));
      expect(container.querySelector('#hud-auto-word-toast')).toBeNull();

      act(() => root.unmount());
      container.remove();
    },
  );
});

describe('SettingsView HUD detail selector, Context-Dictation shortcut & Polish Template Manager', () => {
  it('supports Minimal/Radial/Detailed HUD detail, configures Hover & Context-Dictation shortcuts, and manages custom polish templates', async () => {
    const onSaveAiSettings = vi.fn<(settings: AiProviderSettings) => Promise<void>>(async () => {});
    const onSetGlobalShortcut = vi.fn(async (spec: string) => spec);
    const onSetVoiceTypingContextShortcut = vi.fn(async (spec: string) => spec);
    const onOpenPolishTemplates = vi.fn();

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
          onSetVoiceTypingContextShortcut={onSetVoiceTypingContextShortcut}
          onSetVoiceTypingTriggerMode={async (m) => m}
          onToggleVoiceTyping={async () => {}}
          onToggleContextVoiceTyping={async () => {}}
          onAddCalendarFeed={async () => {}}
          onDeleteCalendarFeed={async () => {}}
          onSyncCalendars={async () => {}}
          onOpenGranolaImport={vi.fn()}
          onOpenPolishTemplates={onOpenPolishTemplates}
          onToggleAutostart={async () => {}}
          onCheckUpdates={async () => ({
            current_version: '1.8.9',
            latest_version: '1.8.9',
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

    // 1. HUD detail segmented control supports Minimal -> Radial -> Detailed
    const minimalBtn = container.querySelector<HTMLButtonElement>('#vt-hud-detail-minimal');
    const radialBtn = container.querySelector<HTMLButtonElement>('#vt-hud-detail-radial');
    const detailedBtn = container.querySelector<HTMLButtonElement>('#vt-hud-detail-detailed');
    expect(minimalBtn?.getAttribute('aria-checked')).toBe('true');
    expect(radialBtn?.getAttribute('aria-checked')).toBe('false');
    expect(detailedBtn?.getAttribute('aria-checked')).toBe('false');

    await act(async () => {
      radialBtn?.click();
    });
    expect(onSaveAiSettings).toHaveBeenCalledWith(
      expect.objectContaining({ voice_typing_hud_detail: 'radial' }),
    );
    expect(localStorage.getItem('backtext-hud-detail')).toBe('radial');

    await act(async () => {
      detailedBtn?.click();
    });
    expect(onSaveAiSettings).toHaveBeenCalledWith(
      expect.objectContaining({ voice_typing_hud_detail: 'detailed' }),
    );
    expect(localStorage.getItem('backtext-hud-detail')).toBe('detailed');

    // 2. Hover Assistant, Standard Dictation & Context-Dictation shortcut pickers all share the clean recorder UX
    const hoverPicker = container.querySelector('#hover-shortcut-picker');
    const vtPicker = container.querySelector('#vt-shortcut-picker');
    const ctxPicker = container.querySelector('#vt-context-shortcut-picker');
    expect(hoverPicker).not.toBeNull();
    expect(vtPicker).not.toBeNull();
    expect(ctxPicker).not.toBeNull();
    expect(hoverPicker?.querySelector('.shortcut-preset-row')).toBeNull();
    expect(vtPicker?.querySelector('.shortcut-preset-row')).toBeNull();
    expect(ctxPicker?.querySelector('.shortcut-preset-row')).toBeNull();

    // Record Hover shortcut
    const hoverRecordBtn = container.querySelector<HTMLButtonElement>(
      '#hover-shortcut-picker-record-btn',
    );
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

    // Record 2nd trigger (Screen-Context Dictation) shortcut & test Disable button
    const ctxRecordBtn = container.querySelector<HTMLButtonElement>(
      '#vt-context-shortcut-picker-record-btn',
    );
    act(() => {
      ctxRecordBtn?.click();
    });
    await flushMicrotasks();
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'c',
          code: 'KeyC',
          metaKey: true,
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(onSetVoiceTypingContextShortcut).toHaveBeenCalledWith('CommandOrControl+Shift+C');

    const clearCtxBtn = container.querySelector<HTMLButtonElement>('#clear-vt-context-shortcut-btn');
    await act(async () => {
      clearCtxBtn?.click();
    });
    expect(onSetVoiceTypingContextShortcut).toHaveBeenCalledWith('');

    act(() => container.querySelector<HTMLButtonElement>('#shortcuts-subtab-styles')?.click());
    expect(container.querySelector('#vt-styles-section')).not.toBeNull();
    await act(async () => {
      container.querySelector<HTMLInputElement>('#vt-smart-context-toggle')?.click();
    });
    expect(onSaveAiSettings.mock.lastCall?.[0]).toMatchObject({
      voice_typing_smart_context: false,
      llm_provider: BASE_AI_SETTINGS.llm_provider,
    });

    // 3. Switch to AI Polish sub-tab: Thinking-Effort picker stays, while Polish Templates live in Recipes & Templates
    const polishTabBtn = container.querySelector<HTMLButtonElement>('#shortcuts-subtab-polish');
    act(() => {
      polishTabBtn?.click();
    });
    expect(container.querySelector('#vt-polish-templates-section')).toBeNull();
    expect(container.querySelector('#vt-polish-templates-link-row')).not.toBeNull();
    expect(container.querySelector('#vt-reasoning-effort-picker')).not.toBeNull();
    const vtEffortMedBtn = container.querySelector<HTMLButtonElement>('#vt-effort-medium');
    await act(async () => {
      vtEffortMedBtn?.click();
    });
    expect(onSaveAiSettings).toHaveBeenLastCalledWith(
      expect.objectContaining({
        voice_typing_reasoning_effort: 'medium',
      }),
    );

    const openStudioBtn = container.querySelector<HTMLButtonElement>(
      '#open-polish-templates-studio-btn',
    );
    expect(openStudioBtn).not.toBeNull();
    act(() => {
      openStudioBtn?.click();
    });
    expect(onOpenPolishTemplates).toHaveBeenCalledTimes(1);

    // 4. Switch to AI tab: Thinking-Effort picker is hidden for pure API provider, appears for codex_cli
    const aiTabBtn = container.querySelector<HTMLButtonElement>('#settings-tab-ai');
    await act(async () => {
      aiTabBtn?.click();
    });
    await flushMicrotasks();
    expect(container.querySelector('#llm-reasoning-effort-picker')).toBeNull();

    const providerSelect = container.querySelector<HTMLSelectElement>('#llm-provider-select');
    expect(providerSelect).not.toBeNull();
    await act(async () => {
      setFieldValue(providerSelect!, 'codex_cli');
    });
    await flushMicrotasks();

    expect(container.querySelector('#llm-reasoning-effort-picker')).not.toBeNull();
    const llmEffortHighBtn = container.querySelector<HTMLButtonElement>('#llm-effort-high');
    await act(async () => {
      llmEffortHighBtn?.click();
    });
    expect(onSaveAiSettings).toHaveBeenLastCalledWith(
      expect.objectContaining({
        llm_reasoning_effort: 'high',
      }),
    );

    // 5. Verify media ducking, meeting auto-mute, and independent dictation model controls
    const shortcutsTabBtn = container.querySelector<HTMLButtonElement>('#settings-tab-shortcuts');
    await act(async () => {
      shortcutsTabBtn?.click();
    });
    const triggersTabBtn = container.querySelector<HTMLButtonElement>('#shortcuts-subtab-triggers');
    await act(async () => {
      triggersTabBtn?.click();
    });

    expect(container.querySelector('#vt-media-behavior-control')).not.toBeNull();
    expect(container.querySelector('#vt-meeting-mute-control')).not.toBeNull();

    const mediaMuteBtn = container.querySelector<HTMLButtonElement>('#vt-media-behavior-mute');
    await act(async () => {
      mediaMuteBtn?.click();
    });
    expect(onSaveAiSettings).toHaveBeenLastCalledWith(
      expect.objectContaining({
        voice_typing_media_behavior: 'mute',
      }),
    );

    const meetingStayBtn = container.querySelector<HTMLButtonElement>('#vt-meeting-mute-stay_muted');
    await act(async () => {
      meetingStayBtn?.click();
    });
    expect(onSaveAiSettings).toHaveBeenLastCalledWith(
      expect.objectContaining({
        voice_typing_meeting_mute: 'stay_muted',
      }),
    );

    await act(async () => {
      container.querySelector<HTMLButtonElement>('#shortcuts-subtab-polish')?.click();
    });
    await flushMicrotasks();

    const vtProvSelect = container.querySelector<HTMLSelectElement>('#vt-llm-provider-select');
    expect(vtProvSelect).not.toBeNull();
    await act(async () => {
      setFieldValue(vtProvSelect!, 'claude_cli');
    });
    await flushMicrotasks();
    const afterVtProv = onSaveAiSettings.mock.calls.at(-1)?.[0] as AiProviderSettings;
    expect(afterVtProv.voice_typing_llm_provider).toBe('claude_cli');
    expect(afterVtProv.voice_typing_llm_model).toBe('sonnet');
    // Main LLM and Chat LLM stay completely untouched
    expect(afterVtProv.llm_provider).toBe('codex_cli');
    expect(afterVtProv.chat_llm_provider ?? '').toBe('');

    act(() => root.unmount());
    container.remove();
  });

  it('ChatModelSwitcher updates only chat_llm_provider/model independently of dictation settings', async () => {
    const { ChatModelSwitcher } = await import('../components/ChatModelSwitcher');
    const onSaveAiSettings = vi.fn().mockResolvedValue(undefined);
    const onFetchProviderModels = vi.fn().mockResolvedValue(['gpt-6.2-sol', 'gpt-6.2-astra']);

    const initialAi: AiProviderSettings = {
      ...BASE_AI_SETTINGS,
      llm_provider: 'openai',
      llm_model: 'gpt-4o-mini',
      voice_typing_llm_provider: 'claude_cli',
      voice_typing_llm_model: 'haiku',
      chat_llm_provider: '',
      chat_llm_model: '',
    };

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <ChatModelSwitcher
          idPrefix="test-chat-model"
          lang="de"
          aiSettings={initialAi}
          onSaveAiSettings={onSaveAiSettings}
          onFetchProviderModels={onFetchProviderModels}
        />,
      );
    });

    const triggerBtn = container.querySelector<HTMLButtonElement>('#test-chat-model-switcher-btn');
    expect(triggerBtn?.textContent).toContain('gpt-4o-mini');

    await act(async () => {
      triggerBtn?.click();
    });
    await flushMicrotasks();

    const chatProvSelect = container.querySelector<HTMLSelectElement>(
      '#test-chat-model-provider-select',
    );
    expect(chatProvSelect).not.toBeNull();

    await act(async () => {
      setFieldValue(chatProvSelect!, 'codex_cli');
    });
    await flushMicrotasks();

    expect(onSaveAiSettings).toHaveBeenCalledTimes(1);
    const saved = onSaveAiSettings.mock.calls[0][0] as AiProviderSettings;
    expect(saved.chat_llm_provider).toBe('codex_cli');
    expect(saved.chat_llm_model).toBe('default');
    // Dictation & Main LLM remain untouched
    expect(saved.voice_typing_llm_provider).toBe('claude_cli');
    expect(saved.voice_typing_llm_model).toBe('haiku');
    expect(saved.llm_provider).toBe('openai');
    expect(saved.llm_model).toBe('gpt-4o-mini');

    // Re-render with saved override and verify 1-click Reset restores default inheritance
    act(() => {
      root.render(
        <ChatModelSwitcher
          idPrefix="test-chat-model"
          lang="de"
          aiSettings={saved}
          onSaveAiSettings={onSaveAiSettings}
          onFetchProviderModels={onFetchProviderModels}
        />,
      );
    });
    const resetBtn = container.querySelector<HTMLButtonElement>('#test-chat-model-reset-btn');
    expect(resetBtn).not.toBeNull();
    await act(async () => {
      resetBtn?.click();
    });
    const resetSaved = onSaveAiSettings.mock.calls.at(-1)?.[0] as AiProviderSettings;
    expect(resetSaved.chat_llm_provider).toBe('');
    expect(resetSaved.chat_llm_model).toBe('');
    expect(resetSaved.voice_typing_llm_model).toBe('haiku');

    act(() => root.unmount());
    container.remove();
  });
});

describe('RecipesStudioView Feinschliff-Templates & 3-Band Radial HUD Center', () => {
  it('supports full CRUD and default reset for voice typing polish templates inside Recipes & Templates', async () => {
    let currentSettings: AiProviderSettings = {
      ...BASE_AI_SETTINGS,
      voice_typing_templates: [...DEFAULT_DICTATION_POLISH_TEMPLATES],
      voice_typing_polish_style: 'clean',
    };
    const onSaveAiSettings = vi.fn(async (next: AiProviderSettings) => {
      currentSettings = next;
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    const renderStudio = () => {
      act(() => {
        root.render(
          <RecipesStudioView
            lang="de"
            initialTab="polish"
            recipes={[]}
            templates={[]}
            defaultTemplateId="general"
            aiSettings={currentSettings}
            onSaveAiSettings={onSaveAiSettings}
            onSaveRecipe={async () => {}}
            onDeleteRecipe={async () => {}}
            onRunRecipeInToday={async () => {}}
            onSaveTemplate={async () => {}}
            onDeleteTemplate={async () => {}}
            onResetTemplate={async () => {}}
            onSetDefaultTemplate={async () => {}}
          />,
        );
      });
    };

    renderStudio();
    expect(container.querySelector('#studio-tab-polish')?.classList.contains('active')).toBe(true);
    expect(container.querySelector('#vt-polish-templates-section')).not.toBeNull();

    // Create a new polish template
    act(() => {
      container.querySelector<HTMLButtonElement>('#add-vt-template-btn')?.click();
    });
    const nameInput = container.querySelector<HTMLInputElement>('#polish-template-name-input')!;
    const promptInput = container.querySelector<HTMLTextAreaElement>('#polish-template-prompt-input')!;
    const form = container.querySelector<HTMLFormElement>('#vt-polish-template-form')!;
    act(() => {
      setFieldValue(nameInput, 'E-Mail');
      setFieldValue(promptInput, 'Formuliere eine kurze, höfliche E-Mail.');
    });
    await act(async () => {
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    });
    renderStudio();
    expect(currentSettings.voice_typing_templates).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          name: 'E-Mail',
          prompt: 'Formuliere eine kurze, höfliche E-Mail.',
        }),
      ]),
    );

    // Edit an existing template ('clean')
    act(() => {
      container.querySelector<HTMLElement>('#vt-template-row-clean')?.click();
    });
    act(() => {
      setFieldValue(
        container.querySelector<HTMLInputElement>('#polish-template-name-input')!,
        'Präzise',
      );
      setFieldValue(
        container.querySelector<HTMLTextAreaElement>('#polish-template-prompt-input')!,
        'Straffe den Text auf das Wesentliche.',
      );
    });
    await act(async () => {
      container
        .querySelector<HTMLFormElement>('#vt-polish-template-form')
        ?.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    });
    renderStudio();
    expect(currentSettings.voice_typing_templates).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          id: 'clean',
          name: 'Präzise',
          prompt: 'Straffe den Text auf das Wesentliche.',
        }),
      ]),
    );

    // Delete 'bullets' template
    act(() => {
      container.querySelector<HTMLElement>('#vt-template-row-bullets')?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('#delete-vt-template-bullets')?.click();
    });
    renderStudio();
    expect(currentSettings.voice_typing_templates?.some((t) => t.id === 'bullets')).toBe(false);

    // Restore default templates
    await act(async () => {
      container.querySelector<HTMLButtonElement>('#reset-vt-templates-btn')?.click();
    });
    renderStudio();
    expect(currentSettings.voice_typing_templates).toEqual(DEFAULT_DICTATION_POLISH_TEMPLATES);

    act(() => root.unmount());
    container.remove();
  });

  it('renders 3-band Radial HUD center (top green Ok, live mic bars, bottom Esc) reacting to voice_typing_audio_level', async () => {
    expect(isRadialConfirmCapDelta(0, -30)).toBe(true);
    expect(isRadialConfirmCapDelta(0, 0)).toBe(false);
    expect(isRadialConfirmCapDelta(0, 30)).toBe(false);

    let eventHandler: ((ev: { event: string; payload: unknown }) => void) | null = null;
    subscribeBacktextEventsMock.mockImplementation((cb) => {
      eventHandler = cb;
      return () => {
        eventHandler = null;
      };
    });
    callRpcMock.mockImplementation(async (method: string) => {
      if (method === 'get_daemon_telemetry') return BASE_TELEMETRY;
      if (method === 'get_ai_settings') {
        return {
          ...BASE_AI_SETTINGS,
          voice_typing_hud_detail: 'radial',
          voice_typing_trigger_mode: 'toggle',
        };
      }
      return { ok: true };
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(<DictationHud />);
    });
    await flushMicrotasks();

    // Verify 3 distinct bands inside the active center circle
    const okBtn = container.querySelector<HTMLButtonElement>('#hud-radial-confirm-btn');
    const micViz = container.querySelector<HTMLDivElement>('#hud-radial-mic-visualizer');
    const escBtn = container.querySelector<HTMLButtonElement>('#hud-radial-cancel-btn');
    expect(okBtn).not.toBeNull();
    expect(okBtn?.textContent).toContain('Ok');
    expect(micViz).not.toBeNull();
    expect(escBtn).not.toBeNull();
    expect(escBtn?.textContent).toContain('Esc');

    // Measure quiet bar height, then push high live mic audio level event and verify bars grow
    const barsBefore = Array.from(
      micViz!.querySelectorAll<HTMLSpanElement>('.dictation-radial-mic-bar'),
    ).map((el) => Number.parseFloat(el.style.height));
    expect(barsBefore).toHaveLength(5);

    act(() => {
      eventHandler?.({
        event: 'voice_typing_audio_level',
        payload: { level: 0.72 },
      });
    });
    await flushMicrotasks();

    const barsLoud = Array.from(
      micViz!.querySelectorAll<HTMLSpanElement>('.dictation-radial-mic-bar'),
    ).map((el) => Number.parseFloat(el.style.height));
    expect(Math.max(...barsLoud)).toBeGreaterThan(Math.max(...barsBefore));

    // Clicking top green Ok button submits/finishes dictation
    await act(async () => {
      okBtn?.click();
    });
    expect(callRpcMock).toHaveBeenCalledWith('toggle_voice_typing', { mode: 'system' });

    act(() => root.unmount());
    container.remove();
  });
});
