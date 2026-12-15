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

type ModifierToken =
  | 'Fn'
  | 'Control'
  | 'LeftControl'
  | 'RightControl'
  | 'Option'
  | 'LeftOption'
  | 'RightOption'
  | 'Shift'
  | 'LeftShift'
  | 'RightShift'
  | 'Command'
  | 'LeftCommand'
  | 'RightCommand';

type FamilyName = 'Option' | 'Command' | 'Control' | 'Shift';

interface FamilyState {
  left: boolean;
  right: boolean;
  generic: boolean;
}

interface RawModSnapshot {
  fn: boolean;
  Option: FamilyState;
  Command: FamilyState;
  Control: FamilyState;
  Shift: FamilyState;
}

const SINGLE_TAP_DISAMBIGUATION_MS = 400;
const DOUBLE_TAP_WINDOW_MS = 400;
const HOLD_RELEASE_COMMIT_MS = 450;
const SPURIOUS_FN_WINDOW_MS = 120;

const MODIFIER_ORDER: readonly ModifierToken[] = [
  'Fn',
  'Control',
  'LeftControl',
  'RightControl',
  'Option',
  'LeftOption',
  'RightOption',
  'Shift',
  'LeftShift',
  'RightShift',
  'Command',
  'LeftCommand',
  'RightCommand',
];

const MODIFIER_DISPLAY_DE: Record<ModifierToken, string> = {
  Fn: 'Fn',
  Option: '⌥ Option',
  LeftOption: 'Linke ⌥',
  RightOption: 'Rechte ⌥',
  Command: '⌘ Command',
  LeftCommand: 'Linke ⌘',
  RightCommand: 'Rechte ⌘',
  Control: '⌃ Control',
  LeftControl: 'Linke ⌃',
  RightControl: 'Rechte ⌃',
  Shift: '⇧ Shift',
  LeftShift: 'Linke ⇧',
  RightShift: 'Rechte ⇧',
};

const MODIFIER_DISPLAY_EN: Record<ModifierToken, string> = {
  Fn: 'Fn',
  Option: '⌥ Option',
  LeftOption: 'Left ⌥',
  RightOption: 'Right ⌥',
  Command: '⌘ Command',
  LeftCommand: 'Left ⌘',
  RightCommand: 'Right ⌘',
  Control: '⌃ Control',
  LeftControl: 'Left ⌃',
  RightControl: 'Right ⌃',
  Shift: '⇧ Shift',
  LeftShift: 'Left ⇧',
  RightShift: 'Right ⇧',
};

const SIDE_SPECIFIC_TOKENS = new Set<string>([
  'LeftOption',
  'RightOption',
  'LeftCommand',
  'RightCommand',
  'LeftControl',
  'RightControl',
  'LeftShift',
  'RightShift',
]);

const SPURIOUS_FN_KEY_PARTS = new Set<string>([
  'Up',
  'Down',
  'Left',
  'Right',
  'Home',
  'End',
  'PageUp',
  'PageDown',
  'Delete',
]);

function isFKeyToken(keyPart: string): boolean {
  return /^F([1-9]|1[0-9]|20)$/.test(keyPart);
}

function emptyRawSnapshot(): RawModSnapshot {
  return {
    fn: false,
    Option: { left: false, right: false, generic: false },
    Command: { left: false, right: false, generic: false },
    Control: { left: false, right: false, generic: false },
    Shift: { left: false, right: false, generic: false },
  };
}

function nativePayloadToRaw(payload: ShortcutRecorderModifierState): RawModSnapshot {
  return {
    fn: Boolean(payload.fn_key),
    Option: {
      left: Boolean(payload.left_option),
      right: Boolean(payload.right_option),
      generic: Boolean(payload.option),
    },
    Command: {
      left: Boolean(payload.left_command),
      right: Boolean(payload.right_command),
      generic: Boolean(payload.command),
    },
    Control: {
      left: Boolean(payload.left_control),
      right: Boolean(payload.right_control),
      generic: Boolean(payload.control),
    },
    Shift: {
      left: Boolean(payload.left_shift),
      right: Boolean(payload.right_shift),
      generic: Boolean(payload.shift),
    },
  };
}

const FAMILIES: readonly FamilyName[] = ['Control', 'Option', 'Shift', 'Command'];
const DOM_KEY_LOCATION_LEFT = 1;
const DOM_KEY_LOCATION_RIGHT = 2;

function modifierFamily(tok: ModifierToken): FamilyName | null {
  if (tok === 'Fn') return null;
  if (tok.startsWith('Left')) return tok.slice(4) as FamilyName;
  if (tok.startsWith('Right')) return tok.slice(5) as FamilyName;
  return tok as FamilyName;
}

function isTokenInRawSnapshot(tok: ModifierToken, snap: RawModSnapshot): boolean {
  if (tok === 'Fn') return snap.fn;
  const fam = modifierFamily(tok);
  if (!fam) return false;
  if (tok.startsWith('Left')) return snap[fam].left;
  if (tok.startsWith('Right')) return snap[fam].right;
  return snap[fam].generic || snap[fam].left || snap[fam].right;
}

function mergeEffectiveTokens(
  nativeSnap: RawModSnapshot,
  domSnap: RawModSnapshot,
): Set<ModifierToken> {
  const active = new Set<ModifierToken>();
  if (nativeSnap.fn || domSnap.fn) {
    active.add('Fn');
  }

  for (const fam of FAMILIES) {
    const nativeFam = nativeSnap[fam];
    const domFam = domSnap[fam];
    // Treat an explicit native left/right side as authoritative so a misreported WKWebView
    // event (e.g. ShiftLeft for a physical Right Shift) cannot merge both sides together.
    const nativeHasSide = nativeFam.left || nativeFam.right;
    const left = nativeHasSide ? nativeFam.left : domFam.left;
    const right = nativeHasSide ? nativeFam.right : domFam.right;
    const generic = nativeFam.generic || domFam.generic;

    if (left) active.add(`Left${fam}` as ModifierToken);
    if (right) active.add(`Right${fam}` as ModifierToken);
    if (!left && !right && generic) active.add(fam);
  }

  return active;
}

function resetRawSnapshot(snap: RawModSnapshot): void {
  snap.fn = false;
  for (const fam of FAMILIES) {
    snap[fam].left = false;
    snap[fam].right = false;
    snap[fam].generic = false;
  }
}

function reconcileDomSnapWithNative(
  prevNative: RawModSnapshot,
  nextNative: RawModSnapshot,
  domSnap: RawModSnapshot,
): void {
  if (prevNative.fn && !nextNative.fn) {
    domSnap.fn = false;
  }
  for (const fam of FAMILIES) {
    const prevFam = prevNative[fam];
    const nextFam = nextNative[fam];
    const domFam = domSnap[fam];
    if (prevFam.left && !nextFam.left) domFam.left = false;
    if (prevFam.right && !nextFam.right) domFam.right = false;
    if (prevFam.generic && !nextFam.generic) domFam.generic = false;
    if (nextFam.left || nextFam.right) {
      if (!nextFam.left) domFam.left = false;
      if (!nextFam.right) domFam.right = false;
    }
    const hadAnyPrev = prevFam.left || prevFam.right || prevFam.generic;
    const hasAnyNext = nextFam.left || nextFam.right || nextFam.generic;
    if (hadAnyPrev && !hasAnyNext) {
      domFam.left = false;
      domFam.right = false;
      domFam.generic = false;
    }
  }
}

function orderTokens(tokens: Iterable<ModifierToken>): ModifierToken[] {
  const set = new Set(tokens);
  return MODIFIER_ORDER.filter((m) => set.has(m));
}

function eventToModifierToken(e: KeyboardEvent): ModifierToken | null {
  const sideFromLocation =
    e.location === DOM_KEY_LOCATION_LEFT
      ? 'Left'
      : e.location === DOM_KEY_LOCATION_RIGHT
        ? 'Right'
        : null;

  let family: FamilyName | null = null;
  let sideFromCode: 'Left' | 'Right' | null = null;

  switch (e.code) {
    case 'AltLeft':
      family = 'Option';
      sideFromCode = 'Left';
      break;
    case 'AltRight':
      family = 'Option';
      sideFromCode = 'Right';
      break;
    case 'MetaLeft':
      family = 'Command';
      sideFromCode = 'Left';
      break;
    case 'MetaRight':
      family = 'Command';
      sideFromCode = 'Right';
      break;
    case 'ControlLeft':
      family = 'Control';
      sideFromCode = 'Left';
      break;
    case 'ControlRight':
      family = 'Control';
      sideFromCode = 'Right';
      break;
    case 'ShiftLeft':
      family = 'Shift';
      sideFromCode = 'Left';
      break;
    case 'ShiftRight':
      family = 'Shift';
      sideFromCode = 'Right';
      break;
    case 'Fn':
    case 'Function':
      return 'Fn';
    default:
      break;
  }

  if (!family) {
    switch (e.key) {
      case 'Alt':
      case 'Option':
        family = 'Option';
        break;
      case 'Meta':
        family = 'Command';
        break;
      case 'Control':
        family = 'Control';
        break;
      case 'Shift':
        family = 'Shift';
        break;
      case 'Fn':
      case 'Function':
        return 'Fn';
      default:
        return null;
    }
  }

  const side = sideFromLocation ?? sideFromCode;
  return side ? (`${side}${family}` as ModifierToken) : family;
}

function setDomToken(domSnap: RawModSnapshot, tok: ModifierToken, down: boolean): void {
  switch (tok) {
    case 'Fn':
      domSnap.fn = down;
      break;
    case 'LeftOption':
      domSnap.Option.left = down;
      break;
    case 'RightOption':
      domSnap.Option.right = down;
      break;
    case 'Option':
      domSnap.Option.generic = down;
      break;
    case 'LeftCommand':
      domSnap.Command.left = down;
      break;
    case 'RightCommand':
      domSnap.Command.right = down;
      break;
    case 'Command':
      domSnap.Command.generic = down;
      break;
    case 'LeftControl':
      domSnap.Control.left = down;
      break;
    case 'RightControl':
      domSnap.Control.right = down;
      break;
    case 'Control':
      domSnap.Control.generic = down;
      break;
    case 'LeftShift':
      domSnap.Shift.left = down;
      break;
    case 'RightShift':
      domSnap.Shift.right = down;
      break;
    case 'Shift':
      domSnap.Shift.generic = down;
      break;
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
  if (isFKeyToken(e.code)) {
    return e.code;
  }
  if (isFKeyToken(e.key)) {
    return e.key;
  }

  switch (e.code) {
    case 'Minus':
    case 'Equal':
    case 'BracketLeft':
    case 'BracketRight':
    case 'Backslash':
    case 'Semicolon':
    case 'Quote':
    case 'Comma':
    case 'Period':
    case 'Slash':
    case 'Backquote':
      return e.code;
    case 'ArrowUp':
      return 'Up';
    case 'ArrowDown':
      return 'Down';
    case 'ArrowLeft':
      return 'Left';
    case 'ArrowRight':
      return 'Right';
    case 'Home':
    case 'End':
    case 'PageUp':
    case 'PageDown':
    case 'Delete':
      return e.code;
    default:
      break;
  }

  switch (e.key) {
    case 'Tab':
    case 'Enter':
    case 'Backspace':
    case 'Delete':
    case 'Home':
    case 'End':
    case 'PageUp':
    case 'PageDown':
      return e.key;
    case 'ArrowUp':
      return 'Up';
    case 'ArrowDown':
      return 'Down';
    case 'ArrowLeft':
      return 'Left';
    case 'ArrowRight':
      return 'Right';
    default:
      return null;
  }
}

function keyEventToComboSpec(
  e: KeyboardEvent,
  effectiveMods: Set<ModifierToken>,
): string | null {
  if (
    eventToModifierToken(e) !== null ||
    e.key === 'CapsLock' ||
    e.key === 'Unidentified'
  ) {
    return null;
  }

  const keyPart = normalizeKeyPart(e);
  if (!keyPart) return null;

  // macOS HID automatically sets SecondaryFn when F-keys or navigation keys are pressed.
  const suppressSpuriousFn = isFKeyToken(keyPart) || SPURIOUS_FN_KEY_PARTS.has(keyPart);
  const hasGenuineFn = !suppressSpuriousFn && effectiveMods.has('Fn');

  const hasRightMod =
    effectiveMods.has('RightOption') ||
    effectiveMods.has('RightCommand') ||
    effectiveMods.has('RightControl') ||
    effectiveMods.has('RightShift');

  // When a right-side modifier or genuine Fn is held, emit an exact native power-combo spec
  // handled by our macOS CGEventTap watcher (e.g. `Fn+Space`, `RightOption+D`).
  if (hasGenuineFn || hasRightMod) {
    const mods: string[] = [];
    if (hasGenuineFn) mods.push('Fn');

    if (effectiveMods.has('RightControl')) mods.push('RightControl');
    else if (effectiveMods.has('LeftControl')) mods.push('LeftControl');
    else if (effectiveMods.has('Control') || e.ctrlKey) mods.push('Control');

    if (effectiveMods.has('RightOption')) mods.push('RightOption');
    else if (effectiveMods.has('LeftOption')) mods.push('LeftOption');
    else if (effectiveMods.has('Option') || e.altKey) mods.push('Option');

    if (effectiveMods.has('RightShift')) mods.push('RightShift');
    else if (effectiveMods.has('LeftShift')) mods.push('LeftShift');
    else if (effectiveMods.has('Shift') || e.shiftKey) mods.push('Shift');

    if (effectiveMods.has('RightCommand')) mods.push('RightCommand');
    else if (effectiveMods.has('LeftCommand')) mods.push('LeftCommand');
    else if (effectiveMods.has('Command') || e.metaKey) mods.push('Command');

    if (mods.length === 0) {
      return isFKeyToken(keyPart) ? keyPart : null;
    }
    return [...mods, keyPart].join('+');
  }

  // Standard left/generic modifier + key combo -> canonical Tauri / Carbon global shortcut format
  const mods: string[] = [];
  if (e.metaKey || effectiveMods.has('LeftCommand') || effectiveMods.has('Command')) {
    mods.push('CommandOrControl');
  }
  if (e.ctrlKey || effectiveMods.has('LeftControl') || effectiveMods.has('Control')) {
    mods.push('Control');
  }
  if (e.altKey || effectiveMods.has('LeftOption') || effectiveMods.has('Option')) {
    mods.push('Alt');
  }
  if (e.shiftKey || effectiveMods.has('LeftShift') || effectiveMods.has('Shift')) {
    mods.push('Shift');
  }

  // Allow standalone F1-F20 keys without modifiers, otherwise require >=1 modifier.
  if (mods.length === 0) {
    return isFKeyToken(keyPart) ? keyPart : null;
  }

  return [...mods, keyPart].join('+');
}

function generalizeShortcutSides(spec: string): string | null {
  const trimmed = spec.trim();
  if (!trimmed) return null;

  const mapTokenForPrefix = (tok: string, isNativeCombo: boolean): string => {
    switch (tok) {
      case 'LeftOption':
      case 'RightOption':
        return isNativeCombo ? 'Option' : 'Alt';
      case 'LeftCommand':
      case 'RightCommand':
        return isNativeCombo ? 'Command' : 'CommandOrControl';
      case 'LeftControl':
      case 'RightControl':
        return 'Control';
      case 'LeftShift':
      case 'RightShift':
        return 'Shift';
      default:
        return tok;
    }
  };

  if (trimmed.startsWith('DoubleTap:')) {
    const mod = trimmed.slice('DoubleTap:'.length).trim();
    if (!SIDE_SPECIFIC_TOKENS.has(mod)) return null;
    return `DoubleTap:${mapTokenForPrefix(mod, true)}`;
  }

  if (trimmed.startsWith('Modifier:')) {
    const tokens = trimmed
      .slice('Modifier:'.length)
      .split('+')
      .map((t) => t.trim())
      .filter(Boolean);
    if (!tokens.some((t) => SIDE_SPECIFIC_TOKENS.has(t))) return null;
    const deduped: string[] = [];
    for (const t of tokens) {
      const next = mapTokenForPrefix(t, true);
      if (!deduped.includes(next)) deduped.push(next);
    }
    return `Modifier:${deduped.join('+')}`;
  }

  const parts = trimmed
    .split('+')
    .map((t) => t.trim())
    .filter(Boolean);
  if (parts.length < 2 || !parts.some((t) => SIDE_SPECIFIC_TOKENS.has(t))) {
    return null;
  }
  const hasFn = parts.includes('Fn');
  const key = parts[parts.length - 1];
  const dedupedMods: string[] = [];
  for (const m of parts.slice(0, -1)) {
    const next = mapTokenForPrefix(m, hasFn);
    if (!dedupedMods.includes(next)) dedupedMods.push(next);
  }
  return [...dedupedMods, key].join('+');
}

function formatLiveMods(tokens: readonly ModifierToken[], lang: Language): string {
  const labels = lang === 'de' ? MODIFIER_DISPLAY_DE : MODIFIER_DISPLAY_EN;
  return tokens.map((t) => labels[t]).join(' + ');
}

/**
 * Tactile macOS power-shortcut selector supporting single-side modifiers (e.g. Right Option),
 * Fn, multi-modifier chords (`Fn + Option`, `Fn + Right Option`), double-taps (`2× Fn`,
 * `2× Right Option`), extended key combos (`Fn + Space`, `Right Option + D`, `F13`–`F20`),
 * and standard global key combinations.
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
  const [liveMods, setLiveMods] = useState<ModifierToken[]>([]);
  const committedRef = useRef(false);
  const onApplyRef = useRef(onApply);

  useEffect(() => {
    onApplyRef.current = onApply;
  }, [onApply]);

  useEffect(() => {
    if (!recording) {
      setLiveMods([]);
      return;
    }

    committedRef.current = false;
    let disposed = false;
    let unlistenNative: (() => void) | null = null;
    let singleTapTimer: ReturnType<typeof setTimeout> | null = null;
    let prevNativeSnap = emptyRawSnapshot();
    let nativeSnap = emptyRawSnapshot();
    const domSnap = emptyRawSnapshot();
    let prevEffective = new Set<ModifierToken>();
    let gesture: {
      peakMods: Set<ModifierToken>;
      nativeConfirmed: Set<ModifierToken>;
      downAt: number;
      contaminated: boolean;
    } | null = null;
    let lastTap: { mod: ModifierToken; at: number } | null = null;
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
      setLiveMods([]);
      setRecording(false);
      Promise.resolve(onApplyRef.current(spec)).catch(() => {
        void stopNativeShortcutRecording();
      });
    };

    const syncEffectiveModifiers = () => {
      if (disposed || committedRef.current) return;

      const nextEffective = mergeEffectiveTokens(nativeSnap, domSnap);
      const now = Date.now();

      // Detect newly pressed modifiers
      for (const tok of nextEffective) {
        if (!prevEffective.has(tok)) {
          const likelySpuriousFn =
            tok === 'Fn' &&
            (nonModDownKeys.size > 0 ||
              now - lastNonModActivityAt < SPURIOUS_FN_WINDOW_MS);

          clearSingleTapTimer();
          const isSpeculativeSameFamilyDom =
            lastTap !== null &&
            modifierFamily(tok) !== null &&
            modifierFamily(tok) === modifierFamily(lastTap.mod) &&
            !isTokenInRawSnapshot(tok, nativeSnap);
          if (
            lastTap &&
            (nextEffective.size > 1 ||
              likelySpuriousFn ||
              (lastTap.mod !== tok && !isSpeculativeSameFamilyDom))
          ) {
            lastTap = null;
          }

          if (likelySpuriousFn) {
            if (gesture) gesture.contaminated = true;
            continue;
          }

          if (gesture === null) {
            gesture = {
              peakMods: new Set<ModifierToken>([tok]),
              nativeConfirmed: new Set<ModifierToken>(),
              downAt: now,
              contaminated: nonModDownKeys.size > 0,
            };
          } else {
            // If generic family token was previously recorded and exact side arrives, replace generic with exact side
            const fam = modifierFamily(tok);
            if (fam && tok !== fam) {
              gesture.peakMods.delete(fam);
            }
            gesture.peakMods.add(tok);
          }
        }
      }

      if (gesture !== null) {
        if (nativeSnap.fn) {
          gesture.nativeConfirmed.add('Fn');
        }
        for (const fam of FAMILIES) {
          const nativeFam = nativeSnap[fam];
          const leftTok = `Left${fam}` as ModifierToken;
          const rightTok = `Right${fam}` as ModifierToken;
          if (nativeFam.left) gesture.nativeConfirmed.add(leftTok);
          if (nativeFam.right) gesture.nativeConfirmed.add(rightTok);
          if (nativeFam.right && !nativeFam.left && !gesture.nativeConfirmed.has(leftTok)) {
            gesture.peakMods.delete(leftTok);
          }
          if (nativeFam.left && !nativeFam.right && !gesture.nativeConfirmed.has(rightTok)) {
            gesture.peakMods.delete(rightTok);
          }
        }
      }

      if (gesture && !gesture.contaminated && nextEffective.size > 0) {
        setLiveMods(orderTokens(gesture.peakMods));
      }

      // When all modifiers have been released, finalize the gesture
      if (prevEffective.size > 0 && nextEffective.size === 0 && gesture !== null) {
        const finished = gesture;
        gesture = null;

        const ordered = orderTokens(finished.peakMods);
        const isOnlySpuriousFn =
          ordered.length === 1 &&
          ordered[0] === 'Fn' &&
          (nonModDownKeys.size > 0 ||
            now - lastNonModActivityAt < SPURIOUS_FN_WINDOW_MS);

        if (finished.contaminated || ordered.length === 0 || isOnlySpuriousFn) {
          lastTap = null;
          setLiveMods([]);
          prevEffective = nextEffective;
          return;
        }

        if (ordered.length >= 2) {
          // Multi-modifier chord (e.g. Fn + RightOption, Fn + Option, LeftControl + LeftOption)
          lastTap = null;
          prevEffective = nextEffective;
          commitSpec(`Modifier:${ordered.join('+')}`);
          return;
        }

        const singleMod = ordered[0];
        if (lastTap && lastTap.mod === singleMod && now - lastTap.at <= DOUBLE_TAP_WINDOW_MS) {
          lastTap = null;
          prevEffective = nextEffective;
          commitSpec(`DoubleTap:${singleMod}`);
          return;
        }

        if (now - finished.downAt > HOLD_RELEASE_COMMIT_MS) {
          lastTap = null;
          prevEffective = nextEffective;
          commitSpec(`Modifier:${singleMod}`);
          return;
        }

        lastTap = { mod: singleMod, at: now };
        setLiveMods([singleMod]);
        singleTapTimer = setTimeout(() => {
          singleTapTimer = null;
          if (lastTap && lastTap.mod === singleMod) {
            lastTap = null;
            commitSpec(`Modifier:${singleMod}`);
          }
        }, SINGLE_TAP_DISAMBIGUATION_MS);
      }

      prevEffective = nextEffective;
    };

    const onWindowBlur = () => {
      clearSingleTapTimer();
      resetRawSnapshot(domSnap);
      resetRawSnapshot(prevNativeSnap);
      resetRawSnapshot(nativeSnap);
      nonModDownKeys.clear();
      prevEffective = new Set();
      gesture = null;
      lastTap = null;
      setLiveMods([]);
    };

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.key === 'Escape') {
        setRecording(false);
        return;
      }

      if (e.key === 'Unidentified' || e.key === 'CapsLock') {
        return;
      }

      const modTok = eventToModifierToken(e);
      if (modTok) {
        if (e.repeat) return;
        setDomToken(domSnap, modTok, true);
        syncEffectiveModifiers();
        return;
      }

      // Allow German/international dead keys (e.g. Option+E, Option+N) when physical e.code is mappable
      if (e.key === 'Dead' && !normalizeKeyPart(e)) {
        return;
      }

      // Non-modifier key pressed -> cancel modifier-only capture and evaluate combo / F-key
      nonModDownKeys.add(e.code || e.key);
      lastNonModActivityAt = Date.now();
      clearSingleTapTimer();
      lastTap = null;
      setLiveMods([]);
      if (gesture) {
        gesture.contaminated = true;
      }

      const effectiveNow = mergeEffectiveTokens(nativeSnap, domSnap);
      const combo = keyEventToComboSpec(e, effectiveNow);
      if (combo) {
        commitSpec(combo);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === 'Unidentified' || e.key === 'CapsLock') {
        return;
      }

      const modTok = eventToModifierToken(e);
      if (!modTok) {
        nonModDownKeys.delete(e.code || e.key);
        lastNonModActivityAt = Date.now();
        return;
      }

      e.preventDefault();
      e.stopPropagation();
      setDomToken(domSnap, modTok, false);
      syncEffectiveModifiers();
    };

    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('keyup', onKeyUp, true);
    window.addEventListener('blur', onWindowBlur);

    void (async () => {
      try {
        const unlisten = await subscribeShortcutRecorderModifiers((payload) => {
          if (disposed || committedRef.current) return;
          const nextNative = nativePayloadToRaw(payload);
          reconcileDomSnapWithNative(prevNativeSnap, nextNative, domSnap);
          prevNativeSnap = nextNative;
          nativeSnap = nextNative;
          syncEffectiveModifiers();
        });
        if (disposed) {
          unlisten();
          return;
        }
        unlistenNative = unlisten;
        await startNativeShortcutRecording();
      } catch {
        // Ignore when running outside Tauri runtime or if backend recording failed to start
      }
    })();

    return () => {
      disposed = true;
      clearSingleTapTimer();
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('keyup', onKeyUp, true);
      window.removeEventListener('blur', onWindowBlur);
      if (unlistenNative) {
        unlistenNative();
      }
      if (!committedRef.current) {
        void stopNativeShortcutRecording();
      }
    };
  }, [recording]);

  const generalizedSpec = !recording ? generalizeShortcutSides(value) : null;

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
              {liveMods.length > 0
                ? lang === 'de'
                  ? `Erkannt: ${formatLiveMods(liveMods, lang)} …`
                  : `Detected: ${formatLiveMods(liveMods, lang)} …`
                : lang === 'de'
                  ? 'Beliebige Taste, Fn+Option, 2× Fn oder Rechte ⌥ drücken… (Esc = Abbruch)'
                  : 'Press any key, Fn+Option, 2× Fn, or Right ⌥… (Esc to cancel)'}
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
          <>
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

            {generalizedSpec && (
              <button
                type="button"
                id={`${id}-any-side-btn`}
                className="mini-btn"
                title={
                  lang === 'de'
                    ? 'Linke und rechte Taste gleichermaßen erlauben'
                    : 'Allow both left and right side keys'
                }
                onClick={() => {
                  committedRef.current = true;
                  Promise.resolve(onApply(generalizedSpec)).catch(() => {
                    void stopNativeShortcutRecording();
                  });
                }}
              >
                {lang === 'de' ? 'Beide Seiten erlauben' : 'Allow either side'}
              </button>
            )}
          </>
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
