import { readFileSync } from 'node:fs';
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

let emit: ((ev: { event: string; payload: unknown }) => void) | null = null;
vi.mock('../lib/ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/ipc')>()),
  callRpc: vi.fn(() => new Promise(() => {})),
  isTauriRuntime: () => false,
  subscribeBacktextEvents: (cb: NonNullable<typeof emit>) => {
    emit = cb;
    return () => {};
  },
}));

import { DictationHud } from '../components/DictationHud';
import { VoiceTypingWebPill } from '../components/VoiceTypingWebPill';
import { describeDictationContext } from '../lib/dictationContext';
import { searchSettings } from '../lib/settingsSearch';
import { parseVoiceEditStatus } from '../lib/voiceEditStatus';
import type { VoiceTypingStatePayload } from '../types';
import { SettingsView } from '../views/SettingsView';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const UNCHANGED = 'nichts geändert';

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  localStorage.clear();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const payload = (status: string): VoiceTypingStatePayload => ({
  active: false,
  mode: 'system',
  status,
  text: null,
  target_app: 'Notes',
  with_screen_context: false,
});

describe('voice edit setting', () => {
  const renderSettings = async (aiSettings: object) => {
    const onSaveAiSettings = vi.fn(async () => {});
    const props = {
      onSaveAiSettings,
      onFetchProviderModels: async () => [],
      onSetVoiceTypingContextShortcut: async () => {},
      initialTab: 'shortcuts',
      lang: 'de',
      profile: {},
      permissions: { platform: 'macos', accessibility_granted: true },
      telemetry: {},
      aiSettings: { llm_provider: 'openai', llm_model: '', stt_provider: 'local_nemotron', ...aiSettings },
      nemotronModels: [],
      ollamaModels: [],
      calendarFeeds: [],
      dictations: [],
      mcpPolicy: {},
      mcpSnippets: {},
      mcpAuditLogs: [],
      privacyShield: { settings: {}, apps: [], websites: [], window_rules: [] },
    } as unknown as React.ComponentProps<typeof SettingsView>;
    await act(async () => root.render(<SettingsView {...props} />));
    return onSaveAiSettings;
  };
  const toggle = () => container.querySelector<HTMLInputElement>('#voice-edit-selection-toggle')!;

  it('is on by default and saves the new value', async () => {
    const onSave = await renderSettings({});
    expect(toggle().checked).toBe(true);
    await act(async () => toggle().click());
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ voice_typing_edit_selection: false }),
    );
    expect(toggle().checked).toBe(false);
  });

  it('shows a stored "off"', async () => {
    await renderSettings({ voice_typing_edit_selection: false });
    expect(toggle().checked).toBe(false);
  });

  it('is found by the settings search', () => {
    for (const [query, lang] of [
      ['markierten text', 'de'],
      ['selected text', 'en'],
    ] as const) {
      const hits = searchSettings(query, lang);
      expect(hits.some((h) => h.targets.includes('#voice-edit-selection-toggle'))).toBe(true);
    }
  });
});

describe('voice edit status', () => {
  it('knows every status the backend sends', () => {
    const rust = readFileSync('src-tauri/src/controller/voice_edit.rs', 'utf8');
    const reasons = [...rust.matchAll(/Self::\w+ => "([^"]+)"/g)].map((m) => m[1]);
    expect(reasons).toHaveLength(8);
    for (const reason of reasons) {
      expect(parseVoiceEditStatus(payload(`${reason} · ${UNCHANGED}`))?.phase).toBe('unchanged');
    }
    const fixed = (name: string) => rust.match(new RegExp(`${name}: &str = "([^"]+)"`))![1];
    expect(fixed('VOICE_EDIT_UNCHANGED_SUFFIX')).toBe(UNCHANGED);
    expect(parseVoiceEditStatus(payload(fixed('VOICE_EDIT_WORKING_STATUS')))?.phase).toBe('working');
    expect(parseVoiceEditStatus(payload(fixed('VOICE_EDIT_DONE_STATUS')))?.phase).toBe('done');
    expect(parseVoiceEditStatus(payload('In Notes eingefügt'))).toBeNull();
  });

  it.each(['minimal', 'radial', 'detailed'])('is readable without text in the %s HUD', (detail) => {
    localStorage.setItem('backtext-hud-detail', detail);
    act(() => root.render(<DictationHud />));
    const show = (status: string) => {
      act(() => emit?.({ event: 'voice_typing_state_changed', payload: payload(status) }));
      return container.querySelector('#global-dictation-hud')!;
    };

    let hud = show('Bearbeite Auswahl…');
    expect(hud.textContent).toContain(detail === 'radial' ? 'Bearbeite…' : 'Bearbeite Auswahl…');
    expect(hud.querySelector('.processing')).not.toBeNull();

    hud = show(`Auswahl zu lang · ${UNCHANGED}`);
    expect(hud.textContent).toContain(detail === 'radial' ? 'Zu lang' : 'Auswahl zu lang');
    expect(hud.querySelector('.error')).not.toBeNull();

    hud = show('Auswahl geändert');
    expect(hud.textContent).toContain(detail === 'radial' ? 'Geändert' : 'Auswahl geändert');
    expect(hud.querySelector('.done')).not.toBeNull();
    expect(hud.textContent).not.toContain('Sprich jetzt');
  });

  it.each([
    ['STT-Fehler: Metal crashed', 'Spracherkennung ausgefallen', 'Ausgefallen'],
    ['Keine Sprache erkannt', 'Keine Sprache erkannt', 'Keine Sprache'],
    ['Mikrofon-Aufnahme ohne Ton. Bitte noch einmal.', 'Kein Ton vom Mikrofon', 'Kein Ton'],
    ['Kein aktives Mikrofon-Eingabegerät gefunden.', 'Mikrofon nicht verfügbar', 'Mikrofon'],
    [
      'Mikrofon-Berechtigung in macOS Systemeinstellungen nicht erteilt.',
      'Mikrofon nicht erlaubt',
      'Mikrofon',
    ],
  ])('names the reason of a failed dictation: %s', (status, label, shortLabel) => {
    for (const detail of ['minimal', 'radial']) {
      localStorage.setItem('backtext-hud-detail', detail);
      act(() => root.render(<DictationHud key={detail} />));
      act(() => emit?.({ event: 'voice_typing_state_changed', payload: payload(status) }));
      const hud = container.querySelector('#global-dictation-hud')!;
      expect(hud.textContent).toContain(detail === 'radial' ? shortLabel : label);
      expect(hud.querySelector('.error')).not.toBeNull();
    }
  });

  it('is translated in the pill of the main window', () => {
    act(() =>
      root.render(
        <VoiceTypingWebPill
          {...({
            lang: 'en',
            aiSettings: {},
            voiceTypingState: payload(`Keine KI-Antwort · ${UNCHANGED}`),
          } as unknown as React.ComponentProps<typeof VoiceTypingWebPill>)}
        />,
      ),
    );
    expect(container.textContent).toContain('No AI answer');
    expect(container.querySelector('.error')).not.toBeNull();
  });
});

it('describes an edit in the dictation history', () => {
  const ctx = {
    status: 'applied',
    app_category: 'other',
    style: 'auto',
    field_text_used: true,
    name_hints: 2,
    edited_selection: true,
  } as const;
  expect(describeDictationContext(ctx, 'de')).toEqual(['Anweisung für markierten Text']);
  expect(describeDictationContext({ ...ctx, site: 'example.com' }, 'en')).toEqual([
    'Instruction for selected text',
    'example.com',
  ]);
});
