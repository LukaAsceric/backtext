import React from 'react';
import { AlertCircle, CheckCircle2, Loader2, Mic, Sparkles, Square, X } from 'lucide-react';
import type { AiProviderSettings, Language, VoiceTypingStatePayload } from '../types';

interface VoiceTypingWebPillProps {
  lang: Language;
  voiceTypingState: VoiceTypingStatePayload;
  aiSettings: AiProviderSettings;
  onCancel: () => void;
  onInsert: () => void;
  onSelectPolish: (params: { mode?: string; style?: string }) => Promise<void>;
}

export const VoiceTypingWebPill: React.FC<VoiceTypingWebPillProps> = ({
  lang,
  voiceTypingState,
  aiSettings,
  onCancel,
  onInsert,
  onSelectPolish,
}) => {
  const isDetailed = aiSettings.voice_typing_hud_detail === 'detailed';

  if (!isDetailed) {
    const isProcessing = !voiceTypingState.active && voiceTypingState.status.includes('Transkribiert');
    const isCancelled = !voiceTypingState.active && voiceTypingState.status === 'Abgebrochen';
    const isError =
      !voiceTypingState.active &&
      !isProcessing &&
      !isCancelled &&
      (voiceTypingState.status.startsWith('STT-Fehler') ||
        voiceTypingState.status.includes('Keine Sprache') ||
        voiceTypingState.status.includes('Fehler'));

    const stateClass = voiceTypingState.active
      ? 'recording'
      : isProcessing
        ? 'processing'
        : isCancelled
          ? 'cancelled'
          : isError
            ? 'error'
            : 'done';

    const minimalLabel = voiceTypingState.active
      ? lang === 'de'
        ? 'Diktat läuft'
        : 'Dictating'
      : isProcessing
        ? lang === 'de'
          ? 'Verarbeite…'
          : 'Processing…'
        : isCancelled
          ? lang === 'de'
            ? 'Abgebrochen'
            : 'Cancelled'
          : isError
            ? lang === 'de'
              ? 'Fehler'
              : 'Error'
            : voiceTypingState.status.toLowerCase().includes('eingefügt')
              ? lang === 'de'
                ? 'Eingefügt'
                : 'Inserted'
              : lang === 'de'
                ? 'Fertig'
                : 'Done';

    return (
      <div
        id="voice-typing-floating-pill"
        className={`voice-typing-pill voice-typing-pill-minimal ${stateClass} ${voiceTypingState.active ? 'active' : ''}`}
        role="status"
        aria-live="polite"
      >
        {voiceTypingState.active ? (
          <>
            <span className="dictation-hud-dot" aria-label="Aufnahme aktiv" />
            <span className="dictation-hud-wave" aria-hidden="true">
              <span className="dictation-hud-wave-bar" />
              <span className="dictation-hud-wave-bar" />
              <span className="dictation-hud-wave-bar" />
              <span className="dictation-hud-wave-bar" />
            </span>
          </>
        ) : isProcessing ? (
          <Loader2 size={13} className="dictation-hud-spin" />
        ) : isCancelled ? (
          <X size={13} className="dictation-hud-icon-muted" />
        ) : isError ? (
          <AlertCircle size={13} className="dictation-hud-icon-error" />
        ) : (
          <CheckCircle2 size={13} className="dictation-hud-icon-done" />
        )}
        <span className="dictation-hud-minimal-label">{minimalLabel}</span>
      </div>
    );
  }

  return (
    <div
      id="voice-typing-floating-pill"
      className={`voice-typing-pill ${voiceTypingState.active ? 'active' : ''}`}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, width: '100%' }}>
        <span className={`status-dot ${voiceTypingState.active ? 'recording' : 'active'}`} />
        <Mic size={13} style={{ flexShrink: 0 }} />
        <span
          style={{
            fontWeight: 600,
            flex: 1,
            minWidth: 0,
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
          }}
        >
          {voiceTypingState.status}
        </span>
        {voiceTypingState.active && (
          <>
            <button type="button" className="mini-btn" onClick={onCancel}>
              {lang === 'de' ? 'Abbrechen' : 'Cancel'}
            </button>
            <button
              type="button"
              className="mini-btn active-choice"
              style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
              onClick={onInsert}
            >
              <Square size={10} />
              {lang === 'de' ? 'Einfügen ↵' : 'Insert ↵'}
            </button>
          </>
        )}
      </div>
      {voiceTypingState.text && (
        <div
          style={{
            fontSize: 12,
            color: 'var(--text-secondary)',
            background: 'var(--bg-surface-subtle)',
            border: '1px solid var(--border-subtle)',
            borderRadius: 8,
            padding: '5px 8px',
            width: '100%',
            maxHeight: 54,
            overflowY: 'auto',
            lineHeight: 1.4,
          }}
        >
          {voiceTypingState.text}
        </div>
      )}
      <div
        className="dictation-hud-style-bar"
        style={{ width: '100%' }}
        role="radiogroup"
        aria-label={lang === 'de' ? 'Feinschliff-Stil' : 'Polish Style'}
      >
        <span className="dictation-hud-style-label">
          <Sparkles size={11} />
          {lang === 'de' ? 'Feinschliff' : 'Polish'}
        </span>
        <div className="dictation-hud-style-pills">
          {(
            [
              ['off', lang === 'de' ? 'Aus' : 'Off'],
              ['minimal', 'Minimal'],
              ['clean', lang === 'de' ? 'Klar' : 'Clean'],
              ['bullets', lang === 'de' ? 'Stichpunkte' : 'Bullets'],
              ...(aiSettings.voice_typing_custom_prompt?.trim() ||
              aiSettings.voice_typing_polish_style === 'custom'
                ? ([['custom', lang === 'de' ? 'Eigener' : 'Custom']] as const)
                : []),
            ] as const
          ).map(([choice, label]) => {
            const curMode =
              aiSettings.voice_typing_polish_mode ||
              (aiSettings.voice_typing_ai_polish === false ? 'off' : 'router');
            const curStyle = aiSettings.voice_typing_polish_style || 'minimal';
            const active = curMode === 'off' ? choice === 'off' : curStyle === choice;
            return (
              <button
                key={choice}
                type="button"
                role="radio"
                aria-checked={active}
                className={`dictation-hud-style-pill ${active ? 'active' : ''}`}
                onMouseDown={(e) => e.preventDefault()}
                onClick={async () => {
                  const params =
                    choice === 'off'
                      ? { mode: 'off' }
                      : {
                          style: choice,
                          ...(curMode === 'off' ? { mode: 'router' } : {}),
                        };
                  await onSelectPolish(params);
                }}
              >
                {label}
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
};
