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

  it('subscribes to native modifier listener BEFORE invoking start_shortcut_recording', async () => {
    const order: string[] = [];
    listenMock.mockImplementation(
      async (_eventName: string, handler: (event: { payload: NativeModifierPayload }) => void) => {
        order.push('listen');
        nativeListener = handler;
        return nativeUnlistenSpy;
      },
    );
    invokeMock.mockImplementation(async (cmd: string) => {
      order.push(`invoke:${cmd}`);
      return undefined;
    });

    mountPicker(vi.fn());
    await startRecording();

    expect(order).toEqual(['listen', 'invoke:start_shortcut_recording']);
  });

  it('distinguishes Left/Right Control, Shift, and Command modifiers cleanly', async () => {
    vi.useFakeTimers();
    const cases: Array<{ key: string; code: string; flag: Partial<KeyboardEventInit>; expected: string }> = [
      { key: 'Control', code: 'ControlLeft', flag: { ctrlKey: true }, expected: 'Modifier:LeftControl' },
      { key: 'Control', code: 'ControlRight', flag: { ctrlKey: true }, expected: 'Modifier:RightControl' },
      { key: 'Shift', code: 'ShiftLeft', flag: { shiftKey: true }, expected: 'Modifier:LeftShift' },
      { key: 'Shift', code: 'ShiftRight', flag: { shiftKey: true }, expected: 'Modifier:RightShift' },
      { key: 'Meta', code: 'MetaLeft', flag: { metaKey: true }, expected: 'Modifier:LeftCommand' },
      { key: 'Meta', code: 'MetaRight', flag: { metaKey: true }, expected: 'Modifier:RightCommand' },
    ];

    for (const tc of cases) {
      const onApply = vi.fn();
      mountPicker(onApply);
      await startRecording();
      act(() => {
        window.dispatchEvent(new KeyboardEvent('keydown', { key: tc.key, code: tc.code, ...tc.flag }));
        window.dispatchEvent(new KeyboardEvent('keyup', { key: tc.key, code: tc.code }));
      });
      act(() => {
        vi.advanceTimersByTime(420);
      });
      expect(onApply).toHaveBeenCalledWith(tc.expected);
    }
  });

  it('commits held single modifier immediately upon release after >450ms without double-tap delay', async () => {
    vi.useFakeTimers();
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
    });
    act(() => {
      vi.advanceTimersByTime(500);
    });
    act(() => {
      nativeListener!({ payload: ALL_MODS_UP });
    });

    expect(onApply).toHaveBeenCalledTimes(1);
    expect(onApply).toHaveBeenCalledWith('Modifier:Fn');
  });

  it('captures multi-modifier chord regardless of release order (e.g. RightControl + LeftOption)', async () => {
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    act(() => {
      nativeListener!({
        payload: { ...ALL_MODS_UP, control: true, right_control: true },
      });
      nativeListener!({
        payload: {
          ...ALL_MODS_UP,
          control: true,
          right_control: true,
          option: true,
          left_option: true,
        },
      });
      // Release RightControl FIRST, then LeftOption
      nativeListener!({
        payload: { ...ALL_MODS_UP, option: true, left_option: true },
      });
      nativeListener!({ payload: ALL_MODS_UP });
    });

    expect(onApply).toHaveBeenCalledTimes(1);
    expect(onApply).toHaveBeenCalledWith('Modifier:RightControl+LeftOption');
  });

  it('captures German macOS dead-key combinations (Option+E, RightOption+N) using physical e.code', async () => {
    const onApplyOptE = vi.fn();
    mountPicker(onApplyOptE);
    await startRecording();

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltLeft', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Dead', code: 'KeyE', altKey: true }));
    });
    expect(onApplyOptE).toHaveBeenCalledWith('Alt+E');

    const onApplyRightN = vi.fn();
    mountPicker(onApplyRightN);
    await startRecording();

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltRight', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Dead', code: 'KeyN', altKey: true }));
    });
    expect(onApplyRightN).toHaveBeenCalledWith('RightOption+N');
  });

  it('captures punctuation, navigation, and CommandOrControl combos cleanly', async () => {
    const onApplyMinus = vi.fn();
    mountPicker(onApplyMinus);
    await startRecording();
    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltLeft', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keydown', { key: '–', code: 'Minus', altKey: true }));
    });
    expect(onApplyMinus).toHaveBeenCalledWith('Alt+Minus');

    const onApplyUp = vi.fn();
    mountPicker(onApplyUp);
    await startRecording();
    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', code: 'ArrowUp' }));
    });
    // Spurious Fn on ArrowUp must be ignored rather than creating Fn+Up
    expect(onApplyUp).not.toHaveBeenCalled();

    const onApplyCmdK = vi.fn();
    mountPicker(onApplyCmdK);
    await startRecording();
    act(() => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Meta', code: 'MetaLeft', metaKey: true }),
      );
      window.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'k',
          code: 'KeyK',
          metaKey: true,
          shiftKey: true,
        }),
      );
    });
    expect(onApplyCmdK).toHaveBeenCalledWith('CommandOrControl+Shift+K');
  });

  it('reconciles dropped DOM keyup when native polling reports modifier release and clears state on blur', async () => {
    vi.useFakeTimers();
    const onApply = vi.fn();
    mountPicker(onApply);
    await startRecording();

    // WKWebView swallows Command keyup, but native CGEventSourceFlagsState reports press + release
    act(() => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Meta', code: 'MetaLeft', metaKey: true }),
      );
      nativeListener!({
        payload: { ...ALL_MODS_UP, command: true, left_command: true },
      });
      // Release arrives ONLY via native, no DOM keyup!
      nativeListener!({ payload: ALL_MODS_UP });
    });

    act(() => {
      vi.advanceTimersByTime(420);
    });

    expect(onApply).toHaveBeenCalledTimes(1);
    expect(onApply).toHaveBeenCalledWith('Modifier:LeftCommand');

    // Window blur during partial tap must wipe uncommitted state
    const onBlurApply = vi.fn();
    mountPicker(onBlurApply);
    await startRecording();
    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltLeft', altKey: true }));
      window.dispatchEvent(new Event('blur'));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Alt', code: 'AltLeft' }));
    });
    act(() => {
      vi.advanceTimersByTime(450);
    });
    expect(onBlurApply).not.toHaveBeenCalled();
  });

  it('calls stop_shortcut_recording when onApply rejects and generalizes DoubleTap & combos', async () => {
    const failingApply = vi.fn().mockRejectedValue(new Error('Konflikt'));
    mountPicker(failingApply);
    await startRecording();

    act(() => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'k', code: 'KeyK', altKey: true, shiftKey: true }),
      );
    });
    await flushMicrotasks();

    expect(failingApply).toHaveBeenCalledWith('Alt+Shift+K');
    expect(invokeMock).toHaveBeenCalledWith('stop_shortcut_recording');

    // DoubleTap:RightOption -> generalize -> DoubleTap:Option
    const onGenDouble = vi.fn();
    const genDoubleEl = mountPicker(onGenDouble, {
      value: 'DoubleTap:RightOption',
      displayLabel: '2× Rechte ⌥',
    });
    act(() => {
      genDoubleEl.querySelector<HTMLButtonElement>('#vt-shortcut-picker-any-side-btn')!.click();
    });
    expect(onGenDouble).toHaveBeenCalledWith('DoubleTap:Option');

    // RightCommand+D -> generalize -> CommandOrControl+D
    const onGenCombo = vi.fn();
    const genComboEl = mountPicker(onGenCombo, {
      value: 'RightCommand+D',
      displayLabel: 'Rechte ⌘ + D',
    });
    act(() => {
      genComboEl.querySelector<HTMLButtonElement>('#vt-shortcut-picker-any-side-btn')!.click();
    });
    expect(onGenCombo).toHaveBeenCalledWith('CommandOrControl+D');

    // Presets render active-choice and invoke onApply
    const onPreset = vi.fn();
    const presetEl = mountPicker(onPreset, {
      value: 'Alt+Space',
      displayLabel: '⌥ Space',
      presets: [
        { value: 'Alt+Space', label: '⌥ Space' },
        { value: 'DoubleTap:Fn', label: '2× Fn' },
      ],
    });
    const dtBtn = presetEl.querySelector<HTMLButtonElement>('#vt-shortcut-picker-preset-DoubleTap_Fn');
    expect(dtBtn).not.toBeNull();
    act(() => {
      dtBtn!.click();
    });
    expect(onPreset).toHaveBeenCalledWith('DoubleTap:Fn');
  });

  it('keeps right-side modifier single-sided when DOM misreports left side before or after native poll', async () => {
    vi.useFakeTimers();
    const cases: Array<{
      key: string;
      wrongCode: string;
      flag: Partial<KeyboardEventInit>;
      nativeDown: NativeModifierPayload;
      expected: string;
    }> = [
      {
        key: 'Shift',
        wrongCode: 'ShiftLeft',
        flag: { shiftKey: true },
        nativeDown: { ...ALL_MODS_UP, shift: true, right_shift: true },
        expected: 'Modifier:RightShift',
      },
      {
        key: 'Alt',
        wrongCode: 'AltLeft',
        flag: { altKey: true },
        nativeDown: { ...ALL_MODS_UP, option: true, right_option: true },
        expected: 'Modifier:RightOption',
      },
      {
        key: 'Meta',
        wrongCode: 'MetaLeft',
        flag: { metaKey: true },
        nativeDown: { ...ALL_MODS_UP, command: true, right_command: true },
        expected: 'Modifier:RightCommand',
      },
      {
        key: 'Control',
        wrongCode: 'ControlLeft',
        flag: { ctrlKey: true },
        nativeDown: { ...ALL_MODS_UP, control: true, right_control: true },
        expected: 'Modifier:RightControl',
      },
    ];

    for (const tc of cases) {
      // Order 1: DOM fires wrong *Left BEFORE the 12 ms native poll arrives
      const onApplyDomFirst = vi.fn();
      mountPicker(onApplyDomFirst);
      await startRecording();
      act(() => {
        window.dispatchEvent(
          new KeyboardEvent('keydown', { key: tc.key, code: tc.wrongCode, ...tc.flag }),
        );
        nativeListener!({ payload: tc.nativeDown });
        nativeListener!({ payload: ALL_MODS_UP });
        window.dispatchEvent(new KeyboardEvent('keyup', { key: tc.key, code: tc.wrongCode }));
      });
      act(() => {
        vi.advanceTimersByTime(420);
      });
      expect(onApplyDomFirst).toHaveBeenCalledTimes(1);
      expect(onApplyDomFirst).toHaveBeenCalledWith(tc.expected);

      // Order 2: native poll fires first, then DOM fires wrong *Left
      const onApplyNativeFirst = vi.fn();
      mountPicker(onApplyNativeFirst);
      await startRecording();
      act(() => {
        nativeListener!({ payload: tc.nativeDown });
        window.dispatchEvent(
          new KeyboardEvent('keydown', { key: tc.key, code: tc.wrongCode, ...tc.flag }),
        );
        window.dispatchEvent(new KeyboardEvent('keyup', { key: tc.key, code: tc.wrongCode }));
        nativeListener!({ payload: ALL_MODS_UP });
      });
      act(() => {
        vi.advanceTimersByTime(420);
      });
      expect(onApplyNativeFirst).toHaveBeenCalledTimes(1);
      expect(onApplyNativeFirst).toHaveBeenCalledWith(tc.expected);
    }
  });

  it('preserves intentional LeftShift+RightShift, hybrid Fn+DOM RightOption, DoubleTap recovery, and e.location', async () => {
    vi.useFakeTimers();

    // Intentional simultaneous LeftShift + RightShift from native (even with staggered release)
    const onApplyBoth = vi.fn();
    mountPicker(onApplyBoth);
    await startRecording();
    act(() => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Shift', code: 'ShiftLeft', shiftKey: true }),
      );
      nativeListener!({ payload: { ...ALL_MODS_UP, shift: true, left_shift: true } });
      nativeListener!({
        payload: { ...ALL_MODS_UP, shift: true, left_shift: true, right_shift: true },
      });
      nativeListener!({ payload: { ...ALL_MODS_UP, shift: true, right_shift: true } });
      nativeListener!({ payload: ALL_MODS_UP });
    });
    expect(onApplyBoth).toHaveBeenCalledTimes(1);
    expect(onApplyBoth).toHaveBeenCalledWith('Modifier:LeftShift+RightShift');

    // Hybrid: native reports only Fn while DOM provides AltRight (option family inactive natively)
    const onApplyHybrid = vi.fn();
    mountPicker(onApplyHybrid);
    await startRecording();
    act(() => {
      nativeListener!({ payload: { ...ALL_MODS_UP, fn_key: true } });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', code: 'AltRight', altKey: true }));
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Alt', code: 'AltRight' }));
      nativeListener!({ payload: ALL_MODS_UP });
    });
    expect(onApplyHybrid).toHaveBeenCalledTimes(1);
    expect(onApplyHybrid).toHaveBeenCalledWith('Modifier:Fn+RightOption');

    // DoubleTap RightShift survives speculative ShiftLeft arriving before native on both taps
    const onApplyDouble = vi.fn();
    mountPicker(onApplyDouble);
    await startRecording();
    for (let i = 0; i < 2; i += 1) {
      act(() => {
        window.dispatchEvent(
          new KeyboardEvent('keydown', { key: 'Shift', code: 'ShiftLeft', shiftKey: true }),
        );
        nativeListener!({ payload: { ...ALL_MODS_UP, shift: true, right_shift: true } });
        nativeListener!({ payload: ALL_MODS_UP });
        window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Shift', code: 'ShiftLeft' }));
      });
      if (i === 0) {
        act(() => {
          vi.advanceTimersByTime(140);
        });
      }
    }
    expect(onApplyDouble).toHaveBeenCalledTimes(1);
    expect(onApplyDouble).toHaveBeenCalledWith('DoubleTap:RightShift');

    // DOM-only mode prefers KeyboardEvent.location === 2 when e.code is wrong or empty
    const onApplyLoc = vi.fn();
    mountPicker(onApplyLoc);
    await startRecording();
    act(() => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Shift', code: 'ShiftLeft', location: 2, shiftKey: true }),
      );
      window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Shift', code: '', location: 2 }));
    });
    act(() => {
      vi.advanceTimersByTime(420);
    });
    expect(onApplyLoc).toHaveBeenCalledTimes(1);
    expect(onApplyLoc).toHaveBeenCalledWith('Modifier:RightShift');
  });
});
