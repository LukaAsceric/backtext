import React, { useMemo, useState } from 'react';
import {
  Trash2,
  Eye,
  Clipboard,
  Layers,
  ShieldAlert,
  PlusCircle,
  RefreshCw,
  Activity,
  Settings as SettingsIcon,
  Copy,
  Check,
  AlertTriangle,
  Lock,
  Terminal,
} from 'lucide-react';
import type {
  CaptureStatus,
  ClipboardItem,
  ContextDiagnosticEntry,
  ContextEpisode,
  ContextSnapshot,
  DaemonTelemetry,
  Language,
  PermissionStatus,
  ScrubberPreview,
} from '../types';
import { t } from '../lib/i18n';

interface ContextTimelineViewProps {
  lang: Language;
  captureStatus: CaptureStatus;
  telemetry: DaemonTelemetry;
  permissions: PermissionStatus;
  episodes: ContextEpisode[];
  snapshots: ContextSnapshot[];
  clipboard: ClipboardItem[];
  diagnostics?: ContextDiagnosticEntry[];
  onRefresh: () => Promise<void>;
  onOpenSettings: () => void;
  onClearDiagnostics?: () => Promise<void>;
  onPurgeRecent: (minutes: number) => Promise<void>;
  onCaptureSample: (
    appName: string,
    windowTitle: string,
    browserUrl: string,
    visibleText: string,
    clipboardText: string,
  ) => Promise<unknown>;
  onPreviewScrubber: (
    appName: string,
    windowTitle: string,
    browserUrl: string,
    rawText: string,
  ) => Promise<ScrubberPreview>;
}

type DiagFilter = 'all' | 'accepted' | 'blocked' | 'filtered' | 'ocr' | 'clipboard';

function formatDiagTime(iso: string): string {
  try {
    const d = new Date(iso);
    return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  } catch {
    return iso;
  }
}

function formatOcrReason(reason: string | null, lang: Language): string | null {
  if (!reason) return null;
  const de: Record<string, string> = {
    skipped_privacy_blocked: 'OCR blockiert (Privacy Gate vor Screenshot)',
    ran_4s_sparse_ax: 'OCR ausgelöst (4 s, AX < 120 Zeichen)',
    ran_8s_sparse_ax: 'OCR ausgelöst (8 s, AX < 120 Zeichen)',
    ran_24s_periodic_sparse_ax: 'OCR ausgelöst (24 s-Intervall)',
    ran_60s_periodic_sparse_ax: 'OCR ausgelöst (60 s-Intervall)',
    ran_but_empty_or_failed: 'OCR lief, lieferte aber keinen Text',
    ran_but_sensor_error: 'OCR-Sensor-Fehler',
    skipped_ax_sufficient_gte_120: 'OCR übersprungen (AX ≥ 120 Zeichen)',
    skipped_no_screen_permission: 'OCR übersprungen (Bildschirmaufnahme fehlt)',
    skipped_meeting_recording: 'OCR übersprungen (Meeting-Aufnahme aktiv)',
    waiting_for_8s_dwell: 'Wartet auf 8 s Verweildauer',
    waiting_next_24s_interval: 'Wartet auf nächstes 24 s-Intervall',
    waiting_next_60s_interval: 'Wartet auf nächstes 60 s-Intervall',
    sensor_error: 'Sensor-Fehler',
  };
  const en: Record<string, string> = {
    skipped_privacy_blocked: 'OCR blocked (Privacy Gate ran before screenshot)',
    ran_4s_sparse_ax: 'OCR triggered (4s dwell, AX < 120 chars)',
    ran_8s_sparse_ax: 'OCR triggered (8s dwell, AX < 120 chars)',
    ran_24s_periodic_sparse_ax: 'OCR triggered (24s interval)',
    ran_60s_periodic_sparse_ax: 'OCR triggered (60s interval)',
    ran_but_empty_or_failed: 'OCR ran but returned no text',
    ran_but_sensor_error: 'OCR sensor error',
    skipped_ax_sufficient_gte_120: 'OCR skipped (AX ≥ 120 chars)',
    skipped_no_screen_permission: 'OCR skipped (Screen Recording missing)',
    skipped_meeting_recording: 'OCR skipped (Meeting recording active)',
    waiting_for_8s_dwell: 'Waiting for 8s dwell',
    waiting_next_24s_interval: 'Waiting for next 24s interval',
    waiting_next_60s_interval: 'Waiting for next 60s interval',
    sensor_error: 'Sensor error',
  };
  return (lang === 'de' ? de : en)[reason] ?? reason;
}

function decisionMeta(
  decision: string,
  lang: Language,
): { label: string; pillClass: string } {
  switch (decision) {
    case 'accepted':
      return { label: lang === 'de' ? 'Erfasst' : 'Accepted', pillClass: 'pill-sage' };
    case 'merged_duplicate':
      return { label: lang === 'de' ? 'Dedup (+Dwell)' : 'Merged Dup', pillClass: 'pill-neutral' };
    case 'blocked_by_privacy':
      return {
        label: lang === 'de' ? 'Privacy blockiert' : 'Privacy Blocked',
        pillClass: 'pill-terracotta',
      };
    case 'dropped_as_noise':
      return { label: lang === 'de' ? 'Rauschen' : 'Dropped Noise', pillClass: 'pill-ochre' };
    case 'sensor_error':
      return { label: lang === 'de' ? 'Sensor-Fehler' : 'Sensor Error', pillClass: 'pill-terracotta' };
    default:
      return { label: decision, pillClass: 'pill-neutral' };
  }
}

export const ContextTimelineView: React.FC<ContextTimelineViewProps> = ({
  lang,
  captureStatus,
  telemetry,
  permissions,
  episodes,
  snapshots,
  clipboard,
  diagnostics = [],
  onRefresh,
  onOpenSettings,
  onClearDiagnostics,
  onPurgeRecent,
  onCaptureSample,
  onPreviewScrubber,
}) => {
  const [subTab, setSubTab] = useState<
    'episodes' | 'snapshots' | 'clipboard' | 'diagnostics' | 'simulator'
  >('episodes');
  // Diagnose und Filtertest sind für die Fehlersuche, nicht für den Alltag.
  const [showExpert, setShowExpert] = useState(false);
  const [diagFilter, setDiagFilter] = useState<DiagFilter>('all');
  const [copiedReport, setCopiedReport] = useState(false);
  const [simApp, setSimApp] = useState('Cursor');
  const [simTitle, setSimTitle] = useState('auth.rs — backtext');
  const [simUrl, setSimUrl] = useState('');
  const [simText, setSimText] = useState(
    'Konfiguriere MCP Streamable HTTP Header mit Test-Key sk-ant-api03-99887766554433221100abcdef für backtext.',
  );
  const [simClip, setSimClip] = useState('');
  const [preview, setPreview] = useState<ScrubberPreview | null>(null);
  const [captureResult, setCaptureResult] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  const isPaused = captureStatus.mode === 'paused';
  const missingSensorPerms =
    permissions.platform === 'macos' &&
    !permissions.accessibility_granted &&
    !permissions.screen_capture_granted;

  const diagSummary = useMemo(() => {
    let accepted = 0;
    let merged = 0;
    let blocked = 0;
    let noise = 0;
    let ocrCount = 0;
    let clipboardCount = 0;
    const browsersMissingUrl = new Set<string>();

    for (const d of diagnostics) {
      if (d.decision === 'accepted') accepted += 1;
      else if (d.decision === 'merged_duplicate') merged += 1;
      else if (d.decision === 'blocked_by_privacy') blocked += 1;
      else if (d.decision === 'dropped_as_noise') noise += 1;
      if (d.ocr_triggered) ocrCount += 1;
      if (d.source === 'clipboard') clipboardCount += 1;
      if (d.url_status === 'missing_automation_or_unavailable' && d.app_name) {
        browsersMissingUrl.add(d.app_name);
      }
    }
    return {
      accepted,
      merged,
      blocked,
      noise,
      ocrCount,
      clipboardCount,
      browsersMissingUrl: Array.from(browsersMissingUrl),
    };
  }, [diagnostics]);

  const filteredDiagnostics = useMemo(() => {
    return diagnostics.filter((d) => {
      switch (diagFilter) {
        case 'accepted':
          return d.decision === 'accepted';
        case 'blocked':
          return d.decision === 'blocked_by_privacy';
        case 'filtered':
          return d.decision === 'merged_duplicate' || d.decision === 'dropped_as_noise';
        case 'ocr':
          return d.ocr_triggered || d.extraction_method === 'vision_ocr';
        case 'clipboard':
          return d.source === 'clipboard';
        default:
          return true;
      }
    });
  }, [diagnostics, diagFilter]);

  const handleCopyDiagnosticReport = async () => {
    const report = {
      generated_at: new Date().toISOString(),
      permissions: {
        platform: permissions.platform,
        accessibility_granted: permissions.accessibility_granted,
        screen_capture_granted: permissions.screen_capture_granted,
        microphone_granted: permissions.microphone_granted,
        idle_seconds: permissions.idle_seconds,
        screen_locked: permissions.screen_locked,
      },
      telemetry: {
        loop_running: telemetry.loop_running,
        poll_interval_secs: telemetry.poll_interval_secs,
        ticks_processed: telemetry.ticks_processed,
        snapshots_accepted: telemetry.snapshots_accepted,
        snapshots_filtered: telemetry.snapshots_filtered,
      },
      summary: diagSummary,
      entries: diagnostics,
    };
    try {
      await navigator.clipboard.writeText(JSON.stringify(report, null, 2));
      setCopiedReport(true);
      window.setTimeout(() => setCopiedReport(false), 1800);
    } catch {
      // Clipboard API unavailable in restricted environments
    }
  };

  return (
    <div className="page-container">
      <header className="page-header">
        <div>
          <h1 className="page-title">
            {lang === 'de'
              ? 'Kontext-Gedächtnis'
              : 'Context Memory'}
          </h1>
          <p className="page-subtitle">
            {lang === 'de'
              ? 'Woran du am Mac gearbeitet hast: Apps, Fenster und kopierter Text. Passwörter und Duplikate filtert backtext heraus.'
              : 'What you worked on: apps, windows, and copied text. backtext filters out passwords and duplicates.'}
          </p>
        </div>
        <div className="header-actions">
          <button
            type="button"
            className="btn"
            disabled={refreshing}
            onClick={async () => {
              setRefreshing(true);
              try {
                await onRefresh();
              } finally {
                setRefreshing(false);
              }
            }}
          >
            <RefreshCw size={13} />
            {lang === 'de' ? 'Aktualisieren' : 'Refresh'}
          </button>
          <button
            type="button"
            id="purge-15m-btn"
            className="btn"
            onClick={() => onPurgeRecent(15)}
          >
            <Trash2 size={14} />
            {t(lang, 'purge15')}
          </button>
          <button
            type="button"
            id="purge-60m-btn"
            className="btn"
            onClick={() => onPurgeRecent(60)}
          >
            <Trash2 size={14} />
            {t(lang, 'purge60')}
          </button>
        </div>
      </header>

      {/* Live Daemon Capture Diagnostics Bar */}
      <div className="context-status-strip" id="context-daemon-diagnostics">
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <span
            className={`status-dot ${
              isPaused ? 'paused' : telemetry.loop_running ? 'active' : 'paused'
            }`}
          />
          <strong style={{ fontSize: 12.8 }}>
            {isPaused
              ? lang === 'de'
                ? 'Kontexterfassung pausiert'
                : 'Capture paused'
              : telemetry.loop_running
                ? lang === 'de'
                  ? 'Kontexterfassung aktiv'
                  : 'Capture active'
                : lang === 'de'
                  ? 'Kontexterfassung startet…'
                  : 'Capture starting…'}
          </strong>
          <span className="mono-ts">
            <Activity size={11} style={{ verticalAlign: 'middle', marginRight: 4 }} />
            {showExpert ? `${telemetry.ticks_processed} Ticks · ` : ''}
            {telemetry.snapshots_accepted}{' '}
            {lang === 'de' ? 'erfasst' : 'captured'} · {telemetry.snapshots_filtered}{' '}
            {lang === 'de' ? 'gefiltert' : 'filtered'}
            {showExpert && typeof permissions.idle_seconds === 'number'
              ? ` · Idle ${permissions.idle_seconds}s`
              : ''}
          </span>
          {telemetry.last_window_app && (
            <span className="pill pill-neutral">
              {lang === 'de' ? 'Zuletzt gesehen:' : 'Last seen:'} {telemetry.last_window_app}
              {telemetry.last_window_title ? ` — ${telemetry.last_window_title.slice(0, 40)}` : ''}
            </span>
          )}
        </div>
        {missingSensorPerms && (
          <button
            type="button"
            className="mini-btn"
            onClick={onOpenSettings}
            style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
          >
            <SettingsIcon size={11} />
            {lang === 'de' ? 'macOS-Berechtigungen prüfen' : 'Check macOS Permissions'}
          </button>
        )}
      </div>

      <div className="context-tabs">
        <div className="tab-strip">
          <button
            type="button"
            className={`tab-btn ${subTab === 'episodes' ? 'active' : ''}`}
            onClick={() => setSubTab('episodes')}
          >
            <Layers size={13} style={{ verticalAlign: 'middle', marginRight: 5 }} />
            {lang === 'de' ? 'Arbeitsphasen' : 'Work Sessions'} ({episodes.length})
          </button>
          <button
            type="button"
            className={`tab-btn ${subTab === 'snapshots' ? 'active' : ''}`}
            onClick={() => setSubTab('snapshots')}
          >
            <Eye size={13} style={{ verticalAlign: 'middle', marginRight: 5 }} />
            {lang === 'de' ? 'Fenster' : 'Windows'} ({snapshots.length})
          </button>
          <button
            type="button"
            className={`tab-btn ${subTab === 'clipboard' ? 'active' : ''}`}
            onClick={() => setSubTab('clipboard')}
          >
            <Clipboard size={13} style={{ verticalAlign: 'middle', marginRight: 5 }} />
            {lang === 'de' ? 'Zwischenablage' : 'Clipboard'} ({clipboard.length})
          </button>
          {showExpert && (
            <>
              <button
                type="button"
                id="context-tab-diagnostics"
                className={`tab-btn ${subTab === 'diagnostics' ? 'active' : ''}`}
                onClick={() => setSubTab('diagnostics')}
              >
                <Terminal size={13} style={{ verticalAlign: 'middle', marginRight: 5 }} />
                {lang === 'de' ? 'Live-Diagnose' : 'Live Diagnostics'} ({diagnostics.length})
              </button>
              <button
                type="button"
                className={`tab-btn ${subTab === 'simulator' ? 'active' : ''}`}
                onClick={() => setSubTab('simulator')}
              >
                <ShieldAlert size={13} style={{ verticalAlign: 'middle', marginRight: 5 }} />
                {lang === 'de' ? 'Filter testen' : 'Test filters'}
              </button>
            </>
          )}
        </div>
        <button
          type="button"
          id="context-expert-toggle"
          className="context-expert-toggle"
          aria-pressed={showExpert}
          title={
            lang === 'de'
              ? 'Diagnose und Filtertest für die Fehlersuche'
              : 'Diagnostics and filter test for troubleshooting'
          }
          onClick={() => {
            if (showExpert && (subTab === 'diagnostics' || subTab === 'simulator')) {
              setSubTab('episodes');
            }
            setShowExpert((v) => !v);
          }}
        >
          {showExpert
            ? lang === 'de'
              ? 'Erweitert ausblenden'
              : 'Hide advanced'
            : lang === 'de'
              ? 'Erweitert'
              : 'Advanced'}
        </button>
      </div>

      {subTab === 'episodes' && (
        <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
          {episodes.length === 0 && (
            <div style={{ fontSize: 13.2, color: 'var(--text-secondary)', lineHeight: 1.6 }}>
              {lang === 'de'
                ? 'Noch keine Arbeitsphasen. Wechsle kurz in eine andere App (z. B. Browser, Cursor, Terminal oder Teams) — backtext erfasst relevante Fenster nach 4 Sekunden automatisch und blendet sich selbst aus.'
                : 'No work sessions yet. Switch to another app (e.g. Browser, Cursor, Terminal, or Teams) — backtext captures relevant windows after 4 seconds while ignoring itself.'}
            </div>
          )}
          {episodes.map((ep) => (
            <div key={ep.id} className="transcript-row">
              <div className="transcript-meta">
                <strong style={{ fontSize: 14.5 }}>{ep.title}</strong>
                <span className="mono-ts">
                  {lang === 'de' ? 'Relevanz' : 'Relevance'} {Math.round(ep.importance_score * 100)}% · {ep.snapshot_count} {lang === 'de' ? 'Fenster' : 'windows'}
                </span>
              </div>
              <div style={{ color: 'var(--text-secondary)', fontSize: 13.5 }}>{ep.summary}</div>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 4 }}>
                {ep.project_tag && <span className="pill pill-sage">{ep.project_tag}</span>}
                {ep.primary_apps.map((a) => (
                  <span key={a} className="pill pill-neutral">
                    {a}
                  </span>
                ))}
                {ep.urls.map((u) => (
                  <span key={u} className="mono-ts">
                    {u}
                  </span>
                ))}
              </div>
            </div>
          ))}
        </section>
      )}

      {subTab === 'snapshots' && (
        <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          {snapshots.length === 0 && (
            <div style={{ fontSize: 13.2, color: 'var(--text-secondary)' }}>
              {lang === 'de'
                ? 'Noch keine Fenster-Snapshots erfasst. Sobald du außerhalb von backtext arbeitest, erscheinen sie hier live.'
                : 'No window snapshots captured yet. As soon as you work in other apps, they appear here live.'}
            </div>
          )}
          {snapshots.map((s) => (
            <div key={s.id} className="transcript-row">
              <div className="transcript-meta">
                <div>
                  <strong>{s.app_name}</strong> — <span>{s.window_title}</span>
                </div>
                <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                  <span className={`pill ${s.extraction_method === 'vision_ocr' ? 'pill-sage' : 'pill-neutral'}`}>
                    {s.extraction_method === 'vision_ocr'
                      ? lang === 'de'
                        ? 'Vom Bildschirm gelesen'
                        : 'Read from screen'
                      : lang === 'de'
                        ? 'Fenstertext'
                        : 'Window text'}
                  </span>
                  <span className="mono-ts">{Math.max(4, Math.round(s.dwell_ms / 1000))}s</span>
                  <span className="pill pill-sage">{lang === 'de' ? 'Relevanz' : 'Relevance'} {Math.round(s.relevance_score * 100)}%</span>
                  {s.redacted_secrets_count > 0 && (
                    <span className="pill pill-ochre">
                      {s.redacted_secrets_count}{' '}
                      {lang === 'de' ? 'Geheimnis entfernt' : 'secret removed'}
                    </span>
                  )}
                </div>
              </div>
              {s.browser_url && <div className="mono-ts">{s.browser_url}</div>}
              <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>{s.extracted_text}</div>
            </div>
          ))}
        </section>
      )}

      {subTab === 'clipboard' && (
        <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          {clipboard.length === 0 && (
            <div style={{ fontSize: 13.2, color: 'var(--text-secondary)' }}>
              {lang === 'de'
                ? 'Noch keine sicheren Zwischenablage-Einträge (Passwörter & 1Password werden automatisch ignoriert).'
                : 'No safe clipboard items yet (passwords and password managers are skipped automatically).'}
            </div>
          )}
          {clipboard.map((c) => (
            <div key={c.id} className="transcript-row">
              <div className="transcript-meta">
                <strong>{c.source_app}</strong>
                <div style={{ display: 'flex', gap: 6 }}>
                  <span className="pill pill-neutral">{c.content_kind}</span>
                  <span className="mono-ts">#{c.content_hash}</span>
                </div>
              </div>
              <pre className="code-block">{c.text_preview}</pre>
            </div>
          ))}
        </section>
      )}

      {subTab === 'diagnostics' && (
        <section
          className="surface-sheet"
          id="context-diagnostics-panel"
          style={{ display: 'flex', flexDirection: 'column', gap: 12 }}
        >
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 10,
              flexWrap: 'wrap',
            }}
          >
            <div>
              <strong style={{ fontSize: 14 }}>
                {lang === 'de'
                  ? 'Echtzeit-Entscheidungsprotokoll (nur im Arbeitsspeicher)'
                  : 'Realtime Capture Decision Log (in-memory only)'}
              </strong>
              <div className="mono-ts" style={{ marginTop: 2 }}>
                {lang === 'de'
                  ? 'Zeigt die letzten 60 Sensor-Ticks inkl. AX-Zeichen, Vision-OCR-Status, Browser-URL & exaktem Filtergrund. Blockierte Titel/URLs werden niemals gespeichert.'
                  : 'Shows the last 60 sensor ticks with AX chars, Vision OCR status, browser URL & exact filter reason. Blocked titles/URLs are never stored.'}
              </div>
            </div>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
              <button
                type="button"
                id="copy-diagnostics-report-btn"
                className="mini-btn"
                style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                onClick={() => void handleCopyDiagnosticReport()}
              >
                {copiedReport ? <Check size={11} /> : <Copy size={11} />}
                {copiedReport
                  ? lang === 'de'
                    ? 'Bericht kopiert'
                    : 'Report copied'
                  : lang === 'de'
                    ? 'Bericht kopieren (JSON)'
                    : 'Copy Report (JSON)'}
              </button>
              {onClearDiagnostics && (
                <button
                  type="button"
                  id="clear-diagnostics-btn"
                  className="mini-btn"
                  disabled={diagnostics.length === 0}
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                  onClick={() => void onClearDiagnostics()}
                >
                  <Trash2 size={11} />
                  {lang === 'de' ? 'Protokoll leeren' : 'Clear Log'}
                </button>
              )}
            </div>
          </div>

          {/* Summary KPI chips */}
          <div
            id="context-diagnostics-summary"
            style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}
          >
            <span className="pill pill-sage">
              {lang === 'de' ? 'Erfasst' : 'Accepted'}: {diagSummary.accepted}
            </span>
            <span className="pill pill-neutral">Dedup: {diagSummary.merged}</span>
            <span className="pill pill-terracotta">
              {lang === 'de' ? 'Privacy blockiert' : 'Privacy blocked'}: {diagSummary.blocked}
            </span>
            <span className="pill pill-ochre">
              {lang === 'de' ? 'Rauschen' : 'Noise'}: {diagSummary.noise}
            </span>
            <span className="pill pill-sage">
              {lang === 'de' ? 'OCR ausgelöst' : 'OCR triggered'}: {diagSummary.ocrCount}
            </span>
            <span className="pill pill-neutral">
              {lang === 'de' ? 'Zwischenablage' : 'Clipboard'}: {diagSummary.clipboardCount}
            </span>
          </div>

          {/* Browser URL Automation Warning */}
          {diagSummary.browsersMissingUrl.length > 0 && (
            <div
              id="diagnostics-browser-url-warning"
              className="settings-inline-callout"
              style={{ background: 'var(--accent-ochre-soft)' }}
            >
              <span
                style={{
                  fontSize: 12.4,
                  display: 'inline-flex',
                  alignItems: 'center',
                  gap: 7,
                }}
              >
                <AlertTriangle size={14} style={{ flexShrink: 0, color: 'var(--accent-ochre)' }} />
                {lang === 'de'
                  ? `Keine Browser-URL erkannt für: ${diagSummary.browsersMissingUrl.join(', ')}. Prüfe macOS Systemeinstellungen → Datenschutz & Sicherheit → Automation (AppleScript-Freigabe), damit URLs erfasst und Domain-Privacy-Regeln zuverlässig angewendet werden.`
                  : `No browser URL detected for: ${diagSummary.browsersMissingUrl.join(', ')}. Check macOS System Settings → Privacy & Security → Automation so URLs are captured and domain privacy rules apply reliably.`}
              </span>
            </div>
          )}

          {/* Filter Pills */}
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
            {(
              [
                ['all', lang === 'de' ? 'Alle' : 'All'],
                ['accepted', lang === 'de' ? 'Erfasst' : 'Accepted'],
                ['blocked', lang === 'de' ? 'Privacy blockiert' : 'Privacy Blocked'],
                ['filtered', lang === 'de' ? 'Dedup & Rauschen' : 'Dedup & Noise'],
                ['ocr', 'Vision OCR'],
                ['clipboard', lang === 'de' ? 'Zwischenablage' : 'Clipboard'],
              ] as const
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                id={`diag-filter-${key}`}
                className={`mini-btn ${diagFilter === key ? 'active-choice' : ''}`}
                onClick={() => setDiagFilter(key)}
              >
                {label}
              </button>
            ))}
          </div>

          {filteredDiagnostics.length === 0 ? (
            <div style={{ fontSize: 13, color: 'var(--text-secondary)', lineHeight: 1.6 }}>
              {diagnostics.length === 0
                ? lang === 'de'
                  ? 'Noch keine Live-Ticks protokolliert. Wechsle für 5–10 Sekunden in andere Apps (Browser, Cursor, Slack, 1Password, Inkognito-Tab) und kehre dann hierher zurück — jeder 4-Sekunden-Tick erscheint automatisch live.'
                  : 'No live ticks logged yet. Switch to other apps for 5–10 seconds (Browser, Cursor, Slack, 1Password, Incognito tab) and return here — every 4-second tick appears live.'
                : lang === 'de'
                  ? 'Keine Einträge für diesen Filter.'
                  : 'No entries match this filter.'}
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              {filteredDiagnostics.map((entry) => {
                const meta = decisionMeta(entry.decision, lang);
                const ocrLabel = formatOcrReason(entry.ocr_reason, lang);
                return (
                  <div
                    key={entry.id}
                    className="transcript-row"
                    data-diag-decision={entry.decision}
                    style={{ gap: 5 }}
                  >
                    <div className="transcript-meta">
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                        <span className={`pill ${meta.pillClass}`}>{meta.label}</span>
                        <span className="pill pill-neutral">
                          {entry.source === 'clipboard'
                            ? lang === 'de'
                              ? 'Zwischenablage'
                              : 'Clipboard'
                            : lang === 'de'
                              ? 'Fenster'
                              : 'Window'}
                        </span>
                        <strong>{entry.app_name}</strong>
                        {entry.app_bundle_id && (
                          <span className="mono-ts">{entry.app_bundle_id}</span>
                        )}
                      </div>
                      <span className="mono-ts">{formatDiagTime(entry.timestamp)}</span>
                    </div>

                    {entry.decision === 'blocked_by_privacy' ? (
                      <div
                        className="mono-ts"
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 5,
                          color: 'var(--accent-terracotta)',
                        }}
                      >
                        <Lock size={11} />
                        {lang === 'de'
                          ? 'Titel, URL & Inhalt aus Datenschutzgründen ausgeblendet'
                          : 'Title, URL & content hidden for privacy'}
                      </div>
                    ) : (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                        {entry.window_title && (
                          <div style={{ fontSize: 12.8 }}>{entry.window_title}</div>
                        )}
                        {entry.browser_url && (
                          <div className="mono-ts" style={{ wordBreak: 'break-all' }}>
                            {entry.browser_url}
                          </div>
                        )}
                        {entry.url_status === 'missing_automation_or_unavailable' && (
                          <div
                            className="mono-ts"
                            style={{
                              color: 'var(--accent-ochre)',
                              display: 'inline-flex',
                              alignItems: 'center',
                              gap: 4,
                            }}
                          >
                            <AlertTriangle size={11} />
                            {lang === 'de'
                              ? 'Keine Browser-URL empfangen (macOS Automation prüfen)'
                              : 'No browser URL received (check macOS Automation)'}
                          </div>
                        )}
                      </div>
                    )}

                    <div
                      className="mono-ts"
                      style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}
                    >
                      <span>AX: {entry.ax_char_count} Z.</span>
                      <span>Final: {entry.final_char_count} Z.</span>
                      {entry.extraction_method !== 'none' && (
                        <span>
                          {entry.extraction_method === 'vision_ocr' ? 'Vision OCR' : 'AX'}
                        </span>
                      )}
                      {entry.dwell_ms > 0 && (
                        <span>Dwell: {Math.round(entry.dwell_ms / 1000)}s</span>
                      )}
                      {typeof entry.relevance_score === 'number' && (
                        <span>Score: {Math.round(entry.relevance_score * 100)}%</span>
                      )}
                      {entry.redacted_secrets_count > 0 && (
                        <span className="pill pill-ochre">
                          {entry.redacted_secrets_count} Secret maskiert
                        </span>
                      )}
                      {ocrLabel && <span>· {ocrLabel}</span>}
                    </div>

                    <div style={{ fontSize: 12.4, color: 'var(--text-secondary)' }}>
                      {entry.reason}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      )}

      {subTab === 'simulator' && (
        <section className="surface-sheet">
          <h2 className="section-heading">
            <span>
              {lang === 'de'
                ? 'Filter mit eigenem Text testen'
                : 'Test the filters with your own text'}
            </span>
          </h2>
          <div className="two-col-grid">
            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                App-Name (z. B. Cursor, Arc Browser oder 1Password zum Block-Test)
                <input
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={simApp}
                  onChange={(e) => setSimApp(e.target.value)}
                />
              </label>
              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                Fenstertitel
                <input
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={simTitle}
                  onChange={(e) => setSimTitle(e.target.value)}
                />
              </label>
              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                Browser-URL (optional)
                <input
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={simUrl}
                  onChange={(e) => setSimUrl(e.target.value)}
                  placeholder="https://..."
                />
              </label>
              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                Sichtbarer Fenster-/OCR-Text (inkl. Secrets zum Redaktions-Test)
                <textarea
                  className="textarea-field"
                  rows={4}
                  style={{ marginTop: 4 }}
                  value={simText}
                  onChange={(e) => setSimText(e.target.value)}
                />
              </label>
              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                Optionaler Zwischenablage-Text
                <input
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={simClip}
                  onChange={(e) => setSimClip(e.target.value)}
                  placeholder="Kopiertes Snippet oder URL…"
                />
              </label>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  id="preview-scrubber-btn"
                  className="btn"
                  onClick={async () => {
                    const res = await onPreviewScrubber(simApp, simTitle, simUrl, simText);
                    setPreview(res);
                  }}
                >
                  Filter-Vorschau prüfen
                </button>
                <button
                  type="button"
                  id="capture-ambient-sample-btn"
                  className="btn btn-primary"
                  onClick={async () => {
                    const decision = await onCaptureSample(simApp, simTitle, simUrl, simText, simClip);
                    setCaptureResult(JSON.stringify(decision, null, 2));
                  }}
                >
                  <PlusCircle size={14} />
                  In Gedächtnis erfassen
                </button>
              </div>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
              {preview && (
                <div className="transcript-row">
                  <div className="transcript-meta">
                    <strong>Filter-Analyse</strong>
                    <span className={`pill ${preview.blocked ? 'pill-terracotta' : 'pill-sage'}`}>
                      {preview.blocked ? 'BLOCKIERT (Stufe 1)' : 'FREIGEGEBEN'}
                    </span>
                  </div>
                  {preview.block_reason && (
                    <div style={{ color: 'var(--accent-terracotta)', fontWeight: 600 }}>
                      {preview.block_reason}
                    </div>
                  )}
                  <div style={{ fontSize: 12.5 }}>
                    Maskierte Secrets: <strong>{preview.redacted_secrets_count}</strong> · Relevanz:{' '}
                    <strong>{Math.round(preview.relevance_score * 100)}%</strong> · Projekt:{' '}
                    <strong>{preview.matched_project ?? '—'}</strong>
                  </div>
                  <pre className="code-block">{preview.scrubbed_text}</pre>
                </div>
              )}
              {captureResult && (
                <div>
                  <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 4 }}>
                    Pipeline-Entscheidung (Rust Engine):
                  </div>
                  <pre className="code-block">{captureResult}</pre>
                </div>
              )}
            </div>
          </div>
        </section>
      )}
    </div>
  );
};
