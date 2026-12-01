import React, { useEffect, useRef, useState } from 'react';
import { CheckCircle2, Loader2, X, AlertCircle } from 'lucide-react';
import type { VoiceTypingStatePayload } from '../types';
import { callRpc, subscribeBacktextEvents } from '../lib/ipc';

function formatSttEngineLabel(provider?: string | null, localModelId?: string | null): string {
  switch (provider) {
    case 'local_nemotron':
      switch (localModelId) {
        case 'fluid-speech-pro-q8_0':
          return 'Fluid Speech Pro';
        case 'parakeet-ultra-q8_0':
          return 'Parakeet Ultra';
        case 'cohere-transcribe-q5_0':
          return 'Cohere 2B';
        default:
          return 'Nemotron 0.6B';
      }
    case 'openrouter_nemotron':
      return 'Nemotron 3.5';
    case 'deepgram':
      return 'Deepgram';
    case 'groq_whisper':
      return 'Groq';
    case 'openai_audio':
      return 'OpenAI';
    case 'local_whisper':
    default:
      return 'Whisper';
  }
}

function formatElapsed(totalSeconds: number): string {
  const mins = Math.floor(totalSeconds / 60);
  const secs = totalSeconds % 60;
  return `${mins}:${secs.toString().padStart(2, '0')}`;
}

function syncThemeFromStorage(): void {
  try {
    const saved = localStorage.getItem('backtext-theme');
    const theme = saved === 'dark' ? 'dark' : 'light';
    document.documentElement.setAttribute('data-theme', theme);
  } catch {
    // ignore storage errors in restricted contexts
  }
}

/**
 * Global floating non-activating Dictation HUD window (`index.html?window=dictation`).
 * Design B — "Granola Floating Caption Card": floats cleanly above all macOS apps
 * (Word, Safari, Slack, Cursor) without stealing keyboard focus, displaying a live
 * streaming transcription preview with clear Cancel and Insert actions.
 */
export const DictationHud: React.FC = () => {
  const [state, setState] = useState<VoiceTypingStatePayload>({
    active: true,
    mode: 'system',
    status: 'Diktat · Aktive App',
    text: null,
    target_app: null,
  });
  const [liveText, setLiveText] = useState<string>('');
  const [elapsedSec, setElapsedSec] = useState<number>(0);
  const [shortcutLabel, setShortcutLabel] = useState<string>('⌥⇧ D');
  const [triggerMode, setTriggerMode] = useState<'toggle' | 'hold'>('toggle');
  const [engineLabel, setEngineLabel] = useState<string>('Whisper');
  const [busyAction, setBusyAction] = useState<boolean>(false);
  const captionRef = useRef<HTMLDivElement | null>(null);

  const refreshMetadata = () => {
    syncThemeFromStorage();
    callRpc<{ voice_typing_shortcut?: string; voice_typing_trigger_mode?: string }>(
      'get_daemon_telemetry',
    )
      .then((tel) => {
        if (tel?.voice_typing_shortcut) {
          setShortcutLabel(tel.voice_typing_shortcut);
        }
        if (tel?.voice_typing_trigger_mode === 'hold' || tel?.voice_typing_trigger_mode === 'toggle') {
          setTriggerMode(tel.voice_typing_trigger_mode);
        }
      })
      .catch(() => {});
    callRpc<{
      stt_provider?: string;
      nemotron_model_id?: string;
      voice_typing_trigger_mode?: string;
    }>('get_ai_settings')
      .then((ai) => {
        if (ai?.stt_provider) {
          setEngineLabel(formatSttEngineLabel(ai.stt_provider, ai.nemotron_model_id));
        }
        if (ai?.voice_typing_trigger_mode === 'hold' || ai?.voice_typing_trigger_mode === 'toggle') {
          setTriggerMode(ai.voice_typing_trigger_mode);
        }
      })
      .catch(() => {});
  };

  useEffect(() => {
    document.documentElement.classList.add('hud-window');
    document.body.classList.add('hud-window');
    refreshMetadata();

    const onStorage = (ev: StorageEvent) => {
      if (!ev.key || ev.key === 'backtext-theme') {
        syncThemeFromStorage();
      }
    };
    window.addEventListener('storage', onStorage);

    const unsub = subscribeBacktextEvents((ev) => {
      if (ev.event === 'voice_typing_state_changed') {
        const payload = ev.payload as VoiceTypingStatePayload;
        if (payload.mode === 'system') {
          setState(payload);
          setBusyAction(false);

          if (payload.active && payload.text === null) {
            // Fresh dictation session started — reset timer & preview and re-sync theme/engine
            setLiveText('');
            setElapsedSec(0);
            refreshMetadata();
          } else if (payload.active && typeof payload.text === 'string') {
            setLiveText(payload.text);
          } else if (!payload.active) {
            if (payload.status === 'Abgebrochen') {
              setLiveText('');
            } else if (typeof payload.text === 'string' && payload.text.trim().length > 0) {
              setLiveText(payload.text);
            }
            // Note: while processing ("Transkribiert & bereinigt…"), payload.text is null,
            // so we intentionally keep the latest liveText visible with zero flicker.
          }
        }
      } else if (ev.event === 'daemon_telemetry_updated') {
        const tel = ev.payload as { voice_typing_shortcut?: string };
        if (tel?.voice_typing_shortcut) {
          setShortcutLabel(tel.voice_typing_shortcut);
        }
      }
    });

    return () => {
      unsub();
      window.removeEventListener('storage', onStorage);
      document.documentElement.classList.remove('hud-window');
      document.body.classList.remove('hud-window');
    };
  }, []);

  // Tick live recording timer while actively dictating
  useEffect(() => {
    if (!state.active) return;
    const id = window.setInterval(() => {
      setElapsedSec((prev) => prev + 1);
    }, 1000);
    return () => window.clearInterval(id);
  }, [state.active]);

  // Keep live caption box smoothly scrolled to the newest dictated words
  useEffect(() => {
    if (captionRef.current) {
      captionRef.current.scrollTop = captionRef.current.scrollHeight;
    }
  }, [liveText]);

  const handleInsert = async () => {
    if (busyAction || !state.active) return;
    setBusyAction(true);
    try {
      await callRpc('toggle_voice_typing', { mode: 'system' });
    } catch {
      setBusyAction(false);
    }
  };

  const handleCancel = async () => {
    if (busyAction || !state.active) return;
    setBusyAction(true);
    try {
      await callRpc('cancel_dictation');
    } catch {
      setBusyAction(false);
    }
  };

  // Keyboard shortcuts when the HUD window is focused (e.g. direct click or preview)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!state.active) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        void handleCancel();
      } else if (e.key === 'Enter' && !e.shiftKey) {
        e.preventDefault();
        void handleInsert();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [state.active, busyAction]);

  const isProcessing = !state.active && state.status.includes('Transkribiert');
  const isCancelled = !state.active && state.status === 'Abgebrochen';
  const isError =
    !state.active &&
    !isProcessing &&
    !isCancelled &&
    (state.status.startsWith('STT-Fehler') ||
      state.status.includes('Keine Sprache') ||
      state.status.includes('Fehler'));
  const isDone = !state.active && !isProcessing && !isCancelled && !isError;

  const cardStateClass = state.active
    ? 'recording'
    : isProcessing
      ? 'processing'
      : isCancelled
        ? 'cancelled'
        : isError
          ? 'error'
          : 'done';

  const headerTitle = state.active
    ? `Diktat · ${state.target_app || 'Aktive App'}`
    : state.status;

  const displayPlaceholder = isCancelled
    ? 'Diktat abgebrochen — nichts eingefügt.'
    : isError
      ? state.status
      : isProcessing
        ? 'Bereinige Text & wende Fachwörterbuch an…'
        : triggerMode === 'hold'
          ? 'Sprich jetzt — Taste loslassen zum Einfügen…'
          : 'Sprich jetzt — Live-Vorschau erscheint sofort…';

  return (
    <div className="dictation-hud-root" id="global-dictation-hud">
      <div className={`dictation-hud-card ${cardStateClass}`}>
        <div className="dictation-hud-header">
          <div className="dictation-hud-meta">
            {state.active ? (
              <span className="dictation-hud-dot" aria-label="Aufnahme aktiv" />
            ) : isProcessing ? (
              <Loader2 size={13} className="dictation-hud-spin" />
            ) : isCancelled ? (
              <X size={13} className="dictation-hud-icon-muted" />
            ) : isError ? (
              <AlertCircle size={13} className="dictation-hud-icon-error" />
            ) : (
              <CheckCircle2 size={13} className="dictation-hud-icon-done" />
            )}

            <span className="dictation-hud-title" id="hud-dictation-status" title={headerTitle}>
              {headerTitle}
            </span>

            <span className="dictation-hud-engine" id="hud-dictation-engine">
              {engineLabel}
            </span>
          </div>

          <div className="dictation-hud-actions">
            <span className="dictation-hud-timer" id="hud-dictation-timer">
              {state.active
                ? formatElapsed(elapsedSec)
                : isProcessing
                  ? '…'
                  : isDone
                    ? 'Fertig'
                    : ''}
            </span>

            {state.active ? (
              <>
                <button
                  type="button"
                  id="hud-cancel-dictation-btn"
                  className="dictation-hud-btn-ghost"
                  onClick={handleCancel}
                  disabled={busyAction}
                  title="Diktat verwerfen (Esc)"
                >
                  Abbrechen
                </button>
                <button
                  type="button"
                  id="hud-stop-dictation-btn"
                  className="dictation-hud-btn-primary"
                  onClick={handleInsert}
                  disabled={busyAction}
                  title={`Diktat beenden & einfügen (${shortcutLabel})`}
                >
                  Einfügen ↵
                </button>
              </>
            ) : (
              <span className="dictation-hud-kbd">{shortcutLabel}</span>
            )}
          </div>
        </div>

        <div
          ref={captionRef}
          id="hud-dictation-caption"
          className={`dictation-hud-caption ${liveText ? 'has-text' : 'is-empty'}`}
        >
          {liveText ? (
            <>
              <span className="dictation-hud-caption-text">{liveText}</span>
              {state.active && <span className="dictation-hud-caret" aria-hidden="true" />}
            </>
          ) : (
            <span className="dictation-hud-placeholder">
              {displayPlaceholder}
              {state.active && <span className="dictation-hud-caret" aria-hidden="true" />}
            </span>
          )}
        </div>
      </div>
    </div>
  );
};
