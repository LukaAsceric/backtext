import React, { useEffect, useRef, useState } from 'react';
import { Keyboard, X } from 'lucide-react';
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
  presets: readonly ShortcutPreset[];
  feedback?: { ok: boolean; msg: string } | null;
  onApply: (nextSpec: string) => Promise<void> | void;
}

const MODIFIER_CODE_TO_SPEC: Record<string, string> = {
  AltLeft: 'Option',
  AltRight: 'Option',
  MetaLeft: 'Command',
  MetaRight: 'Command',
  ControlLeft: 'Control',
  ControlRight: 'Control',
  ShiftLeft: 'Shift',
  ShiftRight: 'Shift',
};

function keyEventToComboSpec(e: KeyboardEvent): string | null {
  if (
    e.key === 'Shift' ||
    e.key === 'Control' ||
    e.key === 'Alt' ||
    e.key === 'Meta' ||
    e.key === 'CapsLock' ||
    e.key === 'Dead'
  ) {
    return null;
  }

  const mods: string[] = [];
  if (e.metaKey) mods.push('CommandOrControl');
  if (e.ctrlKey) mods.push('Control');
  if (e.altKey) mods.push('Alt');
  if (e.shiftKey) mods.push('Shift');

  // Require at least one modifier for standard key combos so typing letters doesn't hijack the OS
  if (mods.length === 0) return null;

  let keyPart: string;
  if (e.code === 'Space') {
    keyPart = 'Space';
  } else if (e.code.startsWith('Key') && e.code.length === 4) {
    keyPart = e.code.slice(3).toUpperCase();
  } else if (e.code.startsWith('Digit') && e.code.length === 6) {
    keyPart = e.code.slice(5);
  } else if (/^F([1-9]|1[0-2])$/.test(e.code)) {
    keyPart = e.code;
  } else if (e.key === 'Tab' || e.key === 'Enter' || e.key === 'Backspace') {
    keyPart = e.key;
  } else {
    return null;
  }

  return [...mods, keyPart].join('+');
}

/**
 * Tactile macOS shortcut selector with quick preset chips (including Double-Tap Option/Command
 * and single-modifier triggers) plus a live key-recorder capturing combos or double-tap modifiers.
 */
export const ShortcutTriggerPicker: React.FC<ShortcutTriggerPickerProps> = ({
  id,
  lang,
  value,
  displayLabel,
  presets,
  feedback,
  onApply,
}) => {
  const [recording, setRecording] = useState(false);
  const lastModTapRef = useRef<{ mod: string; at: number } | null>(null);
  const modDownRef = useRef<{ mod: string; contaminated: boolean } | null>(null);

  useEffect(() => {
    if (!recording) {
      lastModTapRef.current = null;
      modDownRef.current = null;
      return;
    }

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.key === 'Escape') {
        setRecording(false);
        return;
      }

      const modName = MODIFIER_CODE_TO_SPEC[e.code];
      if (modName) {
        if (e.repeat) return;
        const otherModsPressed =
          (modName !== 'Option' && e.altKey) ||
          (modName !== 'Command' && e.metaKey) ||
          (modName !== 'Control' && e.ctrlKey) ||
          (modName !== 'Shift' && e.shiftKey);
        modDownRef.current = { mod: modName, contaminated: otherModsPressed };
        return;
      }

      // Non-modifier key pressed → try standard combo capture
      if (modDownRef.current) {
        modDownRef.current.contaminated = true;
      }
      lastModTapRef.current = null;

      const combo = keyEventToComboSpec(e);
      if (combo) {
        setRecording(false);
        void onApply(combo);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      const modName = MODIFIER_CODE_TO_SPEC[e.code];
      if (!modName) return;
      e.preventDefault();
      e.stopPropagation();

      const active = modDownRef.current;
      modDownRef.current = null;
      if (!active || active.mod !== modName || active.contaminated) {
        lastModTapRef.current = null;
        return;
      }

      const now = Date.now();
      const prev = lastModTapRef.current;
      if (prev && prev.mod === modName && now - prev.at <= 450) {
        lastModTapRef.current = null;
        setRecording(false);
        void onApply(`DoubleTap:${modName}`);
      } else {
        lastModTapRef.current = { mod: modName, at: now };
      }
    };

    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('keyup', onKeyUp, true);
    return () => {
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('keyup', onKeyUp, true);
    };
  }, [recording, onApply]);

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
              {lang === 'de'
                ? 'Kombi drücken oder z. B. 2× ⌥ Option tippen… (Esc = Abbruch)'
                : 'Press combo or double-tap e.g. ⌥ Option… (Esc to cancel)'}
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
            onClick={() => setRecording(true)}
          >
            <Keyboard size={12} />
            {lang === 'de' ? 'Eigene Taste aufzeichnen…' : 'Record custom key…'}
          </button>
        )}
      </div>

      <div className="shortcut-preset-row">
        {presets.map((preset) => (
          <button
            key={preset.value}
            type="button"
            id={`${id}-preset-${preset.value.replace(/[^a-zA-Z0-9]/g, '_')}`}
            className={`mini-btn ${value === preset.value ? 'active-choice' : ''}`}
            title={preset.hint}
            onClick={() => {
              setRecording(false);
              void onApply(preset.value);
            }}
          >
            {preset.label}
          </button>
        ))}
      </div>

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
