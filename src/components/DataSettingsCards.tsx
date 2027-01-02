import React, { useEffect, useState } from 'react';
import { Archive, Building2, History, RotateCcw, Trash2 } from 'lucide-react';
import type { Language, Meeting, Person, TrashItem, UserProfile } from '../types';
import { callRpc, createBackup, isTauriRuntime, restoreBackup } from '../lib/ipc';

const MIN_PASSWORD_CHARS = 8;
const RETENTION_CHOICES = [30, 90, 180, 365, 0];

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

export type RestoredLists = { meetings: Meeting[]; persons: Person[] };

export const TrashCard: React.FC<{
  lang: Language;
  onRestored?: (lists: RestoredLists) => void;
}> = ({ lang, onRestored }) => {
  const de = lang === 'de';
  const [items, setItems] = useState<TrashItem[] | null>(null);
  const [confirmEmpty, setConfirmEmpty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let gone = false;
    callRpc('list_trash').then(
      (list) => !gone && setItems(list),
      (err) => !gone && setError(errorText(err)),
    );
    return () => {
      gone = true;
    };
  }, []);

  const run = async (action: () => Promise<TrashItem[]>) => {
    setBusy(true);
    setError(null);
    try {
      setItems(await action());
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
      setConfirmEmpty(false);
    }
  };

  const daysLeft = (item: TrashItem) =>
    Math.max(1, Math.ceil((new Date(item.expires_at).getTime() - Date.now()) / 86_400_000));

  return (
    <section className="surface-sheet settings-card" id="trash-card">
      <h2 className="section-heading">
        <span className="data-card-title">
          <Trash2 size={15} />
          {de ? 'Papierkorb' : 'Trash'}
        </span>
        {items && items.length > 0 && !confirmEmpty && (
          <button
            type="button"
            id="empty-trash-btn"
            className="btn"
            disabled={busy}
            onClick={() => setConfirmEmpty(true)}
          >
            {de ? 'Leeren' : 'Empty'}
          </button>
        )}
      </h2>
      {confirmEmpty && items && (
        <div className="trash-confirm" role="alert">
          <span>
            {de
              ? `${items.length === 1 ? 'Einen Eintrag' : `${items.length} Einträge`} endgültig löschen?`
              : `Delete ${items.length} ${items.length === 1 ? 'item' : 'items'} for good?`}
          </span>
          <button
            type="button"
            id="empty-trash-confirm-btn"
            className="btn btn-primary"
            disabled={busy}
            onClick={() => void run(() => callRpc('empty_trash'))}
          >
            {de ? 'Endgültig löschen' : 'Delete for good'}
          </button>
          <button type="button" className="btn" onClick={() => setConfirmEmpty(false)}>
            {de ? 'Abbrechen' : 'Cancel'}
          </button>
        </div>
      )}
      {items && items.length > 0 ? (
        <ul className="trash-list">
          {items.map((item) => (
            <li key={item.id} className="trash-row">
              <span className="trash-row-text">
                <strong>{item.title}</strong>
                <span>
                  {item.kind === 'meeting' ? 'Meeting' : de ? 'Kontakt' : 'Contact'}
                  {' · '}
                  {de ? `noch ${daysLeft(item)} Tage` : `${daysLeft(item)} days left`}
                </span>
              </span>
              <button
                type="button"
                className="btn trash-restore-btn"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    const res = await callRpc('restore_trash_item', { id: item.id });
                    onRestored?.({ meetings: res.meetings, persons: res.persons });
                    return res.trash;
                  })
                }
              >
                <RotateCcw size={13} />
                {de ? 'Wiederherstellen' : 'Restore'}
              </button>
              <button
                type="button"
                className="btn trash-delete-btn"
                disabled={busy}
                title={de ? 'Endgültig löschen' : 'Delete for good'}
                aria-label={`${de ? 'Endgültig löschen' : 'Delete for good'}: ${item.title}`}
                onClick={() => void run(() => callRpc('delete_trash_item', { id: item.id }))}
              >
                <Trash2 size={13} />
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="data-card-hint">
          {de
            ? 'Leer. Gelöschte Meetings und Kontakte bleiben hier 30 Tage.'
            : 'Empty. Deleted meetings and contacts stay here for 30 days.'}
        </p>
      )}
      {error && (
        <p className="data-card-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
};

/** Only in the desktop app: a browser tab has no access to the database file. */
export const BackupCard: React.FC<{ lang: Language }> = ({ lang }) => {
  const de = lang === 'de';
  const [mode, setMode] = useState<'create' | 'restore' | null>(null);
  const [password, setPassword] = useState('');
  const [repeat, setRepeat] = useState('');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ error: boolean; text: string } | null>(null);
  if (!isTauriRuntime()) return null;

  const tooShort = Array.from(password).length < MIN_PASSWORD_CHARS;
  const mismatch = mode === 'create' && repeat !== '' && repeat !== password;
  const ready = mode === 'create' ? !tooShort && repeat === password : password !== '';

  const choose = (next: 'create' | 'restore' | null) => {
    setMode(next);
    setPassword('');
    setRepeat('');
    setMessage(null);
  };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!ready || busy) return;
    setBusy(true);
    setMessage(null);
    try {
      if (mode === 'create') {
        const path = await createBackup(password);
        if (path) {
          choose(null);
          setMessage({ error: false, text: `${de ? 'Gesichert unter' : 'Saved to'} ${path}` });
        }
      } else if (await restoreBackup(password)) {
        setMessage({ error: false, text: de ? 'backtext startet neu…' : 'backtext is restarting…' });
      }
    } catch (err) {
      setMessage({ error: true, text: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="surface-sheet settings-card" id="backup-card">
      <h2 className="section-heading">
        <span className="data-card-title">
          <Archive size={15} />
          Backup
        </span>
      </h2>
      <p className="data-card-hint">
        {de
          ? 'Eine verschlüsselte Datei mit Meetings, Transkripten, Kontakten und Kontext. API-Schlüssel und Tonaufnahmen sind nicht dabei.'
          : 'One encrypted file with meetings, transcripts, contacts and context. API keys and audio recordings are not included.'}
      </p>
      {mode === null ? (
        <div className="data-card-actions">
          <button type="button" id="backup-create-btn" className="btn" onClick={() => choose('create')}>
            {de ? 'Backup erstellen' : 'Create backup'}
          </button>
          <button type="button" id="backup-restore-btn" className="btn" onClick={() => choose('restore')}>
            {de ? 'Backup einspielen' : 'Restore backup'}
          </button>
        </div>
      ) : (
        <form className="backup-form" onSubmit={(e) => void submit(e)}>
          <label className="settings-field-label">
            <span>
              {mode === 'create'
                ? de
                  ? `Passwort (mindestens ${MIN_PASSWORD_CHARS} Zeichen)`
                  : `Password (at least ${MIN_PASSWORD_CHARS} characters)`
                : de
                  ? 'Passwort des Backups'
                  : 'Backup password'}
            </span>
            <input
              id="backup-password"
              type="password"
              className="input-field"
              autoComplete="new-password"
              autoFocus
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </label>
          {mode === 'create' && (
            <label className="settings-field-label">
              <span>{de ? 'Passwort wiederholen' : 'Repeat password'}</span>
              <input
                id="backup-password-repeat"
                type="password"
                className="input-field"
                autoComplete="new-password"
                aria-invalid={mismatch}
                value={repeat}
                onChange={(e) => setRepeat(e.target.value)}
              />
            </label>
          )}
          <p className="data-card-hint">
            {mode === 'create'
              ? de
                ? 'Ohne dieses Passwort lässt sich das Backup nicht öffnen.'
                : 'Without this password the backup cannot be opened.'
              : de
                ? 'Das Backup ersetzt alle aktuellen Daten, danach startet backtext neu.'
                : 'The backup replaces all current data, then backtext restarts.'}
          </p>
          <div className="data-card-actions">
            <button type="submit" id="backup-submit-btn" className="btn btn-primary" disabled={!ready || busy}>
              {mode === 'create'
                ? de
                  ? 'Speicherort wählen…'
                  : 'Choose location…'
                : de
                  ? 'Datei wählen…'
                  : 'Choose file…'}
            </button>
            <button type="button" className="btn" disabled={busy} onClick={() => choose(null)}>
              {de ? 'Abbrechen' : 'Cancel'}
            </button>
          </div>
        </form>
      )}
      {message && (
        <p
          className={message.error ? 'data-card-error' : 'data-card-hint'}
          role={message.error ? 'alert' : 'status'}
        >
          {message.text}
        </p>
      )}
    </section>
  );
};

export const RetentionCard: React.FC<{
  lang: Language;
  profile: UserProfile;
  onSaveProfile: (profile: UserProfile) => Promise<void>;
}> = ({ lang, profile, onSaveProfile }) => {
  const de = lang === 'de';
  const days = profile.retention_days ?? 90;
  const choices = RETENTION_CHOICES.includes(days) ? RETENTION_CHOICES : [days, ...RETENTION_CHOICES];
  const label = (d: number) => {
    if (d === 0) return de ? 'Nie löschen' : 'Never delete';
    if (d === 365) return de ? '1 Jahr' : '1 year';
    return de ? `${d} Tage` : `${d} days`;
  };
  return (
    <section className="surface-sheet settings-card" id="retention-card">
      <label className="settings-toggle-row">
        <span className="data-row-text">
          <strong>
            <History size={14} />
            {de ? 'Kontext aufbewahren' : 'Keep context for'}
          </strong>
          <span>
            {de
              ? 'Danach löscht backtext Bildschirm-Kontext, Zwischenablage, Diktate und das MCP-Protokoll. Meetings bleiben. Eine kürzere Frist gilt innerhalb weniger Stunden.'
              : 'After that, backtext deletes screen context, clipboard, dictations and the MCP log. Meetings stay. A shorter period takes effect within a few hours.'}
          </span>
        </span>
        <select
          id="retention-days-select"
          className="select-field retention-select"
          value={days}
          onChange={(e) => void onSaveProfile({ ...profile, retention_days: Number(e.target.value) })}
        >
          {choices.map((d) => (
            <option key={d} value={d}>
              {label(d)}
            </option>
          ))}
        </select>
      </label>
    </section>
  );
};

export const CompanyLogosCard: React.FC<{ lang: Language; onChanged?: () => void }> = ({
  lang,
  onChanged,
}) => {
  const de = lang === 'de';
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    callRpc('get_company_logos_enabled').then(
      (res) => !gone && setEnabled(res.enabled),
      (err) => !gone && setError(errorText(err)),
    );
    return () => {
      gone = true;
    };
  }, []);

  const change = async (next: boolean) => {
    setError(null);
    try {
      setEnabled((await callRpc('set_company_logos_enabled', { enabled: next })).enabled);
      onChanged?.();
    } catch (err) {
      setError(errorText(err));
    }
  };

  return (
    <section className="surface-sheet settings-card" id="company-logos-card">
      <label className="settings-toggle-row">
        <span className="data-row-text">
          <strong>
            <Building2 size={14} />
            {de ? 'Firmenlogos laden' : 'Load company logos'}
          </strong>
          <span>
            {de
              ? 'Holt das Logo direkt von der Website der Firma. Ausgeschaltet zeigt backtext Initialen und fragt nichts im Internet ab.'
              : "Fetches the logo directly from the company's website. When off, backtext shows initials and requests nothing online."}
          </span>
        </span>
        <input
          id="company-logos-toggle"
          type="checkbox"
          checked={enabled ?? false}
          disabled={enabled === null}
          onChange={(e) => void change(e.target.checked)}
        />
      </label>
      {error && (
        <p className="data-card-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
};
