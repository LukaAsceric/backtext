import React, { useEffect, useState } from 'react';
import {
  Check,
  Cloud,
  Copy,
  KeyRound,
  RefreshCw,
  ShieldAlert,
  Trash2,
  Wifi,
} from 'lucide-react';
import { callRpc } from '../lib/ipc';
import type {
  CloudSyncCounts,
  CloudSyncSettings,
  CloudSyncStateResponse,
  CloudSyncTestResult,
  Language,
} from '../types';

interface CloudSyncSectionProps {
  lang: Language;
}

type CategoryKey =
  | 'include_meetings'
  | 'include_transcripts'
  | 'include_screenshare_ocr'
  | 'include_tasks'
  | 'include_persons'
  | 'include_profile'
  | 'include_recipes'
  | 'include_dictations'
  | 'include_context_snapshots'
  | 'include_clipboard';

interface CategoryOption {
  key: CategoryKey;
  labelDe: string;
  labelEn: string;
  dependsOnMeetings?: boolean;
  countOf: (c: CloudSyncCounts) => number;
}

const CATEGORY_OPTIONS: CategoryOption[] = [
  {
    key: 'include_meetings',
    labelDe: 'Meetings, Notizen & Zusammenfassungen',
    labelEn: 'Meetings, notes & summaries',
    countOf: (c) => c.meetings,
  },
  {
    key: 'include_transcripts',
    labelDe: 'Meeting-Volltranskripte',
    labelEn: 'Full meeting transcripts',
    dependsOnMeetings: true,
    countOf: (c) => c.transcript_segments,
  },
  {
    key: 'include_screenshare_ocr',
    labelDe: 'Screen-Share-OCR-Texte (ohne Bilder)',
    labelEn: 'Screen-share OCR text (no images)',
    dependsOnMeetings: true,
    countOf: (c) => c.screenshare_frames,
  },
  {
    key: 'include_tasks',
    labelDe: 'Kontext-Aufgaben (ohne verworfene)',
    labelEn: 'Context tasks (excluding dismissed)',
    countOf: (c) => c.context_tasks,
  },
  {
    key: 'include_persons',
    labelDe: 'Personen & offene Zusagen (ohne Voiceprints)',
    labelEn: 'People & open commitments (no voiceprints)',
    countOf: (c) => c.persons,
  },
  {
    key: 'include_profile',
    labelDe: 'Profil, Vokabular & gelernte Präferenzen',
    labelEn: 'Profile, vocabulary & learned preferences',
    countOf: (c) => c.vocabulary + c.learned_preferences,
  },
  {
    key: 'include_recipes',
    labelDe: 'Rezepte / Prompt-Vorlagen',
    labelEn: 'Recipes / prompt templates',
    countOf: (c) => c.recipes,
  },
  {
    key: 'include_dictations',
    labelDe: 'Diktat-Verlauf',
    labelEn: 'Dictation history',
    countOf: (c) => c.dictations,
  },
  {
    key: 'include_context_snapshots',
    labelDe: 'Desktop-Kontext & Arbeits-Episoden',
    labelEn: 'Desktop context & work episodes',
    countOf: (c) => c.context_snapshots + c.context_episodes,
  },
  {
    key: 'include_clipboard',
    labelDe: 'Gefilterte Zwischenablage',
    labelEn: 'Filtered clipboard snippets',
    countOf: (c) => c.clipboard_items,
  },
];

function formatBytes(bytes: number): string {
  if (bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function formatTimestamp(iso: string | null, lang: Language): string {
  if (!iso) return lang === 'de' ? 'Noch nie' : 'Never';
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  return dt.toLocaleString(lang === 'de' ? 'de-DE' : 'en-US', {
    dateStyle: 'short',
    timeStyle: 'short',
  });
}

function errorMessage(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === 'string') return err;
  return String(err);
}

export const CloudSyncSection: React.FC<CloudSyncSectionProps> = ({ lang }) => {
  const isDe = lang === 'de';
  const [state, setState] = useState<CloudSyncStateResponse | null>(null);
  const [draft, setDraft] = useState<CloudSyncSettings | null>(null);
  const [tokenInput, setTokenInput] = useState('');
  const [clearToken, setClearToken] = useState(false);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [purging, setPurging] = useState(false);
  const [confirmPurge, setConfirmPurge] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [noticeMsg, setNoticeMsg] = useState<string | null>(null);
  const [testResult, setTestResult] = useState<CloudSyncTestResult | null>(null);
  const [copiedHermes, setCopiedHermes] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setErrorMsg(null);
    callRpc('get_cloud_sync_state', {})
      .then((res) => {
        if (cancelled) return;
        setState(res);
        setDraft(res.settings);
      })
      .catch((err) => {
        if (cancelled) return;
        setErrorMsg(errorMessage(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const applyResponse = (res: CloudSyncStateResponse) => {
    setState(res);
    setDraft(res.settings);
    setTokenInput('');
    setClearToken(false);
  };

  const handleCategoryChange = (key: CategoryKey, checked: boolean) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const next: CloudSyncSettings = { ...prev, [key]: checked };
      if (key === 'include_meetings' && !checked) {
        next.include_transcripts = false;
        next.include_screenshare_ocr = false;
      }
      return next;
    });
  };

  const handleSave = async () => {
    if (!draft || saving) return;
    setSaving(true);
    setErrorMsg(null);
    setNoticeMsg(null);
    try {
      const trimmedToken = tokenInput.trim();
      const res = await callRpc('save_cloud_sync_settings', {
        settings: draft,
        syncToken: trimmedToken ? trimmedToken : undefined,
        clearSyncToken: clearToken && !trimmedToken ? true : undefined,
      });
      applyResponse(res);
      setNoticeMsg(
        isDe ? 'Remote-Sync-Einstellungen gespeichert.' : 'Remote sync settings saved.',
      );
    } catch (err) {
      setErrorMsg(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async () => {
    if (!draft || testing) return;
    setTesting(true);
    setErrorMsg(null);
    setTestResult(null);
    try {
      const trimmedToken = tokenInput.trim();
      const res = await callRpc('test_cloud_sync_connection', {
        serverUrl: draft.server_url.trim() || undefined,
        allowInsecureHttp: draft.allow_insecure_http,
        syncToken: trimmedToken ? trimmedToken : undefined,
      });
      setTestResult(res);
    } catch (err) {
      setErrorMsg(errorMessage(err));
    } finally {
      setTesting(false);
    }
  };

  const handleSyncNow = async () => {
    if (syncing) return;
    setSyncing(true);
    setErrorMsg(null);
    setNoticeMsg(null);
    try {
      const res = await callRpc('trigger_cloud_sync_now', { force: false });
      applyResponse(res.state);
      if (res.skipped || res.unchanged) {
        setNoticeMsg(
          isDe
            ? 'Keine Änderungen seit dem letzten Sync — Upload übersprungen.'
            : 'No changes since last sync — upload skipped.',
        );
      } else {
        setNoticeMsg(
          isDe
            ? `Snapshot synchronisiert (${formatBytes(res.compressed_bytes)} gzip, ${res.counts.meetings} Meetings, ${res.counts.context_tasks} Aufgaben).`
            : `Snapshot synced (${formatBytes(res.compressed_bytes)} gzip, ${res.counts.meetings} meetings, ${res.counts.context_tasks} tasks).`,
        );
      }
    } catch (err) {
      setErrorMsg(errorMessage(err));
    } finally {
      setSyncing(false);
    }
  };

  const handlePurgeRemote = async () => {
    if (purging) return;
    setPurging(true);
    setErrorMsg(null);
    setNoticeMsg(null);
    try {
      const res = await callRpc('purge_cloud_sync_remote', {});
      applyResponse(res);
      setConfirmPurge(false);
      setNoticeMsg(
        isDe
          ? 'Alle Daten auf dem Remote-Server wurden gelöscht und der automatische Sync wurde deaktiviert.'
          : 'All remote server data has been wiped and automatic sync was disabled.',
      );
    } catch (err) {
      setErrorMsg(errorMessage(err));
    } finally {
      setPurging(false);
    }
  };

  const copyHermesYaml = () => {
    if (!state) return;
    navigator.clipboard?.writeText(state.hermes_config_yaml).catch(() => {});
    setCopiedHermes(true);
    setTimeout(() => setCopiedHermes(false), 1600);
  };

  if (loading && !draft) {
    return (
      <section className="surface-sheet" id="cloud-sync-section">
        <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
          {isDe ? 'Lade Remote-Sync-Einstellungen…' : 'Loading remote sync settings…'}
        </div>
      </section>
    );
  }

  if (!draft || !state) {
    return (
      <section className="surface-sheet" id="cloud-sync-section">
        <div className="pill pill-terracotta">
          {errorMsg ?? (isDe ? 'Fehler beim Laden.' : 'Failed to load.')}
        </div>
      </section>
    );
  }

  const statusPill = (() => {
    switch (state.status.state) {
      case 'synced':
        return {
          cls: 'pill-sage',
          label: isDe ? 'Synchronisiert' : 'Synced',
        };
      case 'idle':
        return {
          cls: 'pill-ochre',
          label: isDe ? 'Bereit (wartet)' : 'Ready (idle)',
        };
      case 'error':
        return {
          cls: 'pill-terracotta',
          label: isDe ? 'Fehler' : 'Error',
        };
      default:
        return {
          cls: 'pill-neutral',
          label: isDe ? 'Deaktiviert' : 'Disabled',
        };
    }
  })();

  const busy = saving || testing || syncing || purging;
  const counts = state.preview_counts;
  const canPurge = Boolean(state.settings.server_url.trim()) && state.has_sync_token;

  return (
    <section
      className="surface-sheet"
      id="cloud-sync-section"
      style={{ display: 'flex', flexDirection: 'column', gap: 14 }}
    >
      <div className="section-heading">
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
          <Cloud size={15} />
          {isDe ? 'Remote-MCP-Sync (Stufe 1 · Self-Hosted)' : 'Remote MCP Sync (Stage 1 · Self-Hosted)'}
        </span>
        <span className={`pill ${statusPill.cls}`} id="cloud-sync-status-pill">
          {statusPill.label}
        </span>
      </div>

      <p className="settings-section-hint">
        {isDe
          ? 'Spiegelt per Opt-In eine vorgefilterte Auswahl deiner lokalen Daten auf deinen eigenen backtext-sync-server, damit Remote-Agenten (z. B. Hermes Agent) auch dann per MCP darauf zugreifen können, wenn dein Mac offline ist.'
          : 'Optionally pushes a pre-filtered subset of your local data to your own backtext-sync-server so remote agents (e.g. Hermes Agent) can query MCP even while your Mac is offline.'}
      </p>

      <div
        className="settings-inline-callout"
        style={{ display: 'flex', alignItems: 'flex-start', gap: 8, fontSize: 12.2 }}
      >
        <ShieldAlert size={15} style={{ flexShrink: 0, marginTop: 1 }} />
        <span>
          {isDe
            ? 'Transparenz-Hinweis: Der Server verschlüsselt die Replik lokal mit eigenem SQLCipher-Key, benötigt für FTS5-Suche & MCP aber Zugriff auf die ausgewählte Teilmenge (kein Zero-Knowledge-E2EE). Niemals übertragen: master.key, secrets.vault.enc, API-Keys, Voiceprints, Screenshots/Bilder, Chats und Privacy-Regeln. In Stufe 1 ist die Replik rein lesend (remember_agent_writeback deaktiviert).'
            : 'Privacy note: The server encrypts its replica at rest with a separate SQLCipher key, but must read the selected subset to serve FTS5 search and MCP (not zero-knowledge E2EE). Never synced: master.key, secrets.vault.enc, API keys, voiceprints, screenshots/images, chats, and privacy rules. Stage 1 replicas are read-only (remember_agent_writeback disabled).'}
        </span>
      </div>

      {/* Status summary */}
      <div
        style={{
          display: 'flex',
          flexWrap: 'wrap',
          gap: 10,
          alignItems: 'center',
          fontSize: 12.2,
          color: 'var(--text-secondary)',
        }}
      >
        <span>
          <strong>{isDe ? 'Letzter Sync:' : 'Last sync:'}</strong>{' '}
          {formatTimestamp(state.status.last_synced_at, lang)}
        </span>
        {state.status.last_payload_bytes > 0 && (
          <span>
            · <strong>{isDe ? 'Größe:' : 'Size:'}</strong>{' '}
            {formatBytes(state.status.last_payload_bytes)}
          </span>
        )}
        <span>
          · <strong>{isDe ? 'Aktuelle Vorschau:' : 'Current preview:'}</strong>{' '}
          {counts.meetings} {isDe ? 'Meetings' : 'meetings'}, {counts.context_tasks}{' '}
          {isDe ? 'Aufgaben' : 'tasks'}, {counts.persons} {isDe ? 'Personen' : 'people'}
        </span>
      </div>

      {state.status.last_error && (
        <div
          id="cloud-sync-last-error"
          style={{
            fontSize: 12.2,
            color: 'var(--terracotta)',
            background: 'var(--bg-subtle, rgba(180, 90, 60, 0.08))',
            border: '1px solid var(--border-subtle)',
            borderRadius: 8,
            padding: '8px 10px',
          }}
        >
          <strong>{isDe ? 'Letzter Fehler:' : 'Last error:'}</strong> {state.status.last_error}
        </div>
      )}

      {/* Master opt-in switch */}
      <label className="settings-toggle-row">
        <span style={{ fontSize: 13, fontWeight: 500 }}>
          {isDe
            ? 'Automatischen Remote-Sync aktivieren (Opt-In)'
            : 'Enable automatic remote sync (opt-in)'}
        </span>
        <input
          id="cloud-sync-enabled"
          type="checkbox"
          checked={draft.enabled}
          onChange={(e) => setDraft({ ...draft, enabled: e.target.checked })}
        />
      </label>

      {/* Server configuration */}
      <div className="settings-field-grid">
        <label className="settings-field-label">
          <span>{isDe ? 'Server-Basis-URL' : 'Server base URL'}</span>
          <input
            id="cloud-sync-server-url"
            type="url"
            className="input-field"
            placeholder="https://sync.example.com"
            value={draft.server_url}
            onChange={(e) => setDraft({ ...draft, server_url: e.target.value })}
          />
        </label>

        <label className="settings-field-label">
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
            <KeyRound size={12} />
            {isDe ? 'SYNC-Token (BACKTEXT_SYNC_TOKEN)' : 'SYNC token (BACKTEXT_SYNC_TOKEN)'}
            {state.has_sync_token && !clearToken && (
              <span className="pill pill-sage" style={{ fontSize: 10.5, padding: '1px 6px' }}>
                {isDe ? 'Gespeichert' : 'Saved'}
              </span>
            )}
          </span>
          <div style={{ display: 'flex', gap: 6 }}>
            <input
              id="cloud-sync-token"
              type="password"
              className="input-field"
              autoComplete="new-password"
              placeholder={
                state.has_sync_token && !clearToken
                  ? isDe
                    ? 'Leer lassen zum Behalten (oder neues Token einfügen)'
                    : 'Leave blank to keep (or paste new token)'
                  : isDe
                    ? 'Nur SYNC-Token (min. 24 Zeichen, nicht MCP-Token)'
                    : 'SYNC token only (min. 24 chars, not MCP token)'
              }
              value={tokenInput}
              onChange={(e) => {
                setTokenInput(e.target.value);
                if (clearToken && e.target.value.trim()) setClearToken(false);
              }}
            />
            {state.has_sync_token && (
              <button
                type="button"
                className="mini-btn"
                onClick={() => {
                  setClearToken((prev) => !prev);
                  setTokenInput('');
                }}
              >
                {clearToken
                  ? isDe
                    ? 'Behalten'
                    : 'Keep'
                  : isDe
                    ? 'Entfernen'
                    : 'Clear'}
              </button>
            )}
          </div>
        </label>

        <label className="settings-field-label">
          <span>{isDe ? 'Gerätename' : 'Device name'}</span>
          <input
            id="cloud-sync-device-name"
            type="text"
            className="input-field"
            maxLength={80}
            value={draft.device_name}
            onChange={(e) => setDraft({ ...draft, device_name: e.target.value })}
          />
        </label>

        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
          <label className="settings-field-label">
            <span>{isDe ? 'Intervall (Sek.)' : 'Interval (sec)'}</span>
            <input
              id="cloud-sync-interval"
              type="number"
              className="input-field"
              min={15}
              max={3600}
              value={draft.sync_interval_secs}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  sync_interval_secs: Number.parseInt(e.target.value || '60', 10) || 60,
                })
              }
            />
          </label>
          <label className="settings-field-label">
            <span>{isDe ? 'Historie (Tage, 0 = alle)' : 'History (days, 0 = all)'}</span>
            <input
              id="cloud-sync-history-days"
              type="number"
              className="input-field"
              min={0}
              max={3650}
              value={draft.max_history_days}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  max_history_days: Number.parseInt(e.target.value || '0', 10) || 0,
                })
              }
            />
          </label>
        </div>
      </div>

      <label className="settings-toggle-row">
        <span style={{ fontSize: 12.5 }}>
          {isDe
            ? 'Unsicheres HTTP für nicht-lokale Server erlauben (nur für privates LAN/VPN)'
            : 'Allow insecure HTTP for non-loopback hosts (private LAN/VPN only)'}
        </span>
        <input
          id="cloud-sync-allow-http"
          type="checkbox"
          checked={draft.allow_insecure_http}
          onChange={(e) => setDraft({ ...draft, allow_insecure_http: e.target.checked })}
        />
      </label>

      {/* Granular category toggles */}
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
        <strong style={{ fontSize: 12.8 }}>
          {isDe ? 'Synchronisierte Datenkategorien' : 'Synced data categories'}
        </strong>
        {CATEGORY_OPTIONS.map((opt) => {
          const disabled = Boolean(opt.dependsOnMeetings && !draft.include_meetings);
          const count = opt.countOf(counts);
          return (
            <label
              key={opt.key}
              className="settings-toggle-row"
              style={disabled ? { opacity: 0.55 } : undefined}
            >
              <span style={{ fontSize: 12.8, display: 'inline-flex', alignItems: 'center', gap: 8 }}>
                {isDe ? opt.labelDe : opt.labelEn}
                <span className="mono-ts" style={{ fontSize: 11, color: 'var(--text-secondary)' }}>
                  {count}
                </span>
              </span>
              <input
                id={`cloud-sync-cat-${opt.key}`}
                type="checkbox"
                checked={disabled ? false : Boolean(draft[opt.key])}
                disabled={disabled}
                onChange={(e) => handleCategoryChange(opt.key, e.target.checked)}
              />
            </label>
          );
        })}
      </div>

      {/* Action buttons */}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
        <button
          type="button"
          id="cloud-sync-save-btn"
          className="btn-primary"
          disabled={busy}
          onClick={handleSave}
        >
          {saving
            ? isDe
              ? 'Speichere…'
              : 'Saving…'
            : isDe
              ? 'Speichern'
              : 'Save'}
        </button>
        <button
          type="button"
          id="cloud-sync-test-btn"
          className="mini-btn"
          disabled={busy}
          onClick={handleTest}
        >
          <Wifi size={12} />{' '}
          {testing
            ? isDe
              ? 'Teste…'
              : 'Testing…'
            : isDe
              ? 'Verbindung testen'
              : 'Test connection'}
        </button>
        <button
          type="button"
          id="cloud-sync-now-btn"
          className="mini-btn"
          disabled={busy || !canPurge}
          onClick={handleSyncNow}
          title={
            !canPurge
              ? isDe
                ? 'Bitte zuerst Server-URL und SYNC-Token speichern.'
                : 'Save server URL and SYNC token first.'
              : undefined
          }
        >
          <RefreshCw size={12} />{' '}
          {syncing
            ? isDe
              ? 'Synchronisiere…'
              : 'Syncing…'
            : isDe
              ? 'Jetzt synchronisieren'
              : 'Sync now'}
        </button>

        {!confirmPurge ? (
          <button
            type="button"
            id="cloud-sync-purge-btn"
            className="mini-btn"
            disabled={busy || !canPurge}
            style={{ marginLeft: 'auto', color: 'var(--terracotta)' }}
            onClick={() => setConfirmPurge(true)}
          >
            <Trash2 size={12} />{' '}
            {isDe ? 'Server-Daten löschen' : 'Wipe remote data'}
          </button>
        ) : (
          <div
            style={{
              marginLeft: 'auto',
              display: 'inline-flex',
              alignItems: 'center',
              gap: 6,
            }}
          >
            <span style={{ fontSize: 12, color: 'var(--terracotta)' }}>
              {isDe ? 'Wirklich alles löschen?' : 'Erase all remote data?'}
            </span>
            <button
              type="button"
              id="cloud-sync-purge-confirm-btn"
              className="mini-btn"
              disabled={busy}
              style={{ color: 'var(--terracotta)', fontWeight: 600 }}
              onClick={handlePurgeRemote}
            >
              {purging
                ? isDe
                  ? 'Lösche…'
                  : 'Wiping…'
                : isDe
                  ? 'Ja, löschen'
                  : 'Yes, wipe'}
            </button>
            <button
              type="button"
              id="cloud-sync-purge-cancel-btn"
              className="mini-btn"
              disabled={busy}
              onClick={() => setConfirmPurge(false)}
            >
              {isDe ? 'Abbrechen' : 'Cancel'}
            </button>
          </div>
        )}
      </div>

      {noticeMsg && (
        <div id="cloud-sync-notice" className="pill pill-sage" style={{ alignSelf: 'flex-start' }}>
          {noticeMsg}
        </div>
      )}
      {errorMsg && (
        <div
          id="cloud-sync-error"
          className="pill pill-terracotta"
          style={{ alignSelf: 'flex-start' }}
        >
          {errorMsg}
        </div>
      )}
      {testResult && (
        <div
          id="cloud-sync-test-result"
          className={`pill ${testResult.ok ? 'pill-sage' : 'pill-terracotta'}`}
          style={{ alignSelf: 'flex-start' }}
        >
          {testResult.message}
          {testResult.latency_ms > 0 ? ` (${testResult.latency_ms} ms)` : ''}
        </div>
      )}

      {/* Hermes Agent YAML snippet */}
      <div style={{ marginTop: 4 }}>
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            marginBottom: 5,
          }}
        >
          <strong style={{ fontSize: 12.5 }}>
            Hermes Agent (<code>~/.hermes/config.yaml</code>)
          </strong>
          <button
            type="button"
            id="cloud-sync-copy-hermes-btn"
            className="mini-btn"
            onClick={copyHermesYaml}
          >
            {copiedHermes ? <Check size={11} /> : <Copy size={11} />}{' '}
            {copiedHermes
              ? isDe
                ? 'Kopiert'
                : 'Copied'
              : isDe
                ? 'Kopieren'
                : 'Copy'}
          </button>
        </div>
        <pre className="code-block" id="cloud-sync-hermes-snippet">
          {state.hermes_config_yaml}
        </pre>
        <p className="settings-section-hint" style={{ marginTop: 5 }}>
          {isDe
            ? 'Hinterlege das separate BACKTEXT_MCP_TOKEN (nicht das SYNC-Token) in ~/.hermes/.env. Läuft Hermes auf demselben Host wie backtext-sync-server, reicht url: "http://127.0.0.1:8787/mcp".'
            : 'Store the separate BACKTEXT_MCP_TOKEN (not the SYNC token) in ~/.hermes/.env. If Hermes runs on the same host as backtext-sync-server, url: "http://127.0.0.1:8787/mcp" works directly.'}
        </p>
      </div>
    </section>
  );
};
