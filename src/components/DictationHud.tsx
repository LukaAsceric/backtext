import React, { useCallback, useEffect, useRef, useState } from 'react';
import { CheckCircle2, Loader2, Sparkles, X, AlertCircle } from 'lucide-react';
import type { VoiceTypingStatePayload } from '../types';
import { callRpc, subscribeBacktextEvents } from '../lib/ipc';

type PolishChoice = 'off' | 'minimal' | 'clean' | 'bullets' | 'custom';
type HudDetailMode = 'minimal' | 'detailed';

function formatSttEngineLabel(provider?: string | null, localModelId?: string | null): string {
  switch (provider) {
    case 'local_nemotron':
    case 'local_whisper':
      switch (localModelId) {
        case 'cohere-transcribe-2-q8_0':
        case undefined:
        case null:
        case '':
          return 'Cohere 2 (2B)';
        case 'cohere-transcribe-2-nano-q8_0':
          return 'Cohere 2 Nano';
        default: {
          const stripped = localModelId
            .replace(/^custom-/, '')
            .replace(/-(q[0-9]_[a-z0-9_]+|f16|f32)$/i, '');
          const clean = stripped || localModelId;
          return clean.length > 22 ? `${clean.slice(0, 21)}…` : clean;
        }
      }
    case 'openrouter_nemotron':
      return 'Nemotron 3.5';
    case 'deepgram':
      return 'Deepgram';
    case 'groq_whisper':
      return 'Groq';
    case 'openai_audio':
      return 'OpenAI';
    default:
      return 'Cohere 2';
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

function readHudDetailFromStorage(): HudDetailMode {
  try {
    return localStorage.getItem('backtext-hud-detail') === 'detailed' ? 'detailed' : 'minimal';
  } catch {
    return 'minimal';
  }
}

/**
 * Global floating non-activating Dictation HUD window (`index.html?window=dictation`).
 * Supports two detail levels:
 * - `minimal` (default): ultra-compact visual indicator showing only that dictation is running.
 * - `detailed`: full floating caption card with live transcript preview, polish selector, and actions.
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
  const [hudDetail, setHudDetail] = useState<HudDetailMode>(readHudDetailFromStorage);
  const [engineLabel, setEngineLabel] = useState<string>('Cohere 2 (2B)');
  const [polishMode, setPolishMode] = useState<'off' | 'router' | 'local_ollama'>('router');
  const [polishStyle, setPolishStyle] = useState<'minimal' | 'clean' | 'bullets' | 'custom'>(
    'minimal',
  );
  const [hasCustomPrompt, setHasCustomPrompt] = useState<boolean>(false);
  const [busyAction, setBusyAction] = useState<boolean>(false);
  const lastActivePolishModeRef = useRef<'router' | 'local_ollama'>('router');
  const captionRef = useRef<HTMLDivElement | null>(null);

  const refreshMetadata = () => {
    syncThemeFromStorage();
    callRpc('get_daemon_telemetry')
      .then((tel) => {
        if (tel?.voice_typing_shortcut) {
          setShortcutLabel(tel.voice_typing_shortcut);
        }
        if (tel?.voice_typing_trigger_mode === 'hold' || tel?.voice_typing_trigger_mode === 'toggle') {
          setTriggerMode(tel.voice_typing_trigger_mode);
        }
      })
      .catch(() => {});
    callRpc('get_ai_settings')
      .then((ai) => {
        const nextHudDetail: HudDetailMode =
          ai?.voice_typing_hud_detail === 'detailed' ? 'detailed' : 'minimal';
        setHudDetail(nextHudDetail);
        try {
          localStorage.setItem('backtext-hud-detail', nextHudDetail);
        } catch {
          // ignore storage errors in restricted contexts
        }
        if (ai?.stt_provider) {
          setEngineLabel(formatSttEngineLabel(ai.stt_provider, ai.nemotron_model_id));
        }
        if (ai?.voice_typing_trigger_mode === 'hold' || ai?.voice_typing_trigger_mode === 'toggle') {
          setTriggerMode(ai.voice_typing_trigger_mode);
        }
        const rawMode = ai?.voice_typing_polish_mode;
        const resolvedMode: 'off' | 'router' | 'local_ollama' =
          rawMode === 'off' || rawMode === 'router' || rawMode === 'local_ollama'
            ? rawMode
            : ai?.voice_typing_ai_polish === false
              ? 'off'
              : 'router';
        setPolishMode(resolvedMode);
        if (resolvedMode !== 'off') {
          lastActivePolishModeRef.current = resolvedMode;
        }
        const rawStyle = ai?.voice_typing_polish_style;
        if (
          rawStyle === 'minimal' ||
          rawStyle === 'clean' ||
          rawStyle === 'bullets' ||
          rawStyle === 'custom'
        ) {
          setPolishStyle(rawStyle);
        }
        setHasCustomPrompt(Boolean(ai?.voice_typing_custom_prompt?.trim()));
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
      if (!ev.key || ev.key === 'backtext-hud-detail') {
        setHudDetail(readHudDetailFromStorage());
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
            // Fresh dictation session started — reset timer & preview and re-sync theme/engine/polish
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

  const handleSelectPolish = (choice: PolishChoice) => {
    if (choice === 'off') {
      setPolishMode('off');
      void callRpc('set_voice_typing_polish', { mode: 'off' }).catch(() => {});
      return;
    }
    const nextMode = polishMode === 'off' ? lastActivePolishModeRef.current : polishMode;
    setPolishMode(nextMode);
    setPolishStyle(choice);
    void callRpc('set_voice_typing_polish', {
      mode: nextMode,
      style: choice,
    }).catch(() => {});
  };

  const handleInsert = useCallback(async () => {
    if (busyAction || !state.active) return;
    setBusyAction(true);
    try {
      await callRpc('toggle_voice_typing', { mode: 'system' });
    } catch {
      setBusyAction(false);
    }
  }, [busyAction, state.active]);

  const handleCancel = useCallback(async () => {
    if (busyAction || !state.active) return;
    setBusyAction(true);
    try {
      await callRpc('cancel_dictation');
    } catch {
      setBusyAction(false);
    }
  }, [busyAction, state.active]);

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
  }, [state.active, handleCancel, handleInsert]);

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

  const minimalStatusLabel = state.active
    ? 'Diktat läuft'
    : isProcessing
      ? 'Verarbeite…'
      : isCancelled
        ? 'Abgebrochen'
        : isError
          ? 'Fehler'
          : state.status.toLowerCase().includes('eingefügt')
            ? 'Eingefügt'
            : 'Fertig';

  if (hudDetail === 'minimal') {
    return (
      <div className="dictation-hud-root is-minimal" id="global-dictation-hud">
        <div
          id="hud-dictation-minimal"
          className={`dictation-hud-pill-minimal ${cardStateClass}`}
          role="status"
          aria-live="polite"
        >
          {state.active ? (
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
          <span className="dictation-hud-minimal-label" id="hud-dictation-status">
            {minimalStatusLabel}
          </span>
        </div>
      </div>
    );
  }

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

  const activeChoice: PolishChoice = polishMode === 'off' ? 'off' : polishStyle;
  const polishOptions: Array<{ id: PolishChoice; label: string; title: string }> = [
    { id: 'off', label: 'Aus', title: 'Rohtext ohne KI-Feinschliff einfügen' },
    { id: 'minimal', label: 'Minimal', title: 'Nur Satzzeichen & Füllwörter bereinigen' },
    { id: 'clean', label: 'Klar', title: 'Klar & professionell ausformulieren' },
    { id: 'bullets', label: 'Stichpunkte', title: 'Als kompakte Stichpunkte strukturieren' },
  ];
  if (hasCustomPrompt || polishStyle === 'custom') {
    polishOptions.push({
      id: 'custom',
      label: 'Eigener',
      title: 'Eigenen Feinschliff-Prompt aus den Einstellungen verwenden',
    });
  }

  return (
    <div className="dictation-hud-root" id="global-dictation-hud">
      <div id="hud-dictation-detailed" className={`dictation-hud-card ${cardStateClass}`}>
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
                  onMouseDown={(e) => e.preventDefault()}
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
                  onMouseDown={(e) => e.preventDefault()}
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

        <div
          className="dictation-hud-style-bar"
          id="hud-polish-style-bar"
          role="radiogroup"
          aria-label="Feinschliff-Stil"
        >
          <span className="dictation-hud-style-label">
            <Sparkles size={11} />
            Feinschliff
          </span>
          <div className="dictation-hud-style-pills">
            {polishOptions.map((opt) => {
              const isSelected = activeChoice === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={isSelected}
                  id={`hud-polish-style-${opt.id}`}
                  className={`dictation-hud-style-pill ${isSelected ? 'active' : ''}`}
                  disabled={isProcessing}
                  title={opt.title}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => handleSelectPolish(opt.id)}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>
      </div>
    </div>
  );
};

