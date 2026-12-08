import React, { useEffect, useRef, useState } from 'react';
import { Keyboard, X } from 'lucide-react';
import {
  startNativeShortcutRecording,
  stopNativeShortcutRecording,
  subscribeShortcutRecorderModifiers,
  type ShortcutRecorderModifierState,
} from '../lib/ipc';
import type { Language } from '../types';

export interface ShortcutPreset {
  value: string;
  label: string;
  hint?: string;
}

interface ShortcutTriggerPickerProps {
  id: string;
  lang: Language;
  value: string;
  displayLabel: string;
  presets?: readonly ShortcutPreset[];
  feedback?: { ok: boolean; msg: string } | null;
  onApply: (nextSpec: string) => Promise<void> | void;
}

type ModifierName = 'Fn' | 'Option' | 'Command' | 'Control' | 'Shift';

const MODIFIER_NAMES: readonly ModifierName[] = [
  'Fn',
  'Option',
  'Command',
  'Control',
  'Shift',
];

const SINGLE_TAP_DISAMBIGUATION_MS = 400;
const DOUBLE_TAP_WINDOW_MS = 400;
const HOLD_RELEASE_COMMIT_MS = 450;
const SPURIOUS_FN_WINDOW_MS = 120;

const MODIFIER_DISPLAY_NAMES: Record<ModifierName, string> = {
  Fn: 'Fn',
  Option: '⌥ Option',
  Command: '⌘ Command',
  Control: '⌃ Control',
  Shift: '⇧ Shift',
};

function emptyModFlags(): Record<ModifierName, boolean> {
  return {
    Fn: false,
    Option: false,
    Command: false,
    Control: false,
    Shift: false,
  };
}

function eventToModifierName(e: KeyboardEvent): ModifierName | null {
  switch (e.code) {
    case 'AltLeft':
    case 'AltRight':
      return 'Option';
    case 'MetaLeft':
    case 'MetaRight':
      return 'Command';
    case 'ControlLeft':
    case 'ControlRight':
      return 'Control';
    case 'ShiftLeft':
    case 'ShiftRight':
      return 'Shift';
    case 'Fn':
    case 'Function':
      return 'Fn';
    default:
      break;
  }

  switch (e.key) {
    case 'Alt':
    case 'Option':
      return 'Option';
    case 'Meta':
      return 'Command';
    case 'Control':
      return 'Control';
    case 'Shift':
      return 'Shift';
    case 'Fn':
    case 'Function':
      return 'Fn';
    default:
      return null;
  }
}

function normalizeKeyPart(e: KeyboardEvent): string | null {
  if (e.code === 'Space' || e.key === ' ') return 'Space';
  if (e.code.startsWith('Key') && e.code.length === 4) {
    return e.code.slice(3).toUpperCase();
  }
  if (/^[a-zA-Z]$/.test(e.key)) {
    return e.key.toUpperCase();
  }
  if (e.code.startsWith('Digit') && e.code.length === 6) {
    return e.code.slice(5);
  }
  if (/^[0-9]$/.test(e.key)) {
    return e.key;
  }
  if (/^F([1-9]|1[0-2])$/.test(e.code)) {
    return e.code;
  }
  if (/^F([1-9]|1[0-2])$/.test(e.key)) {
    return e.key;
  }
  if (e.key === 'Tab' || e.key === 'Enter' || e.key === 'Backspace') {
    return e.key;
  }
  return null;
}

function keyEventToComboSpec(e: KeyboardEvent): string | null {
  if (
    eventToModifierName(e) !== null ||
    e.key === 'CapsLock' ||
    e.key === 'Dead' ||
    e.key === 'Unidentified'
  ) {
    return null;
  }

  const keyPart = normalizeKeyPart(e);
  if (!keyPart) return null;

  const mods: string[] = [];
  if (e.metaKey) mods.push('CommandOrControl');
  if (e.ctrlKey) mods.push('Control');
  if (e.altKey) mods.push('Alt');
  if (e.shiftKey) mods.push('Shift');

  // Allow standalone F1-F12 keys without modifiers, otherwise require >=1 modifier.
  if (mods.length === 0) {
    return /^F([1-9]|1[0-2])$/.test(keyPart) ? keyPart : null;
  }

  return [...mods, keyPart].join('+');
}

function nativePayloadToFlags(
  payload: ShortcutRecorderModifierState,
): Record<ModifierName, boolean> {
  return {
    Fn: Boolean(payload.fn_key),
    Option: Boolean(payload.option),
    Command: Boolean(payload.command),
    Control: Boolean(payload.control),
    Shift: Boolean(payload.shift),
  };
}

/**
 * Tactile macOS shortcut selector with optional quick preset chips and a live native-backed
 * recorder capturing single-modifier taps/holds (including Fn and Option), double-taps,
 * standalone F1-F12 keys, and standard key combinations.
 */
export const ShortcutTriggerPicker: React.FC<ShortcutTriggerPickerProps> = ({
  id,
  lang,
  value,
  displayLabel,
  presets = [],
  feedback,
  onApply,
}) => {
  const [recording, setRecording] = useState(false);
  const [liveModifier, setLiveModifier] = useState<ModifierName | null>(null);
  const committedRef = useRef(false);
  const onApplyRef = useRef(onApply);

  useEffect(() => {
    onApplyRef.current = onApply;
  }, [onApply]);

  useEffect(() => {
    if (!recording) {
      setLiveModifier(null);
      return;
    }

    committedRef.current = false;
    let disposed = false;
    let unlistenNative: (() => void) | null = null;
    let singleTapTimer: ReturnType<typeof setTimeout> | null = null;
    let nativeFlags = emptyModFlags();
    const domFlags = emptyModFlags();
    let prevEffective = emptyModFlags();
    let activePress: {
      mod: ModifierName;
      downAt: number;
      contaminated: boolean;
    } | null = null;
    let lastTap: { mod: ModifierName; at: number } | null = null;
    const nonModDownKeys = new Set<string>();
    let lastNonModActivityAt = 0;

    const clearSingleTapTimer = () => {
      if (singleTapTimer !== null) {
        clearTimeout(singleTapTimer);
        singleTapTimer = null;
      }
    };

    const commitSpec = (spec: string) => {
      if (disposed || committedRef.current) return;
      committedRef.current = true;
      clearSingleTapTimer();
      setLiveModifier(null);
      setRecording(false);
      Promise.resolve(onApplyRef.current(spec)).catch(() => {
        void stopNativeShortcutRecording();
      });
    };

    const syncEffectiveModifiers = () => {
      if (disposed || committedRef.current) return;

      const nextEffective = emptyModFlags();
      let activeCount = 0;
      for (const m of MODIFIER_NAMES) {
        const isDown = nativeFlags[m] || domFlags[m];
        nextEffective[m] = isDown;
        if (isDown) activeCount += 1;
      }

      const now = Date.now();
      for (const m of MODIFIER_NAMES) {
        if (!prevEffective[m] && nextEffective[m]) {
          // Handle false->true modifier press
          const likelySpuriousFn =
            m === 'Fn' &&
            (nonModDownKeys.size > 0 ||
              now - lastNonModActivityAt < SPURIOUS_FN_WINDOW_MS);

          clearSingleTapTimer();
          if (lastTap && (lastTap.mod !== m || activeCount > 1 || likelySpuriousFn)) {
            lastTap = null;
            setLiveModifier(null);
          }

          if (activePress === null && activeCount === 1) {
            activePress = {
              mod: m,
              downAt: now,
              contaminated: likelySpuriousFn,
            };
            if (!likelySpuriousFn) {
              setLiveModifier(m);
            }
          } else {
            if (activePress) {
              activePress.contaminated = true;
            }
            lastTap = null;
            setLiveModifier(null);
          }
        }
      }

      for (const m of MODIFIER_NAMES) {
        if (prevEffective[m] && !nextEffective[m]) {
          // Handle true->false modifier release
          if (activePress && activePress.mod === m && activeCount === 0) {
            const finished = activePress;
            activePress = null;

            if (
              finished.contaminated ||
              (m === 'Fn' &&
                (nonModDownKeys.size > 0 ||
                  now - lastNonModActivityAt < SPURIOUS_FN_WINDOW_MS))
            ) {
              lastTap = null;
              setLiveModifier(null);
              continue;
            }

            if (lastTap && lastTap.mod === m && now - lastTap.at <= DOUBLE_TAP_WINDOW_MS) {
              lastTap = null;
              prevEffective = nextEffective;
              commitSpec(`DoubleTap:${m}`);
              return;
            }

            if (now - finished.downAt > HOLD_RELEASE_COMMIT_MS) {
              lastTap = null;
              prevEffective = nextEffective;
              commitSpec(`Modifier:${m}`);
              return;
            }

            lastTap = { mod: m, at: now };
            setLiveModifier(m);
            singleTapTimer = setTimeout(() => {
              singleTapTimer = null;
              if (lastTap && lastTap.mod === m) {
                lastTap = null;
                commitSpec(`Modifier:${m}`);
              }
            }, SINGLE_TAP_DISAMBIGUATION_MS);
          } else if (activeCount > 0) {
            if (activePress) {
              activePress.contaminated = true;
            }
            clearSingleTapTimer();
            lastTap = null;
            setLiveModifier(null);
          } else {
            activePress = null;
            clearSingleTapTimer();
            lastTap = null;
            setLiveModifier(null);
          }
        }
      }

      prevEffective = nextEffective;
    };

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.key === 'Escape') {
        setRecording(false);
        return;
      }

      if (e.key === 'Unidentified' || e.key === 'CapsLock' || e.key === 'Dead') {
        return;
      }

      const modName = eventToModifierName(e);
      if (modName) {
        if (e.repeat) return;
        const otherDomMods =
          (modName !== 'Option' && e.altKey) ||
          (modName !== 'Command' && e.metaKey) ||
          (modName !== 'Control' && e.ctrlKey) ||
          (modName !== 'Shift' && e.shiftKey);
        if (otherDomMods && activePress) {
          activePress.contaminated = true;
        }
        domFlags[modName] = true;
        syncEffectiveModifiers();
        return;
      }

      // Non-modifier key pressed -> cancel modifier tap capture and evaluate combo / F-key
      nonModDownKeys.add(e.code || e.key);
      lastNonModActivityAt = Date.now();
      clearSingleTapTimer();
      lastTap = null;
      setLiveModifier(null);
      if (activePress) {
        activePress.contaminated = true;
      }

      const combo = keyEventToComboSpec(e);
      if (combo) {
        commitSpec(combo);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === 'Unidentified' || e.key === 'CapsLock' || e.key === 'Dead') {
        return;
      }

      const modName = eventToModifierName(e);
      if (!modName) {
        nonModDownKeys.delete(e.code || e.key);
        lastNonModActivityAt = Date.now();
        return;
      }

      e.preventDefault();
      e.stopPropagation();
      domFlags[modName] = false;
      syncEffectiveModifiers();
    };

    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('keyup', onKeyUp, true);

    void startNativeShortcutRecording();
    void subscribeShortcutRecorderModifiers((payload) => {
      if (disposed || committedRef.current) return;
      nativeFlags = nativePayloadToFlags(payload);
      syncEffectiveModifiers();
    }).then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenNative = unlisten;
      }
    });

    return () => {
      disposed = true;
      clearSingleTapTimer();
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('keyup', onKeyUp, true);
      if (unlistenNative) {
        unlistenNative();
      }
      if (!committedRef.current) {
        void stopNativeShortcutRecording();
      }
    };
  }, [recording]);

  return (
    <div className="shortcut-picker" id={id}>
      <div className="shortcut-picker-top">
        <span className="kbd shortcut-picker-badge" id={`${id}-badge`}>
          {displayLabel}
        </span>

        {recording ? (
          <div className="shortcut-recorder-live" id={`${id}-recording`}>
            <span className="shortcut-recorder-dot" aria-hidden="true" />
            <span>
              {liveModifier
                ? lang === 'de'
                  ? `Erkannt: ${MODIFIER_DISPLAY_NAMES[liveModifier]} …`
                  : `Detected: ${MODIFIER_DISPLAY_NAMES[liveModifier]} …`
                : lang === 'de'
                  ? 'Taste, Fn, Option oder Kombi drücken… (Esc = Abbruch)'
                  : 'Press key, Fn, Option, or combo… (Esc to cancel)'}
            </span>
            <button
              type="button"
              className="icon-ghost-btn"
              style={{ opacity: 1 }}
              onClick={() => setRecording(false)}
              title={lang === 'de' ? 'Abbrechen' : 'Cancel'}
            >
              <X size={12} />
            </button>
          </div>
        ) : (
          <button
            type="button"
            id={`${id}-record-btn`}
            className="mini-btn"
            style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
            onClick={() => {
              committedRef.current = false;
              setRecording(true);
            }}
          >
            <Keyboard size={12} />
            {lang === 'de' ? 'Eigene Taste aufzeichnen…' : 'Record custom key…'}
          </button>
        )}
      </div>

      {presets.length > 0 && (
        <div className="shortcut-preset-row">
          {presets.map((preset) => (
            <button
              key={preset.value}
              type="button"
              id={`${id}-preset-${preset.value.replace(/[^a-zA-Z0-9]/g, '_')}`}
              className={`mini-btn ${value === preset.value ? 'active-choice' : ''}`}
              title={preset.hint}
              onClick={() => {
                committedRef.current = true;
                setRecording(false);
                Promise.resolve(onApply(preset.value)).catch(() => {
                  void stopNativeShortcutRecording();
                });
              }}
            >
              {preset.label}
            </button>
          ))}
        </div>
      )}

      {feedback && (
        <div
          className="mono-ts"
          style={{
            color: feedback.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)',
          }}
        >
          {feedback.msg}
        </div>
      )}
    </div>
  );
};
