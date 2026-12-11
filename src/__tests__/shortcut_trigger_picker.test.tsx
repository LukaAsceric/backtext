import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type NativeModifierPayload = {
  fn_key: boolean;
  option: boolean;
  command: boolean;
  control: boolean;
  shift: boolean;
  left_option?: boolean;
  right_option?: boolean;
  left_command?: boolean;
  right_command?: boolean;
  left_control?: boolean;
  right_control?: boolean;
  left_shift?: boolean;
  right_shift?: boolean;
};

const { invokeMock, listenMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  listenMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: listenMock,
}));

import { ShortcutTriggerPicker } from '../components/ShortcutTriggerPicker';

const ALL_MODS_UP: NativeModifierPayload = {
  fn_key: false,
  option: false,
  command: false,
  control: false,
  shift: false,
  left_option: false,
  right_option: false,
  left_command: false,
  right_command: false,
  left_control: false,
  right_control: false,
  left_shift: false,
  right_shift: false,
};

let container: HTMLDivElement | null = null;
let root: Root | null = null;
let nativeListener: ((event: { payload: NativeModifierPayload }) => void) | null = null;
let nativeUnlistenSpy = vi.fn();

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function unmountPicker() {
  if (root) {
    act(() => {
      root!.unmount();
    });
    root = null;
  }
  container?.remove();
  container = null;
}

function mountPicker(
  onApply: (next: string) => void | Promise<void> = vi.fn(),
  props: { value?: string; displayLabel?: string; presets?: { value: string; label: string }[] } = {},
): HTMLDivElement {
  unmountPicker();
  const el = document.createElement('div');
  document.body.appendChild(el);
  container = el;
  root = createRoot(el);
  act(() => {
    root!.render(
      <ShortcutTriggerPicker
        id="vt-shortcut-picker"
        lang="de"
        value={props.value ?? 'Modifier:Fn'}
        displayLabel={props.displayLabel ?? 'Fn'}
        presets={props.presets}
        onApply={onApply}
      />,
    );
  });
  return el;
}

async function startRecording() {
  const btn = container?.querySelector<HTMLButtonElement>('#vt-shortcut-picker-record-btn');
  expect(btn).not.toBeNull();
  act(() => {
    btn!.click();
  });
  await flushMicrotasks();
}

beforeEach(() => {
  (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
  nativeListener = null;
  nativeUnlistenSpy = vi.fn();
  invokeMock.mockResolvedValue(undefined);
  listenMock.mockImplementation(
    async (_eventName: string, handler: (event: { payload: NativeModifierPayload }) => void) => {
      nativeListener = handler;
      return nativeUnlistenSpy;
    },
  );
});

afterEach(() => {
  if (root) {
    act(() => {
      root!.unmount();
    });
    root = null;
  }
  container?.remove();
  container = null;
  vi.useRealTimers();
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  invokeMock.mockReset();
  listenMock.mockReset();
});

describe('ShortcutTriggerPicker', () => {
  it('renders only the record custom key button when presets are omitted', () => {
    mountPicker();

    const recordBtn = container?.querySelector<HTMLButtonElement>('#vt-shortcut-picker-record-btn');
    const presetRow = container?.querySelector('.shortcut-preset-row');
    expect(recordBtn?.textContent).toContain('Eigene Taste aufzeichnen…');
    expect(presetRow).toBeNull();
  });

  it('records a single Left Option tap as Modifier:LeftOption and Right Option as Modifier:RightOption', async () => {
    vi.useFakeTimers();
    const onApplyLeft = vi.fn();
    mountPicker(onApplyLeft);
    await startRecording();

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltLeft', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Alt', code: 'AltLeft' }));
    });

    expect(onApplyLeft).not.toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(400);
    });

    expect(onApplyLeft).toHaveBeenCalledTimes(1);
    expect(onApplyLeft).toHaveBeenCalledWith('Modifier:LeftOption');

    // Now test specifically Right Option
    act(() => {
      root!.unmount();
      root = null;
    });
    container?.remove();
    container = null;

    const onApplyRight = vi.fn();
    mountPicker(onApplyRight);
    await startRecording();

    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, option: true, right_option: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltRight', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Alt', code: 'AltRight' }));
      nativeListener!({ payload: ALL_MODS_UP });
    });

    act(() => {
      vi.advanceTimersByTime(400);
    });

    expect(onApplyRight).toHaveBeenCalledTimes(1);
    expect(onApplyRight).toHaveBeenCalledWith('Modifier:RightOption');
  });

  it('records double-tap Right Option as DoubleTap:RightOption immediately', async () => {
    vi.useFakeTimers();
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltRight', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Alt', code: 'AltRight' }));
    });

    act(() => {
      vi.advanceTimersByTime(150);
    });

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltRight', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Alt', code: 'AltRight' }));
    });

    expect(onApply).toHaveBeenCalledTimes(1);
    expect(onApply).toHaveBeenCalledWith('DoubleTap:RightOption');
  });

  it('records multi-modifier chord Fn + RightOption as Modifier:Fn+RightOption and generalizes via one-click button', async () => {
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      nativeListener!({
        payload: { ...ALL_MODS_UP, fn_key: true, option: true, right_option: true },
      });
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      nativeListener!({ payload: ALL_MODS_UP });
    });

    expect(onApply).toHaveBeenCalledTimes(1);
    expect(onApply).toHaveBeenCalledWith('Modifier:Fn+RightOption');

    const onGeneralize = vi.fn();
    const generalizedEl = mountPicker(onGeneralize, {
      value: 'Modifier:Fn+RightOption',
      displayLabel: 'Fn + Rechte ⌥',
    });
    const anySideBtn = generalizedEl.querySelector<HTMLButtonElement>(
      '#vt-shortcut-picker-any-side-btn',
    );
    expect(anySideBtn).not.toBeNull();
    act(() => {
      anySideBtn!.click();
    });
    expect(onGeneralize).toHaveBeenCalledWith('Modifier:Fn+Option');
  });

  it('captures Fn+Space, RightOption+D, and standalone F13 cleanly', async () => {
    const onApplyFnSpace = vi.fn();
    mountPicker(onApplyFnSpace);
    await startRecording();

    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', code: 'Space' }));
    });
    expect(onApplyFnSpace).toHaveBeenCalledWith('Fn+Space');

    const onApplyRightD = vi.fn();
    mountPicker(onApplyRightD);
    await startRecording();

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltRight', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'd', code: 'KeyD', altKey: true }));
    });
    expect(onApplyRightD).toHaveBeenCalledWith('RightOption+D');

    const onApplyF13 = vi.fn();
    mountPicker(onApplyF13);
    await startRecording();

    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F13', code: 'F13' }));
    });
    expect(onApplyF13).toHaveBeenCalledWith('F13');
  });

  it('captures native Fn single tap and double tap without DOM double-counting', async () => {
    vi.useFakeTimers();
    const onApplySingle = vi.fn();
    mountPicker(onApplySingle);
    await startRecording();
    expect(nativeListener).not.toBeNull();

    // Overlapping native Fn + DOM Unidentified/Fn events must collapse to one press/release
    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Unidentified', code: '' }));
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Fn', code: 'Fn' }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Fn', code: 'Fn' }));
      nativeListener!({ payload: ALL_MODS_UP });
    });

    expect(onApplySingle).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(400);
    });
    expect(onApplySingle).toHaveBeenCalledTimes(1);
    expect(onApplySingle).toHaveBeenCalledWith('Modifier:Fn');

    // Double-tap native Fn within 400ms
    act(() => {
      root!.unmount();
      root = null;
    });
    container?.remove();
    container = null;

    const onApplyDouble = vi.fn();
    mountPicker(onApplyDouble);
    await startRecording();

    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      nativeListener!({ payload: ALL_MODS_UP });
    });
    act(() => {
      vi.advanceTimersByTime(150);
    });
    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      nativeListener!({ payload: ALL_MODS_UP });
    });

    expect(onApplyDouble).toHaveBeenCalledTimes(1);
    expect(onApplyDouble).toHaveBeenCalledWith('DoubleTap:Fn');
  });

  it('captures standard modifier + key combo Alt+Shift+D cleanly', async () => {
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    act(() => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Alt', code: 'AltLeft', altKey: true }),
      );
      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'Shift',
          code: 'ShiftLeft',
          altKey: true,
          shiftKey: true,
        }),
      );
      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'D',
          code: 'KeyD',
          altKey: true,
          shiftKey: true,
        }),
      );
    });

    expect(onApply).toHaveBeenCalledTimes(1);
    expect(onApply).toHaveBeenCalledWith('Alt+Shift+D');
  });

  it('captures standalone F5 without triggering a false Modifier:Fn', async () => {
    vi.useFakeTimers();
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    act(() => {
      // Simulate macOS HID setting SecondaryFn when F5 is pressed
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F5', code: 'F5' }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'F5', code: 'F5' }));
      nativeListener!({ payload: ALL_MODS_UP });
    });

    act(() => {
      vi.advanceTimersByTime(500);
    });

    expect(onApply).toHaveBeenCalledTimes(1);
    expect(onApply).toHaveBeenCalledWith('F5');
  });

  it('ignores non-bindable ArrowDown even if macOS sets SecondaryFn flag', async () => {
    vi.useFakeTimers();
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', code: 'ArrowDown' }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'ArrowDown', code: 'ArrowDown' }));
      nativeListener!({ payload: ALL_MODS_UP });
    });

    act(() => {
      vi.advanceTimersByTime(500);
    });

    expect(onApply).not.toHaveBeenCalled();
  });

  it('cancels recording on Escape and restores shortcuts via stopNativeShortcutRecording', async () => {
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    expect(invokeMock).toHaveBeenCalledWith('start_shortcut_recording');

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape' }));
    });
    await flushMicrotasks();

    expect(onApply).not.toHaveBeenCalled();
    expect(invokeMock).toHaveBeenCalledWith('stop_shortcut_recording');
    expect(nativeUnlistenSpy).toHaveBeenCalledTimes(1);
    expect(container?.querySelector('#vt-shortcut-picker-record-btn')).not.toBeNull();
  });
});
