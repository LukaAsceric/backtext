import React, { useEffect, useState } from 'react';
import { X } from 'lucide-react';
import type { Language } from '../types';
import { resolveDueDate, toIsoDay } from '../lib/dueDate';

export interface TaskFormValues {
  task: string;
  /** `YYYY-MM-DD` if the user picked a day, else the stored hint, else `null`. */
  dueHint: string | null;
  /** Blank means: the user on create, the stored owner on edit. */
  owner: string;
  projectTag: string | null;
}

interface TaskEditDialogProps {
  lang: Language;
  mode: 'create' | 'edit';
  /** Stored values of the task being edited; omitted on create. */
  initial?: TaskFormValues;
  /** Meeting start or creation time that relative hints count from. */
  anchor?: string | null;
  ownerPlaceholder?: string | null;
  /** Meeting action items take their project from the meeting. */
  showProject: boolean;
  onSave: (values: TaskFormValues) => Promise<void>;
  onClose: () => void;
}

export const TaskEditDialog: React.FC<TaskEditDialogProps> = ({
  lang,
  mode,
  initial,
  anchor,
  ownerPlaceholder,
  showProject,
  onSave,
  onClose,
}) => {
  const originalHint = initial?.dueHint ?? null;
  const [resolved] = useState(() => resolveDueDate(originalHint, new Date(), anchor));
  const [task, setTask] = useState(initial?.task ?? '');
  const [day, setDay] = useState(resolved ? toIsoDay(resolved.date) : '');
  const [dayTouched, setDayTouched] = useState(false);
  const [hintRemoved, setHintRemoved] = useState(false);
  const [owner, setOwner] = useState(initial?.owner ?? '');
  const [projectTag, setProjectTag] = useState(initial?.projectTag ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  /** A hint that names no day ("Nächster Sync") can only be shown, kept or removed. */
  const textHint = originalHint && !resolved && !hintRemoved && !day ? originalHint : null;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || saving) return;
      e.preventDefault();
      onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [saving, onClose]);

  const canSave = Boolean(task.trim()) && !saving;

  const submit = async () => {
    if (!canSave) return;
    setSaving(true);
    setError(null);
    try {
      await onSave({
        task: task.trim(),
        // An untouched date keeps the stored hint: "Mittwoch" stays relative
        dueHint: dayTouched ? day || textHint : originalHint,
        owner: owner.trim(),
        projectTag: projectTag.trim() || null,
      });
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSaving(false);
    }
  };

  const title =
    mode === 'create'
      ? lang === 'de'
        ? 'Neue Aufgabe'
        : 'New task'
      : lang === 'de'
        ? 'Aufgabe bearbeiten'
        : 'Edit task';

  return (
    <div
      className="hover-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={title}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !saving) onClose();
      }}
    >
      <form
        id="task-edit-dialog"
        className="template-modal-card task-edit-card"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <div className="section-heading">
          <span>{title}</span>
          <button
            type="button"
            className="mini-btn"
            disabled={saving}
            onClick={onClose}
            aria-label={lang === 'de' ? 'Schließen' : 'Close'}
          >
            <X size={13} />
          </button>
        </div>

        <label className="task-edit-field">
          <span>{lang === 'de' ? 'Aufgabe' : 'Task'}</span>
          <textarea
            id="task-edit-text"
            className="textarea-field"
            rows={3}
            maxLength={500}
            autoFocus
            value={task}
            onChange={(e) => setTask(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                void submit();
              }
            }}
          />
        </label>

        <div className="task-edit-field">
          <label htmlFor="task-edit-due">{lang === 'de' ? 'Fällig am' : 'Due date'}</label>
          <input
            type="date"
            id="task-edit-due"
            className="input-field"
            value={day}
            onChange={(e) => {
              setDay(e.target.value);
              setDayTouched(true);
            }}
          />
          {(day || textHint) && (
            <div className="task-edit-due-note">
              {textHint && <span className="pill pill-ochre">{textHint}</span>}
              <button
                type="button"
                id="task-edit-due-remove"
                className="mini-btn"
                onClick={() => {
                  setDay('');
                  setDayTouched(true);
                  setHintRemoved(true);
                }}
              >
                {lang === 'de' ? 'Frist entfernen' : 'Remove due date'}
              </button>
            </div>
          )}
        </div>

        <label className="task-edit-field">
          <span>{lang === 'de' ? 'Verantwortlich' : 'Owner'}</span>
          <input
            id="task-edit-owner"
            className="input-field"
            value={owner}
            placeholder={ownerPlaceholder ?? undefined}
            onChange={(e) => setOwner(e.target.value)}
          />
        </label>

        {showProject && (
          <label className="task-edit-field">
            <span>{lang === 'de' ? 'Projekt' : 'Project'}</span>
            <input
              id="task-edit-project"
              className="input-field"
              value={projectTag}
              onChange={(e) => setProjectTag(e.target.value)}
            />
          </label>
        )}

        {error && (
          <div className="task-edit-error" role="alert">
            {error}
          </div>
        )}

        <div className="task-edit-actions">
          <button type="button" className="btn" disabled={saving} onClick={onClose}>
            {lang === 'de' ? 'Abbrechen' : 'Cancel'}
          </button>
          <button type="submit" id="task-edit-save" className="btn btn-primary" disabled={!canSave}>
            {lang === 'de' ? 'Speichern' : 'Save'}
          </button>
        </div>
      </form>
    </div>
  );
};
