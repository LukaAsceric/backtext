import React, { useCallback, useEffect, useState } from 'react';
import { MessageSquare, Play, Plus, Trash2 } from 'lucide-react';
import type { Language, Recipe, RecipeScheduleView } from '../types';
import { callRpc } from '../lib/ipc';

/** 1 = Monday … 7 = Sunday. */
const WEEKDAYS = {
  de: ['Mo', 'Di', 'Mi', 'Do', 'Fr', 'Sa', 'So'],
  en: ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'],
};

function formatNextRun(iso: string, lang: Language): string {
  // One call for weekday and time: German then reads "Mo., 08:00".
  return new Date(iso).toLocaleString(lang === 'de' ? 'de-DE' : 'en-GB', {
    weekday: 'short',
    hour: '2-digit',
    minute: '2-digit',
  });
}

interface RecipeScheduleSectionProps {
  lang: Language;
  recipe: Recipe;
  /** Changes whenever a scheduled run starts, ends or fails. */
  refreshNonce: number;
  onOpenThread: (threadId: string) => void;
}

export const RecipeScheduleSection: React.FC<RecipeScheduleSectionProps> = ({
  lang,
  recipe,
  refreshNonce,
  onOpenThread,
}) => {
  const de = lang === 'de';
  const schedulable = recipe.scope !== 'single_meeting';
  const [schedules, setSchedules] = useState<RecipeScheduleView[]>([]);
  const [startingId, setStartingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const showError = (err: unknown) => setError(err instanceof Error ? err.message : String(err));

  const reload = useCallback(async () => {
    try {
      setSchedules(await callRpc('list_recipe_schedules'));
    } catch (err) {
      showError(err);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [schedulable, reload, refreshNonce]);

  const apply = async (request: () => Promise<RecipeScheduleView[]>) => {
    setError(null);
    try {
      setSchedules(await request());
    } catch (err) {
      await reload();
      showError(err);
    }
  };

  const save = (current: RecipeScheduleView, patch: Partial<RecipeScheduleView>) => {
    const next = { ...current, ...patch };
    // Shown right away, so that a second click builds on the first one.
    setSchedules((list) => list.map((s) => (s.id === next.id ? next : s)));
    const { id, recipe_id, time, weekdays, enabled } = next;
    void apply(() =>
      callRpc('save_recipe_schedule', {
        schedule: { id, recipe_id, time, weekdays, enabled },
      }),
    );
  };

  const runNow = async (id: string) => {
    setError(null);
    setStartingId(id);
    try {
      await callRpc('run_recipe_schedule_now', { id });
      await reload();
    } catch (err) {
      await reload();
      showError(err);
    } finally {
      setStartingId(null);
    }
  };

  return (
    <div className="recipe-schedule" id="recipe-schedule-section">
      <div className="section-heading">
        <span>{de ? 'Zeitplan' : 'Schedule'}</span>
        {schedulable && (
          <button
            type="button"
            id="add-recipe-schedule-btn"
            className="mini-btn recipe-schedule-btn"
            onClick={() =>
              void apply(() =>
                callRpc('save_recipe_schedule', {
                  schedule: {
                    recipe_id: recipe.id,
                    time: '08:00',
                    weekdays: [1, 2, 3, 4, 5],
                    enabled: true,
                  },
                }),
              )
            }
          >
            <Plus size={12} />
            {de ? 'Zeit hinzufügen' : 'Add time'}
          </button>
        )}
      </div>

      <p className="recipe-schedule-note">
        {!schedulable
          ? de
            ? 'Nur für Recipes über mehrere Meetings oder den Arbeitskontext.'
            : 'Only for recipes across several meetings or the work context.'
          : de
            ? 'Geplante Läufe nutzen das KI-Modell, das für den Chat gewählt ist.'
            : 'Scheduled runs use the AI model chosen for the chat.'}
      </p>

      {error && (
        <p className="recipe-schedule-error" role="alert">
          {error}
        </p>
      )}

      {schedules
        .filter((s) => s.recipe_id === recipe.id)
        .map((s) => {
          const domId = `recipe-schedule-${s.id}`;
          const deleteButton = (
            <button
              type="button"
              id={`${domId}-delete`}
              className="icon-ghost-btn recipe-schedule-delete"
              title={de ? 'Zeit löschen' : 'Delete time'}
              aria-label={de ? 'Zeit löschen' : 'Delete time'}
              onClick={() => void apply(() => callRpc('delete_recipe_schedule', { id: s.id }))}
            >
              <Trash2 size={12} />
            </button>
          );
          // Left over from before the recipe was limited to one meeting: only to be deleted.
          if (!schedulable) {
            return (
              <div key={s.id} id={domId} className="recipe-schedule-item">
                <div className="recipe-schedule-row">
                  <span>
                    {s.time} · {s.weekdays.map((d) => WEEKDAYS[lang][d - 1]).join(', ')} ·{' '}
                    {de ? 'Ausgeschaltet' : 'Off'}
                  </span>
                  {deleteButton}
                </div>
              </div>
            );
          }
          const running = s.last_status === 'running' || startingId === s.id;
          const lastThreadId = s.last_thread_id;
          return (
            <div key={s.id} id={domId} className="recipe-schedule-item">
              <div className="recipe-schedule-row">
                <input
                  key={s.time}
                  id={`${domId}-time`}
                  type="time"
                  className="input-field recipe-schedule-time"
                  aria-label={de ? 'Uhrzeit' : 'Time'}
                  defaultValue={s.time}
                  onBlur={(e) => {
                    const time = e.target.value;
                    if (!time) e.target.value = s.time;
                    else if (time !== s.time) save(s, { time });
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') e.currentTarget.blur();
                  }}
                />
                <div
                  className="recipe-schedule-days"
                  role="group"
                  aria-label={de ? 'Wochentage' : 'Weekdays'}
                >
                  {WEEKDAYS[lang].map((label, index) => {
                    const day = index + 1;
                    const on = s.weekdays.includes(day);
                    const last = on && s.weekdays.length === 1;
                    return (
                      <button
                        key={day}
                        type="button"
                        id={`${domId}-day-${day}`}
                        className={`mini-btn ${on ? 'active-choice' : ''}`}
                        aria-pressed={on}
                        aria-disabled={last}
                        onClick={() => {
                          if (last) return;
                          const weekdays = on
                            ? s.weekdays.filter((d) => d !== day)
                            : [...s.weekdays, day].sort((a, b) => a - b);
                          save(s, { weekdays });
                        }}
                      >
                        {label}
                      </button>
                    );
                  })}
                </div>
              </div>

              <label className="settings-toggle-row">
                <span>
                  {!s.enabled
                    ? de
                      ? 'Ausgeschaltet'
                      : 'Off'
                    : s.next_run_at
                      ? `${de ? 'Nächster Lauf' : 'Next run'}: ${formatNextRun(s.next_run_at, lang)}`
                      : de
                        ? 'Eingeschaltet'
                        : 'On'}
                </span>
                <input
                  id={`${domId}-enabled`}
                  type="checkbox"
                  checked={s.enabled}
                  onChange={(e) => save(s, { enabled: e.target.checked })}
                />
              </label>

              {s.last_status === 'error' && (
                <p className="recipe-schedule-error">
                  {de ? 'Letzter Lauf fehlgeschlagen' : 'Last run failed'}
                  {s.last_error ? `: ${s.last_error}` : ''}
                </p>
              )}

              <div className="recipe-schedule-row">
                <button
                  type="button"
                  id={`${domId}-run`}
                  className="mini-btn recipe-schedule-btn"
                  disabled={running}
                  onClick={() => void runNow(s.id)}
                >
                  <Play size={11} />
                  {running ? (de ? 'Läuft…' : 'Running…') : de ? 'Jetzt ausführen' : 'Run now'}
                </button>
                {lastThreadId && s.last_status !== 'running' && (
                  <button
                    type="button"
                    id={`${domId}-open`}
                    className="mini-btn recipe-schedule-btn"
                    onClick={() => onOpenThread(lastThreadId)}
                  >
                    <MessageSquare size={11} />
                    {s.last_status === 'error'
                      ? de
                        ? 'Chat öffnen'
                        : 'Open chat'
                      : de
                        ? 'Letztes Ergebnis öffnen'
                        : 'Open last result'}
                  </button>
                )}
                {deleteButton}
              </div>
            </div>
          );
        })}
    </div>
  );
};
