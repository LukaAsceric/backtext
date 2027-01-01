import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/ipc')>()),
  callRpc: vi.fn(() => new Promise(() => {})),
}));

import { SettingsSearch } from '../components/SettingsSearch';
import { SETTINGS_SEARCH_INDEX, searchSettings, type SettingsTarget } from '../lib/settingsSearch';
import { SettingsView } from '../views/SettingsView';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// jsdom has no layout
Element.prototype.scrollIntoView = () => {};

const noop = async () => {};
const handlers = Object.fromEntries(
  [
    'onSaveAiSettings',
    'onUpsertCustomLlmEndpoint',
    'onDeleteCustomLlmEndpoint',
    'onOpenSetupGuide',
    'onOpenShortcutHelp',
    'onOpenPolishTemplates',
    'onRefreshPermissions',
  ].map((name) => [name, noop]),
);
const BASE_PROPS = {
  ...handlers,
  onFetchProviderModels: async () => [],
  lang: 'de',
  profile: { auto_record_meetings: true, consent_reminder_enabled: true },
  permissions: { platform: 'macos', accessibility_granted: true },
  telemetry: {},
  aiSettings: {
    llm_provider: 'openai',
    llm_model: '',
    embedding_provider: 'local',
    stt_provider: 'local_nemotron',
    voice_typing_polish_mode: 'router',
  },
  nemotronModels: [],
  ollamaModels: [],
  calendarFeeds: [],
  dictations: [],
  updateInfo: null,
  updateProgress: null,
  mcpPolicy: { enabled: true, http_port: 39421 },
  mcpSnippets: {},
  mcpAuditLogs: [],
  privacyShield: {
    settings: { capture_mode: 'all_except_excluded', scrub_secrets_enabled: true },
    apps: [],
    websites: [],
    window_rules: [],
  },
} as unknown as React.ComponentProps<typeof SettingsView>;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

function mount() {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return { container, render: (node: React.ReactNode) => act(() => root.render(node)) };
}

describe('searchSettings', () => {
  it('finds settings by label, by synonym and across umlauts', () => {
    expect(searchSettings('dock', 'de')[0].label.de).toBe('Aus dem Dock ausblenden');
    expect(searchSettings('worterbuch', 'de')[0].label.de).toBe('Wörterbuch');
    expect(searchSettings('hotkey hover', 'de')[0].targets).toEqual(['#hover-shortcut-picker']);
    expect(searchSettings('microphone', 'de').map((e) => e.label.de)).toContain('Berechtigung: Mikrofon');
    expect(searchSettings('xyzzy', 'de')).toEqual([]);
  });
});

describe('SettingsView navigation', () => {
  it('has one level only and can reveal every setting the search lists', async () => {
    const { container, render } = mount();
    const onShown = vi.fn();
    for (const entry of SETTINGS_SEARCH_INDEX) {
      const target: SettingsTarget = { tab: entry.tab, targets: entry.targets };
      await render(
        <SettingsView {...BASE_PROPS} searchTarget={target} onSearchTargetShown={onShown} />,
      );
      expect(container.querySelector(`#settings-tab-${entry.tab}.active`), entry.label.de).not.toBeNull();
      expect(container.querySelector('.settings-search-hit'), entry.label.de).not.toBeNull();
      expect(container.querySelector('[role="tab"]')).toBeNull();
      container.querySelectorAll('.settings-search-hit').forEach((el) => el.classList.remove('settings-search-hit'));
    }
    expect(onShown).toHaveBeenCalledTimes(SETTINGS_SEARCH_INDEX.length);
  });
});

describe('SettingsSearch', () => {
  it('filters while typing and opens the chosen setting with the keyboard', async () => {
    const { container, render } = mount();
    const onSelect = vi.fn();
    const onClose = vi.fn();
    await render(<SettingsSearch lang="de" onSelect={onSelect} onClose={onClose} />);
    const input = container.querySelector<HTMLInputElement>('#settings-search-field')!;
    expect(document.activeElement).toBe(input);
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, 'berechtigung');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.querySelectorAll('[role="option"]')).toHaveLength(4);
    const press = (key: string) =>
      act(() => {
        input.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
      });
    press('ArrowDown');
    press('Enter');
    expect(onSelect.mock.calls[0][0].targets).toEqual(['#permission-screen']);
    press('Escape');
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
