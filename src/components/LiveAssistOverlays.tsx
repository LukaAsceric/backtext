import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { BadgeCheck, ListChecks, Loader2, RotateCcw, X } from 'lucide-react';
import type {
  CheatSheetEntry,
  CheatSheetOverlayState,
  Language,
  LiveAssistState,
} from '../types';
import { callRpc, setOverlayHeight, subscribeBacktextEvents } from '../lib/ipc';
import { parseAnswer, type AnswerLine } from '../lib/liveAssist';

type Snapshot = {
  answer: LiveAssistState | null;
  sheet: CheatSheetOverlayState | null;
  lang: Language;
};

function syncTheme(): void {
  const dark = localStorage.getItem('backtext-theme') === 'dark';
  document.documentElement.setAttribute('data-theme', dark ? 'dark' : 'light');
}

/** State for both overlay windows. They hold no timers, so a hidden window costs nothing. */
function useLiveAssist(): Snapshot {
  const [snap, setSnap] = useState<Snapshot>({ answer: null, sheet: null, lang: 'de' });
  useEffect(() => {
    let gone = false;
    const root = document.documentElement;
    root.classList.add('hud-window');
    document.body.classList.add('hud-window');
    syncTheme();
    const unsubscribe = subscribeBacktextEvents((ev) => {
      if (ev.event === 'live_assist_updated') {
        syncTheme();
        setSnap((s) => ({ ...s, answer: ev.payload as LiveAssistState }));
      } else if (ev.event === 'cheat_sheet_overlay_updated') {
        syncTheme();
        setSnap((s) => ({ ...s, sheet: ev.payload as CheatSheetOverlayState }));
      }
    });
    // The window may have been created after the first event. Newer events win over this answer.
    callRpc('get_live_assist_state').then(
      (state) =>
        !gone &&
        setSnap((s) => ({
          answer: s.answer ?? state.answer,
          sheet: s.sheet ?? state.cheat_sheet,
          lang: state.language,
        })),
      () => {},
    );
    return () => {
      gone = true;
      unsubscribe();
      root.classList.remove('hud-window');
      document.body.classList.remove('hud-window');
    };
  }, []);
  return snap;
}

const OverlayCard: React.FC<{
  id: string;
  title: React.ReactNode;
  closeLabel: string;
  onClose: () => void;
  children: React.ReactNode;
}> = ({ id, title, closeLabel, onClose, children }) => {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === 'undefined') return undefined;
    const fit = () => setOverlayHeight(Math.ceil(el.getBoundingClientRect().height));
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return (
    <div className="assist-window" ref={ref}>
      <section className="assist-card" id={id}>
        <header className="assist-head" data-tauri-drag-region>
          <span className="assist-title" data-tauri-drag-region>
            {title}
          </span>
          <button
            type="button"
            className="assist-icon-btn"
            title={closeLabel}
            aria-label={closeLabel}
            onClick={onClose}
          >
            <X size={14} />
          </button>
        </header>
        <div className="assist-body">{children}</div>
      </section>
    </div>
  );
};

const Origin: React.FC<{ line: AnswerLine; lang: Language }> = ({ line, lang }) => {
  const de = lang === 'de';
  if (!line.origin) return null;
  const text =
    line.origin === 'general'
      ? de
        ? 'Allgemeinwissen'
        : 'General knowledge'
      : line.origin === 'meeting'
        ? de
          ? 'Aus diesem Termin'
          : 'From this meeting'
        : line.label;
  return <span className={`assist-origin ${line.origin}`}>{text}</span>;
};

const EntryAnswer: React.FC<{ entry: CheatSheetEntry }> = ({ entry }) => (
  <>
    <p className="assist-answer">{entry.answer}</p>
    {entry.points.length > 0 && (
      <ul className="assist-points">
        {entry.points.map((point) => (
          <li key={point}>{point}</li>
        ))}
      </ul>
    )}
  </>
);

export const LiveAnswerOverlay: React.FC = () => {
  const { answer: state, lang } = useLiveAssist();
  if (!state?.visible) return null;
  const de = lang === 'de';
  const busy = state.phase === 'listening' || (state.phase === 'answering' && !state.text);
  const parsed = state.text
    ? parseAnswer(state.text, state.sources, state.phase === 'done')
    : null;
  const question = state.verified?.question ?? parsed?.question;
  const finished = ['done', 'no_question', 'error'].includes(state.phase);

  return (
    <OverlayCard
      id="live-answer-card"
      title={question || (de ? 'Antworthilfe' : 'Answer help')}
      closeLabel={de ? 'Schliessen (Esc)' : 'Close (Esc)'}
      onClose={() => void callRpc('close_live_assist')}
    >
      {busy && (
        <p className="assist-status" role="status">
          <Loader2 size={13} className="spin-icon" />
          {state.phase === 'listening'
            ? de
              ? 'Hört die letzte Frage…'
              : 'Catching the last question…'
            : de
              ? 'Sucht die Antwort…'
              : 'Finding the answer…'}
        </p>
      )}
      {state.verified && (
        <>
          <span className="assist-origin verified">
            <BadgeCheck size={12} />
            {de ? 'Von dir geprüft' : 'Checked by you'}
          </span>
          <EntryAnswer entry={state.verified} />
        </>
      )}
      {!state.verified && parsed && (
        <div aria-live="polite">
          {parsed.answer && (
            <p className="assist-answer">
              {parsed.answer.text} <Origin line={parsed.answer} lang={lang} />
            </p>
          )}
          {parsed.points.length > 0 && (
            <ul className="assist-points">
              {parsed.points.map((point, i) => (
                <li key={i}>
                  {point.text} <Origin line={point} lang={lang} />
                </li>
              ))}
            </ul>
          )}
          {parsed.followUp && (
            <p className="assist-follow-up">
              <strong>{de ? 'Rückfrage:' : 'Ask back:'}</strong> {parsed.followUp}
            </p>
          )}
        </div>
      )}
      {state.phase === 'no_question' && (
        <p className="assist-status">
          {de ? 'Keine offene Frage gehört.' : 'No open question heard.'}
        </p>
      )}
      {state.phase === 'error' && (
        <p className="assist-status error" role="alert">
          {state.error}
        </p>
      )}
      {finished && state.meeting_id && (
        <button
          type="button"
          id="live-answer-retry-btn"
          className="mini-btn assist-retry"
          onClick={() => void callRpc('start_live_assist', { force_ai: true })}
        >
          <RotateCcw size={11} />
          {de ? 'Neue Antwort' : 'New answer'}
        </button>
      )}
    </OverlayCard>
  );
};

export const CheatSheetOverlay: React.FC = () => {
  const { sheet, lang } = useLiveAssist();
  const [picked, setPicked] = useState<{ id: string | null; match: string | null } | null>(null);
  if (!sheet?.visible) return null;
  const de = lang === 'de';
  // A click counts until the conversation reaches another entry.
  const openId = picked && picked.match === sheet.matched_id ? picked.id : sheet.matched_id;

  return (
    <OverlayCard
      id="cheat-sheet-card"
      title={
        <>
          <ListChecks size={13} />
          {de ? 'Spickzettel' : 'Cheat sheet'}
        </>
      }
      closeLabel={de ? 'Schliessen' : 'Close'}
      onClose={() =>
        void callRpc('toggle_cheat_sheet_overlay', { meeting_id: sheet.meeting_id ?? undefined })
      }
    >
      {sheet.entries.length === 0 && (
        <p className="assist-status">
          {de
            ? 'Noch keine geprüften Antworten. Lege sie im Meeting unter „Spickzettel“ an.'
            : 'No checked answers yet. Add them in the meeting under “Cheat Sheet”.'}
        </p>
      )}
      <ul className="assist-sheet">
        {sheet.entries.map((entry) => {
          const open = entry.id === openId;
          return (
            <li key={entry.id} className={entry.id === sheet.matched_id ? 'matched' : ''}>
              <button
                type="button"
                aria-expanded={open}
                onClick={() => setPicked({ id: open ? null : entry.id, match: sheet.matched_id })}
              >
                {entry.question}
              </button>
              {open && <EntryAnswer entry={entry} />}
            </li>
          );
        })}
      </ul>
    </OverlayCard>
  );
};
