import React, { useEffect, useRef, useState } from 'react';
import { Eye, EyeOff, Loader2, Plus, Sparkles, Square, Trash2 } from 'lucide-react';
import type { CheatSheet, CheatSheetEntry, CheatSheetOverlayState, Language } from '../types';
import { callRpc, subscribeBacktextEvents } from '../lib/ipc';
import { shareBlockText } from '../lib/liveAssist';

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));
const newId = () => `cs_${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

/** Questions the client may ask, with answers. Only checked entries appear during the meeting. */
export const CheatSheetTab: React.FC<{ lang: Language; meetingId: string }> = ({
  lang,
  meetingId,
}) => {
  const de = lang === 'de';
  const [sheet, setSheet] = useState<CheatSheet | null>(null);
  const [overlay, setOverlay] = useState<CheatSheetOverlayState | null>(null);
  const [generating, setGenerating] = useState(false);
  const [removed, setRemoved] = useState<{ entry: CheatSheetEntry; index: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Saves run one after the other, so that an older state can never win.
  const saving = useRef<Promise<unknown>>(Promise.resolve());

  useEffect(() => {
    let gone = false;
    callRpc('get_cheat_sheet', { meeting_id: meetingId }).then(
      (loaded) => !gone && setSheet(loaded),
      (err) => !gone && setError(errorText(err)),
    );
    callRpc('get_live_assist_state').then(
      (state) => !gone && setOverlay((o) => o ?? state.cheat_sheet),
      () => {},
    );
    const unsubscribe = subscribeBacktextEvents((ev) => {
      if (ev.event === 'cheat_sheet_overlay_updated') setOverlay(ev.payload as CheatSheetOverlayState);
    });
    return () => {
      gone = true;
      unsubscribe();
    };
  }, [meetingId]);

  if (!sheet) return error ? <p className="data-card-error">{error}</p> : null;

  const save = (entries: CheatSheetEntry[]) => {
    const next = { ...sheet, entries };
    setSheet(next);
    setError(null);
    saving.current = saving.current
      .then(() => callRpc('save_cheat_sheet', { sheet: next }))
      .catch((err) => setError(errorText(err)));
  };
  const edit = (id: string, patch: Partial<CheatSheetEntry>) =>
    setSheet({ ...sheet, entries: sheet.entries.map((e) => (e.id === id ? { ...e, ...patch } : e)) });
  const commit = () => save(sheet.entries);

  const generate = async () => {
    setGenerating(true);
    setError(null);
    try {
      await saving.current;
      setSheet(await callRpc('generate_cheat_sheet', { meeting_id: meetingId }));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setGenerating(false);
    }
  };

  const mine = overlay?.meeting_id === meetingId ? overlay : null;
  const open = Boolean(mine);
  const approved = sheet.entries.filter((e) => e.approved).length;

  return (
    <div className="cheat-sheet" id="cheat-sheet-tab">
      <div className="cheat-sheet-bar">
        <span className="cheat-sheet-hint">
          {sheet.entries.length === 0
            ? de
              ? 'Bereite Antworten auf Fragen vor, die Kunden stellen könnten.'
              : 'Prepare answers to questions your client may ask.'
            : de
              ? `${approved} von ${sheet.entries.length} geprüft. Nur geprüfte erscheinen im Termin.`
              : `${approved} of ${sheet.entries.length} checked. Only checked ones appear in the meeting.`}
        </span>
        <button
          type="button"
          id="cheat-sheet-generate-btn"
          className="btn"
          disabled={generating || sheet.entries.length >= 20}
          onClick={() => void generate()}
        >
          {generating ? <Loader2 size={13} className="spin-icon" /> : <Sparkles size={13} />}
          {generating
            ? de
              ? 'Schlägt vor…'
              : 'Suggesting…'
            : de
              ? 'Mit KI vorschlagen'
              : 'Suggest with AI'}
        </button>
        {generating && (
          <button
            type="button"
            className="btn"
            title={de ? 'Anhalten' : 'Stop'}
            aria-label={de ? 'Anhalten' : 'Stop'}
            onClick={() =>
              void callRpc('cancel_ai_run', { scope: 'cheat_sheet', targetId: meetingId })
            }
          >
            <Square size={11} fill="currentColor" />
          </button>
        )}
        {approved > 0 && (
          <button
            type="button"
            id="cheat-sheet-overlay-btn"
            className="btn"
            onClick={() => void callRpc('toggle_cheat_sheet_overlay', { meeting_id: meetingId })}
          >
            {open ? <EyeOff size={13} /> : <Eye size={13} />}
            {open ? (de ? 'Ausblenden' : 'Hide') : de ? 'Einblenden' : 'Show on screen'}
          </button>
        )}
      </div>

      {mine?.blocked && (
        <p className="cheat-sheet-note" role="status">
          {shareBlockText(mine.blocked, lang)}
        </p>
      )}
      {error && (
        <p className="data-card-error" role="alert">
          {error}
        </p>
      )}

      <ul className="cheat-sheet-list">
        {sheet.entries.map((entry, index) => (
          <li key={entry.id} className="cheat-sheet-entry">
            <div className="cheat-sheet-question">
              <input
                className="cheat-sheet-input question"
                aria-label={de ? 'Frage' : 'Question'}
                placeholder={de ? 'Frage der Kunden' : 'Client question'}
                value={entry.question}
                onChange={(e) => edit(entry.id, { question: e.target.value })}
                onBlur={commit}
              />
              <label className="cheat-sheet-check">
                <input
                  type="checkbox"
                  checked={entry.approved}
                  disabled={!entry.question.trim() || !entry.answer.trim()}
                  onChange={(e) =>
                    save(
                      sheet.entries.map((x) =>
                        x.id === entry.id ? { ...x, approved: e.target.checked } : x,
                      ),
                    )
                  }
                />
                {de ? 'Geprüft' : 'Checked'}
              </label>
              <button
                type="button"
                className="assist-icon-btn"
                title={de ? 'Löschen' : 'Delete'}
                aria-label={`${de ? 'Löschen' : 'Delete'}: ${entry.question}`}
                onClick={() => {
                  setRemoved({ entry, index });
                  save(sheet.entries.filter((x) => x.id !== entry.id));
                }}
              >
                <Trash2 size={13} />
              </button>
            </div>
            <textarea
              className="cheat-sheet-input"
              aria-label={de ? 'Antwort' : 'Answer'}
              placeholder={
                de ? 'Hier fehlt noch deine Antwort' : 'Add your answer here'
              }
              rows={2}
              value={entry.answer}
              onChange={(e) =>
                edit(entry.id, {
                  answer: e.target.value,
                  approved: entry.approved && e.target.value.trim() !== '',
                })
              }
              onBlur={commit}
            />
            <details>
              <summary>
                {de ? 'Stichpunkte und Suchwörter' : 'Key points and keywords'}
                {entry.source && (
                  <span className="cheat-sheet-source">
                    {de ? 'Quelle: ' : 'Source: '}
                    {entry.source}
                  </span>
                )}
              </summary>
              <textarea
                className="cheat-sheet-input"
                aria-label={de ? 'Stichpunkte' : 'Key points'}
                placeholder={de ? 'Ein Stichpunkt pro Zeile' : 'One point per line'}
                rows={3}
                value={entry.points.join('\n')}
                onChange={(e) => edit(entry.id, { points: e.target.value.split('\n') })}
                onBlur={commit}
              />
              <input
                className="cheat-sheet-input"
                aria-label={de ? 'Suchwörter' : 'Keywords'}
                placeholder={
                  de ? 'Andere Wörter für dieselbe Frage, mit Komma' : 'Other words, comma separated'
                }
                value={entry.keywords.join(',')}
                onChange={(e) => edit(entry.id, { keywords: e.target.value.split(',') })}
                onBlur={commit}
              />
            </details>
          </li>
        ))}
      </ul>

      <div className="cheat-sheet-foot">
        {sheet.entries.length < 20 && (
          <button
            type="button"
            id="cheat-sheet-add-btn"
            className="mini-btn"
            onClick={() =>
              setSheet({
                ...sheet,
                entries: [
                  ...sheet.entries,
                  {
                    id: newId(),
                    question: '',
                    answer: '',
                    points: [],
                    keywords: [],
                    source: '',
                    approved: false,
                  },
                ],
              })
            }
          >
            <Plus size={12} />
            {de ? 'Frage hinzufügen' : 'Add question'}
          </button>
        )}
        {removed && (
          <button
            type="button"
            id="cheat-sheet-undo-btn"
            className="mini-btn"
            onClick={() => {
              const entries = [...sheet.entries];
              entries.splice(removed.index, 0, removed.entry);
              setRemoved(null);
              save(entries);
            }}
          >
            {de ? 'Löschen rückgängig machen' : 'Undo delete'}
          </button>
        )}
      </div>
    </div>
  );
};
