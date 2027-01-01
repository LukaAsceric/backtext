import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AppShortcuts } from '../components/AppShortcuts';
import { NAV_SHORTCUT_ORDER, isTypingTarget, resolveAppShortcut } from '../lib/appShortcuts';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ev = (key: string, init: KeyboardEventInit = {}) =>
  new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });

describe('resolveAppShortcut', () => {
  it('maps Cmd+1–7 and Cmd+, to the sidebar pages, also while typing', () => {
    NAV_SHORTCUT_ORDER.forEach((nav, i) => {
      const e = ev(String(i + 1), { metaKey: true, code: `Digit${i + 1}` });
      expect(resolveAppShortcut(e, true)).toEqual({ type: 'navigate', nav });
    });
    expect(resolveAppShortcut(ev(',', { metaKey: true }), true)).toEqual({
      type: 'navigate',
      nav: 'settings',
    });
  });

  it('leaves zoom, chat, formatting and system combos alone', () => {
    for (const key of ['0', '+', '-', 'k', 'b', 'i', 'c', 'v', 'w', 'q', 's']) {
      expect(resolveAppShortcut(ev(key, { metaKey: true, code: `Key${key}` }), false)).toBeNull();
    }
    expect(resolveAppShortcut(ev('f', { metaKey: true, ctrlKey: true }), false)).toBeNull();
  });

  it('reads meeting tabs from the key code and help on German layouts', () => {
    expect(
      resolveAppShortcut(ev('“', { metaKey: true, altKey: true, code: 'Digit2' }), false),
    ).toEqual({ type: 'meeting-tab', tab: 'enhanced' });
    expect(
      resolveAppShortcut(ev('/', { metaKey: true, shiftKey: true, code: 'Digit7' }), false),
    ).toEqual({ type: 'toggle-help' });
    expect(resolveAppShortcut(ev('?', { shiftKey: true, code: 'Minus' }), false)).toEqual({
      type: 'toggle-help',
    });
  });

  it('never fires plain keys while typing', () => {
    for (const key of ['j', 'k', 'e', '?', 'ArrowDown']) {
      expect(resolveAppShortcut(ev(key), true)).toBeNull();
    }
    expect(isTypingTarget(document.createElement('textarea'))).toBe(true);
    const box = document.createElement('input');
    box.type = 'checkbox';
    expect(isTypingTarget(box)).toBe(false);
  });
});

describe('AppShortcuts', () => {
  let cleanup: (() => void) | null = null;
  afterEach(() => {
    cleanup?.();
    cleanup = null;
  });

  function setup(children: React.ReactNode = null, helpOpen = false) {
    const fns = {
      onHelpOpenChange: vi.fn(),
      onNavigate: vi.fn(),
      onNewMeeting: vi.fn(),
      onStopMeeting: vi.fn(),
      onToggleSidebar: vi.fn(),
      onSearchSettings: vi.fn(),
      onSearchAll: vi.fn(),
      onLeaveChat: vi.fn(),
    };
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() =>
      root.render(
        <>
          <main>{children}</main>
          <AppShortcuts lang="de" helpOpen={helpOpen} {...fns} />
        </>,
      ),
    );
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    const press = (key: string, init?: KeyboardEventInit) => {
      const e = ev(key, init);
      act(() => {
        (document.activeElement ?? document.body).dispatchEvent(e);
      });
      return e;
    };
    return { ...fns, press, container };
  }

  it('navigates, closes the chat and starts only one recording on key repeat', () => {
    const t = setup();
    t.press('2', { metaKey: true, code: 'Digit2' });
    expect(t.onNavigate).toHaveBeenCalledWith('tasks');
    expect(t.onLeaveChat).toHaveBeenCalled();
    t.press('n', { metaKey: true });
    t.press('n', { metaKey: true, repeat: true });
    expect(t.onNewMeeting).toHaveBeenCalledTimes(1);
    t.press('E', { metaKey: true, shiftKey: true });
    expect(t.onStopMeeting).toHaveBeenCalledTimes(1);
    t.press('P', { metaKey: true, shiftKey: true });
    expect(t.onSearchSettings).toHaveBeenCalledTimes(1);
  });

  it('moves through rows with J/K, starting at the selected one, and toggles a task with E', () => {
    const toggle = vi.fn();
    const t = setup(
      ['a', 'b', 'c'].map((id) => (
        <div key={id} id={id} tabIndex={0} className={`tasks-row ${id === 'b' ? 'selected' : ''}`}>
          <button type="button" className="today-action-check" onClick={() => toggle(id)} />
        </div>
      )),
    );
    expect(t.press('ArrowDown').defaultPrevented).toBe(false);
    t.press('j');
    expect(document.activeElement?.id).toBe('b');
    t.press('ArrowDown');
    t.press('j');
    expect(document.activeElement?.id).toBe('c');
    t.press('k');
    t.press('e');
    expect(toggle).toHaveBeenCalledWith('b');
  });

  it('focuses the page search with Cmd+F and steps into results with ArrowDown', () => {
    const t = setup(
      <>
        <input id="tasks-search-input" />
        <div id="row" tabIndex={0} className="tasks-row" />
      </>,
    );
    t.press('f', { metaKey: true });
    expect(document.activeElement?.id).toBe('tasks-search-input');
    t.press('ArrowDown');
    expect(document.activeElement?.id).toBe('row');
  });

  it('stays quiet behind dialogs and while a shortcut is being recorded', () => {
    const t = setup(<div role="dialog" />);
    t.press('n', { metaKey: true });
    t.container.querySelector('main')!.innerHTML = '<div class="shortcut-recorder-live"></div>';
    t.press('1', { metaKey: true, code: 'Digit1' });
    expect(t.onNewMeeting).not.toHaveBeenCalled();
    expect(t.onNavigate).not.toHaveBeenCalled();
  });

  it('shows the overview and closes it with Escape or ?', () => {
    const t = setup(null, true);
    expect(t.container.querySelector('#shortcut-help')?.textContent).toContain('Neue Aufnahme starten');
    t.press('Escape');
    t.press('?', { shiftKey: true });
    expect(t.onHelpOpenChange.mock.calls).toEqual([[false], [false]]);
  });
});
