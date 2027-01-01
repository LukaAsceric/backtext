import React, { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { SetupGuide } from '../components/SetupGuide';
import { UsageStatsNotice } from '../components/UsageStatsNotice';
import type { UsageStatsInfo } from '../types';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
Element.prototype.scrollIntoView ??= () => {};

const FRESH: UsageStatsInfo = { available: true, enabled: true, notice_shown: false };
const noop = async () => {};
const DATA = {
  permissions: { platform: 'macos' },
  ai_settings: {},
  telemetry: {},
  profile: {},
  meetings: [],
  dictations: [],
  ollama_models: [],
};

let root: Root | null = null;
let container: HTMLElement;

function render(node: React.ReactNode) {
  if (!root) {
    container = document.body.appendChild(document.createElement('div'));
    root = createRoot(container);
  }
  act(() => root?.render(node));
}

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container.remove();
});

function guide(stats: UsageStatsInfo, open: boolean, onSet: (enabled: boolean) => void) {
  const props = {
    lang: 'de',
    open,
    data: DATA,
    usageStats: stats,
    onSetUsageStatsEnabled: onSet,
    voiceTypingActive: false,
    onClose: noop,
    onNavigate: noop,
    onRequestPermission: noop,
    onRefreshPermissions: noop,
    onToggleVoiceTyping: noop,
    onOpenGranolaImport: noop,
    onStartAdhocMeeting: noop,
  } as unknown as React.ComponentProps<typeof SetupGuide>;
  return <SetupGuide {...props} />;
}

describe('usage stats notice', () => {
  it('informs in the welcome step and confirms only after leaving it', () => {
    const onSet = vi.fn();
    render(guide(FRESH, true, onSet));
    expect(container.querySelector('#setup-usage-stats-toggle')).not.toBeNull();
    expect(container.textContent).toContain('pro Land');
    expect(onSet).not.toHaveBeenCalled();

    render(guide(FRESH, false, onSet));
    expect(onSet).toHaveBeenCalledTimes(1);
    expect(onSet).toHaveBeenCalledWith(true);
  });

  it('does not overwrite a choice made in the guide', () => {
    const onSet = vi.fn();
    render(guide(FRESH, true, onSet));
    act(() => container.querySelector<HTMLInputElement>('#setup-usage-stats-toggle')?.click());
    expect(onSet).toHaveBeenLastCalledWith(false);

    const off = { available: true, enabled: false, notice_shown: true };
    render(guide(off, true, onSet));
    render(guide(off, false, onSet));
    expect(onSet).toHaveBeenCalledTimes(1);
  });

  it('stays silent in builds without a counting server', () => {
    const onSet = vi.fn();
    const unavailable = { ...FRESH, available: false };
    render(guide(unavailable, true, onSet));
    expect(container.querySelector('#setup-usage-stats-toggle')).toBeNull();
    render(guide(unavailable, false, onSet));
    expect(onSet).not.toHaveBeenCalled();
  });

  it('lets existing users keep or turn off counting with one click', () => {
    const onDecide = vi.fn();
    render(<UsageStatsNotice lang="de" stats={FRESH} onDecide={onDecide} />);
    const [off, ok] = Array.from(container.querySelectorAll('button'));
    act(() => off.click());
    act(() => ok.click());
    expect(onDecide.mock.calls).toEqual([[false], [true]]);
  });
});
