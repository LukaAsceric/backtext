import React, { useCallback, useEffect, useRef, useState } from 'react';
import { AlertCircle, CheckCircle2, Loader2, ScanEye, Sparkles, X } from 'lucide-react';
import type {
  DictationPolishTemplate,
  DictationWordAutoAddedPayload,
  VoiceTypingStatePayload,
} from '../types';
import {
  callRpc,
  isTauriRuntime,
  subscribeBacktextEvents,
  subscribeHudHidden,
} from '../lib/ipc';
import { parseDictationError } from '../lib/dictationError';
import { parseVoiceEditStatus } from '../lib/voiceEditStatus';
import {
  DEFAULT_DICTATION_POLISH_TEMPLATES,
  RadialDictationHud,
  type RadialSelectMeta,
} from './RadialDictationHud';

type HudDetailMode = 'minimal' | 'radial' | 'detailed';

function normalizeHudDetail(raw?: string | null): HudDetailMode {
  if (raw === 'detailed') return 'detailed';
  if (raw === 'radial') return 'radial';
  return 'minimal';
}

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
    return normalizeHudDetail(localStorage.getItem('backtext-hud-detail'));
  } catch {
    return 'minimal';
  }
}

/**
 * Global floating non-activating Dictation HUD window (`index.html?window=dictation`).
 * Supports three display styles:
 * - `minimal` (default): ultra-compact visual indicator showing only that dictation is running.
 * - `radial`: circular cursor-centered donut menu defaulting to pure transcription in the center
 *   with user-managed polish templates arranged as selectable ring slices.
 * - `detailed`: full floating caption card with live transcript preview, polish selector, and actions.
 */
export const DictationHud: React.FC = () => {
  // In Tauri, the `dictation` window is pre-created hidden (`visible: false`). Stay completely
  // unmounted with zero timers, animations, or GPU layers until a real dictation session begins.
  // Outside Tauri (browser preview & unit tests), start visible so standalone rendering works.
  const [hudVisible, setHudVisible] = useState<boolean>(() => !isTauriRuntime());
  const [state, setState] = useState<VoiceTypingStatePayload>(() => ({
    active: !isTauriRuntime(),
    mode: 'system',
    status: 'Diktat · Aktive App',
    text: null,
    target_app: null,
    with_screen_context: false,
  }));
  const [liveText, setLiveText] = useState<string>('');
  const [elapsedSec, setElapsedSec] = useState<number>(0);
  const [shortcutLabel, setShortcutLabel] = useState<string>('⌥⇧ D');
  const [triggerMode, setTriggerMode] = useState<'toggle' | 'hold'>('toggle');
  const [hudDetail, setHudDetail] = useState<HudDetailMode>(readHudDetailFromStorage);
  const [engineLabel, setEngineLabel] = useState<string>('Cohere 2 (2B)');
  const [polishMode, setPolishMode] = useState<'off' | 'router' | 'local_ollama'>('router');
  const [polishStyle, setPolishStyle] = useState<string>('clean');
  const [templates, setTemplates] = useState<DictationPolishTemplate[]>([
    ...DEFAULT_DICTATION_POLISH_TEMPLATES,
  ]);
  const [radialSelectedId, setRadialSelectedId] = useState<string | null>(null);
  const [radialSessionKey, setRadialSessionKey] = useState<number>(0);
  const [audioLevel, setAudioLevel] = useState<number>(0);
  const [busyAction, setBusyAction] = useState<boolean>(false);
  const [autoWord, setAutoWord] = useState<DictationWordAutoAddedPayload | null>(null);
  const dictationActiveRef = useRef<boolean>(false);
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
        const nextHudDetail = normalizeHudDetail(ai?.voice_typing_hud_detail);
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
        if (Array.isArray(ai?.voice_typing_templates)) {
          setTemplates(ai.voice_typing_templates);
        }
        const rawStyle = ai?.voice_typing_polish_style?.trim();
        if (rawStyle) {
          setPolishStyle(rawStyle);
        }
      })
      .catch(() => {});
  };

  useEffect(() => {
    document.documentElement.classList.add('hud-window');
    document.body.classList.add('hud-window');
    syncThemeFromStorage();
    if (!isTauriRuntime()) {
      refreshMetadata();
    }

    const onStorage = (ev: StorageEvent) => {
      if (!ev.key || ev.key === 'backtext-theme') {
        syncThemeFromStorage();
      }
      if (!ev.key || ev.key === 'backtext-hud-detail') {
        setHudDetail(readHudDetailFromStorage());
      }
    };
    window.addEventListener('storage', onStorage);

    const unsubHidden = subscribeHudHidden(() => {
      setHudVisible(false);
      setAutoWord(null);
      dictationActiveRef.current = false;
      setBusyAction(false);
      setAudioLevel(0);
      setState((prev) => (prev.active ? { ...prev, active: false } : prev));
    });

    const unsub = subscribeBacktextEvents((ev) => {
      if (ev.event === 'voice_typing_audio_level') {
        const payload = ev.payload as { level?: number };
        if (typeof payload?.level === 'number' && Number.isFinite(payload.level)) {
          setAudioLevel(Math.max(0, Math.min(1, payload.level)));
        }
      } else if (ev.event === 'voice_typing_state_changed') {
        const payload = ev.payload as VoiceTypingStatePayload;
        if (payload.mode === 'system') {
          setHudVisible(true);
          setAutoWord(null);
          dictationActiveRef.current = payload.active;
          setState(payload);
          setBusyAction(false);

          if (payload.active && payload.text === null) {
            // Fresh dictation session started — reset timer, preview & radial selection to Center (raw)
            setLiveText('');
            setElapsedSec(0);
            setAudioLevel(0);
            setRadialSelectedId(null);
            setRadialSessionKey((k) => k + 1);
            refreshMetadata();
          } else if (payload.active && typeof payload.text === 'string') {
            setLiveText(payload.text);
          } else if (!payload.active) {
            setAudioLevel(0);
            if (payload.status === 'Abgebrochen') {
              setLiveText('');
            } else if (typeof payload.text === 'string' && payload.text.trim().length > 0) {
              setLiveText(payload.text);
            }
            // Note: while processing ("Transkribiert & bereinigt…"), payload.text is null,
            // so we intentionally keep the latest liveText and radial highlight visible with zero flicker.
          }
        }
      } else if (ev.event === 'dictation_word_auto_added') {
        // A running dictation always wins over the toast.
        if (!dictationActiveRef.current) {
          syncThemeFromStorage();
          setAutoWord(ev.payload as DictationWordAutoAddedPayload);
          setHudVisible(true);
        }
      } else if (ev.event === 'daemon_telemetry_updated') {
        const tel = ev.payload as {
          voice_typing_shortcut?: string;
          voice_typing_trigger_mode?: string;
        };
        if (tel?.voice_typing_shortcut) {
          setShortcutLabel(tel.voice_typing_shortcut);
        }
        if (
          tel?.voice_typing_trigger_mode === 'hold' ||
          tel?.voice_typing_trigger_mode === 'toggle'
        ) {
          setTriggerMode(tel.voice_typing_trigger_mode);
        }
      }
    });

    return () => {
      unsubHidden();
      unsub();
      window.removeEventListener('storage', onStorage);
      document.documentElement.classList.remove('hud-window');
      document.body.classList.remove('hud-window');
    };
  }, []);

  // Tick live recording timer only while the HUD is visibly recording
  useEffect(() => {
    if (!hudVisible || !state.active) return;
    const id = window.setInterval(() => {
      setElapsedSec((prev) => prev + 1);
    }, 1000);
    return () => window.clearInterval(id);
  }, [hudVisible, state.active]);

  // Keep live caption box smoothly scrolled to the newest dictated words
  useEffect(() => {
    if (captionRef.current) {
      captionRef.current.scrollTop = captionRef.current.scrollHeight;
    }
  }, [liveText]);

  const handleSelectPolish = (choice: string) => {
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

  const handleSelectRadialTemplate = useCallback(
    (templateId: string | null, meta?: RadialSelectMeta) => {
      setRadialSelectedId(templateId);
      const payload: {
        templateId: string | null;
        page?: number;
        source?: 'pointer' | 'click' | 'wheel';
      } = { templateId };
      if (meta?.source === 'wheel') payload.source = 'wheel';
      if (typeof meta?.page === 'number' && meta.page > 0) payload.page = meta.page;
      void callRpc('set_dictation_session_template', payload).catch(() => {});
    },
    [],
  );

  const handleRadialPageChange = useCallback((page: number) => {
    void callRpc('set_dictation_session_template', {
      templateId: null,
      page,
      pageOnly: true,
    }).catch(() => {});
  }, []);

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

  const handleUndoAutoWord = useCallback(async () => {
    if (!autoWord) return;
    setAutoWord(null);
    if (isTauriRuntime()) setHudVisible(false);
    try {
      await callRpc('undo_auto_added_vocabulary', {
        entryId: autoWord.entry_id,
        term: autoWord.term,
        addedMisspellingOnly: autoWord.added_misspelling_only ?? null,
      });
    } catch {
      // Keep the undo reachable if it did not go through.
      if (!dictationActiveRef.current) {
        setAutoWord(autoWord);
        setHudVisible(true);
      }
    }
  }, [autoWord]);

  // Keyboard shortcuts when the HUD window is visibly active
  useEffect(() => {
    if (!hudVisible || !state.active) return;
    const onKeyDown = (e: KeyboardEvent) => {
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
  }, [hudVisible, state.active, handleCancel, handleInsert]);

  if (!hudVisible) {
    return null;
  }

  if (autoWord) {
    const replacedFrom = autoWord.replaced_from?.trim();
    return (
      <div className="dictation-hud-root is-minimal" id="global-dictation-hud">
        <div
          key={`${autoWord.entry_id}:${autoWord.term}:${replacedFrom ?? ''}`}
          id="hud-auto-word-toast"
          className="dictation-hud-pill-minimal done hud-learn-pill"
          role="status"
          aria-live="polite"
        >
          <svg className="hud-learn-mark" viewBox="0 0 20 20" aria-hidden="true">
            <circle className="hud-learn-ring" cx="10" cy="10" r="8" pathLength={1} />
            <path className="hud-learn-check" d="M6.2 10.4l2.6 2.6 5-5.6" pathLength={1} />
          </svg>
          <span
            className="dictation-hud-minimal-label hud-auto-word-label"
            title={`„${autoWord.term}“ gelernt`}
          >
            <span className="hud-learn-words">
              {replacedFrom && (
                <span className="hud-learn-old" aria-hidden="true">
                  {replacedFrom}
                </span>
              )}
              <strong className={replacedFrom ? 'hud-learn-new swaps' : 'hud-learn-new'}>
                {autoWord.term}
              </strong>
            </span>{' '}
            <span className="hud-learn-tag">gelernt</span>
          </span>
          <button
            type="button"
            id="hud-undo-auto-word-btn"
            className="dictation-hud-btn-ghost"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => void handleUndoAutoWord()}
          >
            Rückgängig
          </button>
        </div>
      </div>
    );
  }

  const voiceEdit = parseVoiceEditStatus(state);
  const dictationError = parseDictationError(state);
  const isProcessing =
    voiceEdit?.phase === 'working' || (!state.active && state.status.includes('Transkribiert'));
  const isCancelled = !state.active && state.status === 'Abgebrochen';
  const isError =
    !state.active &&
    !isProcessing &&
    !isCancelled &&
    (voiceEdit?.phase === 'unchanged' || dictationError !== null);
  const isDone = !state.active && !isProcessing && !isCancelled && !isError;
  const withScreenContext = Boolean(state.with_screen_context);

  const cardStateClass = state.active
    ? 'recording'
    : isProcessing
      ? 'processing'
      : isCancelled
        ? 'cancelled'
        : isError
          ? 'error'
          : 'done';

  if (hudDetail === 'radial') {
    return (
      <div className="dictation-hud-root is-radial" id="global-dictation-hud">
        <RadialDictationHud
          state={state}
          templates={templates}
          selectedTemplateId={radialSelectedId}
          triggerMode={triggerMode}
          audioLevel={audioLevel}
          busyAction={busyAction}
          sessionKey={radialSessionKey}
          onSelectTemplate={handleSelectRadialTemplate}
          onPageChange={handleRadialPageChange}
          onInsert={() => void handleInsert()}
          onCancel={() => void handleCancel()}
        />
      </div>
    );
  }

  const minimalStatusLabel = state.active
    ? withScreenContext
      ? 'Kontext-Diktat'
      : 'Diktat läuft'
    : voiceEdit
      ? voiceEdit.label
      : isProcessing
        ? 'Verarbeite…'
        : isCancelled
          ? 'Abgebrochen'
          : isError
            ? dictationError?.label
            : state.status.toLowerCase().includes('eingefügt')
              ? 'Eingefügt'
              : 'Fertig';

  const minimalBarWeights = [0.55, 1.0, 0.78, 0.48];
  const minimalLiveAudio = audioLevel > 0.015;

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
              {withScreenContext && (
                <ScanEye size={13} className="dictation-radial-context-icon" aria-label="Screen-Kontext aktiv" />
              )}
              <span
                className={`dictation-hud-wave ${minimalLiveAudio ? 'is-live-audio' : ''}`}
                aria-hidden="true"
              >
                {minimalBarWeights.map((weight, idx) => {
                  const boosted = Math.pow(Math.min(1, audioLevel * 1.45), 0.72);
                  const px = Math.round(4 + boosted * weight * 12);
                  return (
                    <span
                      key={idx}
                      className="dictation-hud-wave-bar"
                      style={minimalLiveAudio ? { height: `${px}px` } : undefined}
                    />
                  );
                })}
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
          {state.active && (
            <button
              type="button"
              id="hud-minimal-cancel-btn"
              className="dictation-hud-minimal-cancel-btn"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => void handleCancel()}
              disabled={busyAction}
              title="Diktat abbrechen (Esc)"
              aria-label="Diktat abbrechen"
            >
              <X size={11} />
            </button>
          )}
        </div>
      </div>
    );
  }

  const headerTitle = state.active
    ? `${withScreenContext ? 'Kontext-Diktat' : 'Diktat'} · ${state.target_app || 'Aktive App'}`
    : state.status;

  const displayPlaceholder = isCancelled
    ? 'Diktat abgebrochen — nichts eingefügt.'
    : isError || voiceEdit
      ? state.status
      : isProcessing
        ? withScreenContext
          ? 'Verarbeite mit Bildschirmkontext (OCR & Vision)…'
          : 'Bereinige Text & wende Fachwörterbuch an…'
        : triggerMode === 'hold'
          ? 'Sprich jetzt — Taste loslassen zum Einfügen…'
          : 'Sprich jetzt — Live-Vorschau erscheint sofort…';

  const activeChoice: string = polishMode === 'off' ? 'off' : polishStyle;
  const polishOptions: Array<{ id: string; label: string; title: string }> = [
    { id: 'off', label: 'Aus', title: 'Rohtext ohne KI-Feinschliff einfügen' },
    ...templates.map((tpl) => ({
      id: tpl.id,
      label: tpl.name,
      title: tpl.prompt,
    })),
  ];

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

            {withScreenContext && (
              <span
                className="dictation-hud-engine dictation-hud-context-chip"
                id="hud-dictation-context-chip"
                title="Bildschirmkontext (OCR + Vision) aktiv"
              >
                <ScanEye size={10} />
                Screen
              </span>
            )}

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

