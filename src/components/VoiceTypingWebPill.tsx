import React, { useEffect, useState } from 'react';
import { AlertCircle, CheckCircle2, Loader2, Mic, ScanEye, Sparkles, Square, X } from 'lucide-react';
import type { AiProviderSettings, Language, VoiceTypingStatePayload } from '../types';
import { callRpc, subscribeBacktextEvents } from '../lib/ipc';
import { parseVoiceEditStatus } from '../lib/voiceEditStatus';
import {
  DEFAULT_DICTATION_POLISH_TEMPLATES,
  RadialDictationHud,
  type RadialSelectMeta,
} from './RadialDictationHud';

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
  const [radialSelectedId, setRadialSelectedId] = useState<string | null>(null);
  const [radialSessionKey, setRadialSessionKey] = useState<number>(0);
  const [audioLevel, setAudioLevel] = useState<number>(0);
  useEffect(() => {
    if (voiceTypingState.active && !voiceTypingState.text) {
      setRadialSelectedId(null);
      setRadialSessionKey((k) => k + 1);
    }
    if (!voiceTypingState.active) {
      setAudioLevel(0);
    }
  }, [voiceTypingState.active, voiceTypingState.text]);
  useEffect(() => {
    if (!voiceTypingState.active) return undefined;
    return subscribeBacktextEvents((ev) => {
      if (ev.event === 'voice_typing_audio_level') {
        const p = ev.payload as { level?: number };
        if (typeof p?.level === 'number' && Number.isFinite(p.level)) {
          setAudioLevel(Math.max(0, Math.min(1, p.level)));
        }
      }
    });
  }, [voiceTypingState.active]);
  const hudDetail =
    aiSettings.voice_typing_hud_detail === 'detailed'
      ? 'detailed'
      : aiSettings.voice_typing_hud_detail === 'radial'
        ? 'radial'
        : 'minimal';
  const templates = Array.isArray(aiSettings.voice_typing_templates)
    ? aiSettings.voice_typing_templates
    : [...DEFAULT_DICTATION_POLISH_TEMPLATES];
  const withScreenContext = Boolean(voiceTypingState.with_screen_context);

  if (hudDetail === 'radial') {
    return (
      <div id="voice-typing-floating-pill" className="voice-typing-pill-radial-wrap">
        <RadialDictationHud
          state={voiceTypingState}
          templates={templates}
          selectedTemplateId={radialSelectedId}
          triggerMode={aiSettings.voice_typing_trigger_mode === 'hold' ? 'hold' : 'toggle'}
          audioLevel={audioLevel}
          sessionKey={radialSessionKey}
          onSelectTemplate={(templateId: string | null, meta?: RadialSelectMeta) => {
            setRadialSelectedId(templateId);
            const payload: {
              templateId: string | null;
              page?: number;
              source?: 'pointer' | 'click' | 'wheel';
            } = { templateId };
            if (meta?.source === 'wheel') payload.source = 'wheel';
            if (typeof meta?.page === 'number' && meta.page > 0) payload.page = meta.page;
            void callRpc('set_dictation_session_template', payload).catch(() => {});
          }}
          onPageChange={(page: number) => {
            void callRpc('set_dictation_session_template', {
              templateId: null,
              page,
              pageOnly: true,
            }).catch(() => {});
          }}
          onInsert={onInsert}
          onCancel={onCancel}
        />
      </div>
    );
  }

  if (hudDetail !== 'detailed') {
    const voiceEdit = parseVoiceEditStatus(voiceTypingState, lang);
    const isProcessing =
      voiceEdit?.phase === 'working' ||
      (!voiceTypingState.active && voiceTypingState.status.includes('Transkribiert'));
    const isCancelled = !voiceTypingState.active && voiceTypingState.status === 'Abgebrochen';
    const isError =
      !voiceTypingState.active &&
      !isProcessing &&
      !isCancelled &&
      (voiceEdit?.phase === 'unchanged' ||
        voiceTypingState.status.startsWith('STT-Fehler') ||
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
      ? withScreenContext
        ? lang === 'de'
          ? 'Kontext-Diktat'
          : 'Context Dictation'
        : lang === 'de'
          ? 'Diktat läuft'
          : 'Dictating'
      : voiceEdit
        ? voiceEdit.label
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
            {withScreenContext && (
              <ScanEye size={13} className="dictation-radial-context-icon" />
            )}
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
        {voiceTypingState.active && (
          <button
            type="button"
            className="dictation-hud-minimal-cancel-btn"
            onMouseDown={(e) => e.preventDefault()}
            onClick={onCancel}
            title={lang === 'de' ? 'Diktat abbrechen (Esc)' : 'Cancel dictation (Esc)'}
            aria-label={lang === 'de' ? 'Diktat abbrechen' : 'Cancel dictation'}
          >
            <X size={11} />
          </button>
        )}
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
        {withScreenContext ? (
          <ScanEye size={13} style={{ flexShrink: 0, color: 'var(--accent-terracotta)' }} />
        ) : (
          <Mic size={13} style={{ flexShrink: 0 }} />
        )}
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
          {parseVoiceEditStatus(voiceTypingState, lang)?.label ?? voiceTypingState.status}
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
              ['off', lang === 'de' ? 'Aus' : 'Off'] as const,
              ...templates.map((t) => [t.id, t.name] as const),
            ]
          ).map(([choice, label]) => {
            const curMode =
              aiSettings.voice_typing_polish_mode ||
              (aiSettings.voice_typing_ai_polish === false ? 'off' : 'router');
            const curStyle = aiSettings.voice_typing_polish_style || 'clean';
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
