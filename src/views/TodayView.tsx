import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Mic,
  ArrowRight,
  Layers,
  Calendar,
  Check,
  CheckSquare,
  SlidersHorizontal,
  Sparkles,
  Square,
  RefreshCw,
  Trash2,
  X,
} from 'lucide-react';
import type {
  ContextEpisode,
  ContextTask,
  DaemonTelemetry,
  Language,
  Meeting,
  PermissionStatus,
  Person,
  UserProfile,
} from '../types';
import { t } from '../lib/i18n';
import { filterTodayActionItems } from '../lib/todayActions';
import { formatDueHint, isOverdue, resolveDueDate } from '../lib/dueDate';
import { sourceKindLabel } from '../lib/tasksViewModel';
import { resolveMeetingCompanies } from '../lib/peopleMatching';
import { CompanyLogoBadge } from '../components/CompanyLogoBadge';

interface TodayViewProps {
  lang: Language;
  currentUserName?: string | null;
  userProfile?: Pick<UserProfile, 'email' | 'organization'> | null;
  persons?: Person[];
  faviconMap?: Record<string, string | null>;
  permissions: PermissionStatus;
  telemetry: DaemonTelemetry;
  meetings: Meeting[];
  episodes: ContextEpisode[];
  contextTasks?: ContextTask[];
  highlightContextTasksNonce?: number;
  onStartAdhocMeeting: () => Promise<void>;
  onStartScheduledMeeting: (meetingId: string) => Promise<void>;
  onOpenMeeting: (meetingId: string) => void;
  onToggleActionItem?: (meetingId: string, actionId: string) => Promise<void>;
  onUpdateContextTaskStatus?: (
    id: string,
    status: 'accepted' | 'completed' | 'dismissed',
  ) => Promise<void>;
  onDeleteContextTask?: (id: string) => Promise<void>;
  onScanContextTasks?: () => Promise<void>;
  onOpenContextTaskSettings?: () => void;
  onOpenTasks?: () => void;
  onOpenContext?: () => void;
  onRequestPermission: (kind: string) => Promise<void>;
  onRefreshPermissions: () => Promise<void>;
  onClearDemoData: () => Promise<void>;
  onSyncCalendars: () => Promise<void>;
}

function stripMarkdownToLine(raw: string | null | undefined): string {
  if (!raw) return '';
  const cleanedLines = raw
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => {
      if (!line) return false;
      const normalized = line.replace(/[*_`#:]+/g, '').trim().toLowerCase();
      return !(
        normalized === 'meeting-vorbereitung' ||
        normalized === 'meeting prep' ||
        normalized.startsWith('vorbereitungs-briefing')
      );
    });
  return cleanedLines
    .join(' ')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, '')
    .replace(/[#*_`>~]+/g, ' ')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/\s+/g, ' ')
    .trim();
}

function formatCompactMeetingTime(iso: string, lang: Language): string {
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return '';
  const now = new Date();
  const isToday =
    dt.getFullYear() === now.getFullYear() &&
    dt.getMonth() === now.getMonth() &&
    dt.getDate() === now.getDate();
  const timeStr = dt.toLocaleTimeString(lang === 'de' ? 'de-DE' : 'en-US', {
    hour: '2-digit',
    minute: '2-digit',
  });
  if (isToday) return timeStr;
  const dateStr = dt.toLocaleDateString(lang === 'de' ? 'de-DE' : 'en-US', {
    day: '2-digit',
    month: '2-digit',
  });
  return `${dateStr} · ${timeStr}`;
}

export const TodayView: React.FC<TodayViewProps> = ({
  lang,
  currentUserName,
  userProfile = null,
  persons = [],
  faviconMap = {},
  permissions,
  telemetry,
  meetings,
  episodes,
  contextTasks = [],
  highlightContextTasksNonce = 0,
  onStartAdhocMeeting,
  onStartScheduledMeeting,
  onOpenMeeting,
  onToggleActionItem,
  onUpdateContextTaskStatus,
  onDeleteContextTask,
  onScanContextTasks,
  onOpenContextTaskSettings,
  onOpenTasks,
  onOpenContext,
  onRequestPermission,
  onRefreshPermissions,
  onClearDemoData,
  onSyncCalendars,
}) => {
  const [syncingCal, setSyncingCal] = useState(false);
  const [checkingPerms, setCheckingPerms] = useState(false);
  const [togglingActionKey, setTogglingActionKey] = useState<string | null>(null);
  const [updatingContextTaskId, setUpdatingContextTaskId] = useState<string | null>(null);
  const [scanningTasks, setScanningTasks] = useState(false);
  const [highlightPulse, setHighlightPulse] = useState(false);
  const suggestionsRef = useRef<HTMLDivElement | null>(null);
  const actionsCardRef = useRef<HTMLElement | null>(null);

  const missingPermissions =
    !permissions.screen_capture_granted ||
    !permissions.microphone_granted ||
    !permissions.accessibility_granted ||
    !permissions.calendar_granted;

  const todayHeading = useMemo(() => {
    const formatted = new Date().toLocaleDateString(lang === 'de' ? 'de-DE' : 'en-US', {
      weekday: 'long',
      day: 'numeric',
      month: 'long',
    });
    return formatted.charAt(0).toUpperCase() + formatted.slice(1);
  }, [lang]);

  // Prioritize live meetings, then upcoming scheduled meetings, then newest completed meetings
  const focusMeetings = useMemo(() => {
    const rank = (m: Meeting) =>
      m.status === 'live' ? 0 : m.status === 'scheduled' ? 1 : m.status === 'candidate' ? 2 : 3;
    return [...meetings]
      .sort((a, b) => {
        const rd = rank(a) - rank(b);
        if (rd !== 0) return rd;
        if (a.status === 'scheduled' && b.status === 'scheduled') {
          return a.started_at.localeCompare(b.started_at);
        }
        return b.started_at.localeCompare(a.started_at);
      })
      .slice(0, 6);
  }, [meetings]);

  // Show only open action items assigned to the current user that are undated, due today or overdue
  const openActionItems = useMemo(
    () => filterTodayActionItems(meetings, currentUserName, new Date(), 8),
    [meetings, currentUserName],
  );

  // Accepted tasks with an explicit date wait until that day
  const acceptedContextTasks = useMemo(() => {
    const now = new Date();
    return contextTasks.filter((task) => {
      if (task.status !== 'accepted') return false;
      const due = resolveDueDate(task.due_hint, now, task.created_at);
      return !(due?.explicit && due.date > now);
    });
  }, [contextTasks]);

  const dueLabel = (hint: string | null, anchor: string) =>
    formatDueHint(hint, new Date(), lang, anchor);
  const overdueLabel = lang === 'de' ? 'Überfällig' : 'Overdue';

  const suggestedContextTasks = useMemo(
    () => contextTasks.filter((task) => task.status === 'suggested'),
    [contextTasks],
  );

  useEffect(() => {
    if (highlightContextTasksNonce <= 0) return;
    setHighlightPulse(true);
    const target = suggestionsRef.current ?? actionsCardRef.current;
    if (target && typeof target.scrollIntoView === 'function') {
      target.scrollIntoView({ behavior: 'smooth', block: 'center' });
    }
    const timer = window.setTimeout(() => setHighlightPulse(false), 2400);
    return () => window.clearTimeout(timer);
  }, [highlightContextTasksNonce]);

  const todayEpisodesCount = useMemo(() => {
    const now = new Date();
    const todayCount = episodes.filter((ep) => {
      const dt = new Date(ep.ended_at);
      return (
        dt.getFullYear() === now.getFullYear() &&
        dt.getMonth() === now.getMonth() &&
        dt.getDate() === now.getDate()
      );
    }).length;
    return todayCount > 0 ? todayCount : episodes.length;
  }, [episodes]);

  return (
    <div className="page-container today-page-calm">
      <header className="page-header">
        <div>
          <h1 className="page-title">{todayHeading}</h1>
          <p className="page-subtitle">{t(lang, 'todaySubtitle')}</p>
        </div>
        <div className="header-actions">
          <button
            type="button"
            id="sync-calendars-btn"
            className="btn"
            disabled={syncingCal}
            onClick={async () => {
              setSyncingCal(true);
              try {
                await onSyncCalendars();
              } finally {
                setSyncingCal(false);
              }
            }}
          >
            <RefreshCw size={14} />
            {lang === 'de' ? 'Kalender abgleichen' : 'Sync Calendars'}
          </button>
          <button
            type="button"
            id="start-adhoc-meeting-btn"
            className="btn btn-recording"
            onClick={onStartAdhocMeeting}
          >
            <Mic size={15} />
            {t(lang, 'newAdhocMeeting')}
          </button>
        </div>
      </header>

      {/* Conditional slim alert strip ONLY when permissions are missing or demo data is present */}
      {(missingPermissions || telemetry.demo_data_present) && (
        <section
          className="surface-sheet today-notice-strip"
          id="today-notice-strip"
        >
          {missingPermissions && (
            <div className="today-notice-row">
              <span style={{ fontSize: 12.5, fontWeight: 600 }}>
                {lang === 'de'
                  ? 'macOS Berechtigungen vervollständigen:'
                  : 'Complete macOS permissions:'}
              </span>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
                {(
                  [
                    ['screen', lang === 'de' ? 'Bildschirmaufnahme' : 'Screen Recording', permissions.screen_capture_granted],
                    ['microphone', 'Mikrofon', permissions.microphone_granted],
                    ['accessibility', 'Bedienungshilfen', permissions.accessibility_granted],
                    ['calendar', 'Kalender', permissions.calendar_granted],
                  ] as const
                ).map(([kind, label, ok]) => (
                  <button
                    key={kind}
                    type="button"
                    className={`mini-btn ${ok ? '' : 'active-choice'}`}
                    onClick={() => onRequestPermission(kind)}
                  >
                    {ok ? '✓ ' : '+ '}
                    {label}
                  </button>
                ))}
                <button
                  type="button"
                  className="mini-btn"
                  disabled={checkingPerms}
                  onClick={async () => {
                    setCheckingPerms(true);
                    try {
                      await onRefreshPermissions();
                    } finally {
                      setCheckingPerms(false);
                    }
                  }}
                >
                  <RefreshCw size={10} style={{ marginRight: 4, verticalAlign: 'middle' }} />
                  {checkingPerms ? '…' : lang === 'de' ? 'Prüfen' : 'Re-check'}
                </button>
              </div>
            </div>
          )}

          {telemetry.demo_data_present && (
            <div className="today-notice-row">
              <span style={{ fontSize: 12.4, color: 'var(--text-secondary)' }}>
                {lang === 'de'
                  ? 'Beispieldaten sind aktiv.'
                  : 'Sample demo data is currently loaded.'}
              </span>
              <button
                type="button"
                id="clear-demo-data-btn"
                className="mini-btn"
                onClick={onClearDemoData}
                style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
              >
                <Trash2 size={11} />
                {lang === 'de' ? 'Beispieldaten leeren' : 'Clear Demo Data'}
              </button>
            </div>
          )}
        </section>
      )}

      {/* Calm 2-Column Focus Grid: Compact Meetings (Left) + Open Action Items & Context Link (Right) */}
      <div className="today-focus-grid">
        <section className="surface-sheet" id="today-meetings-card">
          <h2 className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <Calendar size={15} />
              {t(lang, 'upcomingMeetings')}
            </span>
            <span className="mono-ts">{meetings.length}</span>
          </h2>

          {focusMeetings.length === 0 ? (
            <div style={{ fontSize: 13, color: 'var(--text-secondary)', padding: '6px 0' }}>
              {lang === 'de'
                ? 'Noch keine Meetings vorhanden. Starte ein neues Meeting oder gleiche deinen Kalender ab.'
                : 'No meetings yet. Start a new meeting or sync your calendar.'}
            </div>
          ) : (
            <div className="today-meeting-list">
              {focusMeetings.map((m) => {
                const preview = stripMarkdownToLine(
                  m.status === 'scheduled'
                    ? m.prep_brief
                    : m.executive_summary || m.prep_brief,
                );
                const timeLabel = formatCompactMeetingTime(m.started_at, lang);
                const participantCount = m.participants.length;
                const companies = resolveMeetingCompanies(m, persons, userProfile);
                return (
                  <div
                    key={m.id}
                    className="today-meeting-row"
                    role="button"
                    tabIndex={0}
                    onClick={() => onOpenMeeting(m.id)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        onOpenMeeting(m.id);
                      }
                    }}
                  >
                    <div className="today-meeting-main">
                      <div className="today-meeting-top">
                        {timeLabel && <span className="mono-ts">{timeLabel}</span>}
                        <span
                          className={`pill ${
                            m.status === 'live'
                              ? 'pill-terracotta'
                              : m.status === 'scheduled'
                                ? 'pill-ochre'
                                : 'pill-sage'
                          }`}
                        >
                          {m.status === 'live'
                            ? 'LIVE'
                            : m.status === 'scheduled'
                              ? lang === 'de'
                                ? 'Geplant'
                                : 'Scheduled'
                              : lang === 'de'
                                ? 'Aufgezeichnet'
                                : 'Recorded'}
                        </span>
                        {companies.length > 0 && (
                          <span className="meeting-company-strip">
                            {companies.slice(0, 2).map((company, idx) => (
                              <CompanyLogoBadge
                                key={company.key}
                                company={company}
                                iconDataUrl={company.domain ? faviconMap[company.domain] : null}
                                size={16}
                                showName={idx === 0}
                              />
                            ))}
                            {companies.length > 2 && (
                              <span
                                className="meeting-company-overflow"
                                title={companies
                                  .slice(2)
                                  .map((c) => c.name)
                                  .join(', ')}
                              >
                                +{companies.length - 2}
                              </span>
                            )}
                          </span>
                        )}
                        {m.detected_app && (
                          <span className="mono-ts">{m.detected_app}</span>
                        )}
                        {participantCount > 0 && (
                          <span className="mono-ts">
                            · {participantCount}{' '}
                            {participantCount === 1
                              ? lang === 'de'
                                ? 'Teilnehmer'
                                : 'person'
                              : lang === 'de'
                                ? 'Teilnehmer'
                                : 'people'}
                          </span>
                        )}
                      </div>

                      <div className="today-meeting-title">{m.title}</div>

                      {preview && <div className="today-meeting-preview">{preview}</div>}
                    </div>

                    <div
                      className="today-meeting-actions"
                      onClick={(e) => e.stopPropagation()}
                    >
                      {m.status === 'scheduled' && (
                        <button
                          type="button"
                          className="btn btn-recording"
                          style={{ padding: '5px 10px', fontSize: 12 }}
                          onClick={() => onStartScheduledMeeting(m.id)}
                        >
                          <Mic size={12} />
                          {m.transcript_count > 0
                            ? t(lang, 'resumeRecording')
                            : t(lang, 'startBotFree')}
                        </button>
                      )}
                      <span className="today-row-arrow" aria-hidden="true">
                        <ArrowRight size={14} />
                      </span>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        <section
          ref={actionsCardRef}
          className={`surface-sheet today-actions-card ${highlightPulse && suggestedContextTasks.length === 0 ? 'today-highlight-pulse' : ''}`}
          id="today-actions-card"
        >
          <h2 className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <CheckSquare size={15} />
              {lang === 'de' ? 'Meine Aufgaben' : 'My Tasks'}
            </span>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              {onScanContextTasks && (
                <button
                  type="button"
                  id="today-scan-context-tasks-btn"
                  className="mini-btn"
                  disabled={scanningTasks}
                  title={
                    lang === 'de'
                      ? 'Aktuellen Kontext jetzt auf Aufgaben prüfen'
                      : 'Scan recent context for tasks now'
                  }
                  onClick={async () => {
                    setScanningTasks(true);
                    try {
                      await onScanContextTasks();
                    } finally {
                      setScanningTasks(false);
                    }
                  }}
                >
                  <RefreshCw size={11} className={scanningTasks ? 'spin-icon' : ''} />
                  {lang === 'de' ? 'Jetzt prüfen' : 'Scan now'}
                </button>
              )}
              {onOpenContextTaskSettings && (
                <button
                  type="button"
                  id="today-context-task-settings-btn"
                  className="mini-btn"
                  title={
                    lang === 'de'
                      ? 'Einstellungen für Kontext-Aufgaben öffnen'
                      : 'Open Context Tasks settings'
                  }
                  onClick={onOpenContextTaskSettings}
                >
                  <SlidersHorizontal size={11} />
                </button>
              )}
              <span className="mono-ts">
                {openActionItems.length + acceptedContextTasks.length}
              </span>
            </span>
          </h2>

          {openActionItems.length === 0 && acceptedContextTasks.length === 0 ? (
            <div style={{ fontSize: 13, color: 'var(--text-secondary)', padding: '6px 0' }}>
              {lang === 'de'
                ? 'Alles erledigt – keine eigenen Aufgaben für heute.'
                : 'All clear — no personal tasks due today.'}
            </div>
          ) : (
            <div className="today-action-list">
              {openActionItems.map((item) => {
                const key = `${item.meetingId}:${item.actionId}`;
                const busy = togglingActionKey === key;
                return (
                  <div key={key} className="today-action-row">
                    <button
                      type="button"
                      className="today-action-check"
                      disabled={busy || !onToggleActionItem}
                      title={lang === 'de' ? 'Als erledigt markieren' : 'Mark complete'}
                      onClick={async () => {
                        if (!onToggleActionItem) return;
                        setTogglingActionKey(key);
                        try {
                          await onToggleActionItem(item.meetingId, item.actionId);
                        } finally {
                          setTogglingActionKey(null);
                        }
                      }}
                    >
                      <Square size={15} />
                    </button>
                    <div className="today-action-body">
                      <div className="today-action-text">{item.task}</div>
                      <div className="today-action-meta">
                        {item.overdue && (
                          <span className="pill pill-terracotta">{overdueLabel}</span>
                        )}
                        {(item.hasTodayDate || item.overdue) && (
                          <span className="pill pill-ochre">
                            {dueLabel(
                              item.dueHint,
                              meetings.find((m) => m.id === item.meetingId)?.started_at ?? '',
                            )}
                          </span>
                        )}
                        <button
                          type="button"
                          className="today-action-meeting-link"
                          onClick={() => onOpenMeeting(item.meetingId)}
                        >
                          {item.meetingTitle}
                        </button>
                      </div>
                    </div>
                  </div>
                );
              })}

              {acceptedContextTasks.map((ct) => {
                const busy = updatingContextTaskId === ct.id;
                return (
                  <div key={ct.id} className="today-action-row" data-context-task-id={ct.id}>
                    <button
                      type="button"
                      className="today-action-check"
                      disabled={busy || !onUpdateContextTaskStatus}
                      title={lang === 'de' ? 'Als erledigt markieren' : 'Mark complete'}
                      onClick={async () => {
                        if (!onUpdateContextTaskStatus) return;
                        setUpdatingContextTaskId(ct.id);
                        try {
                          await onUpdateContextTaskStatus(ct.id, 'completed');
                        } finally {
                          setUpdatingContextTaskId(null);
                        }
                      }}
                    >
                      <Square size={15} />
                    </button>
                    <div className="today-action-body">
                      <div className="today-action-text">{ct.task}</div>
                      <div className="today-action-meta">
                        {isOverdue(ct.due_hint, new Date(), ct.created_at) && (
                          <span className="pill pill-terracotta">{overdueLabel}</span>
                        )}
                        {ct.due_hint && (
                          <span className="pill pill-ochre">
                            {dueLabel(ct.due_hint, ct.created_at)}
                          </span>
                        )}
                        <span className="pill">
                          {ct.source_kind === 'manual'
                            ? sourceKindLabel(ct.source_kind, lang)
                            : ct.source_app}
                        </span>
                        {ct.evidence_quote && (
                          <span className="mono-ts truncate" title={ct.evidence_quote}>
                            „{ct.evidence_quote}“
                          </span>
                        )}
                      </div>
                    </div>
                    {onDeleteContextTask && (
                      <button
                        type="button"
                        className="mini-btn"
                        disabled={busy}
                        title={lang === 'de' ? 'Aufgabe löschen' : 'Delete task'}
                        onClick={async () => {
                          setUpdatingContextTaskId(ct.id);
                          try {
                            await onDeleteContextTask(ct.id);
                          } finally {
                            setUpdatingContextTaskId(null);
                          }
                        }}
                      >
                        <Trash2 size={12} />
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {suggestedContextTasks.length > 0 && (
            <div
              id="today-context-suggestions"
              ref={suggestionsRef}
              className={`today-context-suggestions ${highlightPulse ? 'today-highlight-pulse' : ''}`}
            >
              <div className="today-context-suggestions-header">
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  <Sparkles size={13} />
                  {lang === 'de'
                    ? 'Erkannte Vorschläge (Kontext)'
                    : 'Detected Suggestions (Context)'}
                </span>
                <span className="mono-ts">{suggestedContextTasks.length}</span>
              </div>

              {suggestedContextTasks.map((ct) => {
                const busy = updatingContextTaskId === ct.id;
                const confPct = Math.round(ct.confidence * 100);
                const directionLabel =
                  ct.direction === 'self_commitment'
                    ? lang === 'de'
                      ? 'Eigene Zusage'
                      : 'Self-commitment'
                    : ct.direction === 'direct_request_to_me'
                      ? lang === 'de'
                        ? 'Direkte Anfrage'
                        : 'Direct request'
                      : ct.direction === 'assigned_to_me'
                        ? lang === 'de'
                          ? 'Zugewiesen'
                          : 'Assigned'
                        : lang === 'de'
                          ? 'Checkliste'
                          : 'Checklist';
                return (
                  <div
                    key={ct.id}
                    className="context-task-card"
                    data-context-suggestion-id={ct.id}
                  >
                    <div className="context-task-card-header">
                      <div style={{ minWidth: 0, flex: 1 }}>
                        <div className="today-action-text" style={{ fontWeight: 500 }}>
                          {ct.task}
                        </div>
                        <div className="today-action-meta" style={{ marginTop: 4 }}>
                          <span className="pill pill-sage">{confPct}%</span>
                          <span className="pill">{directionLabel}</span>
                          <span className="mono-ts">{ct.source_app}</span>
                          {ct.due_hint && (
                            <span className="pill pill-ochre">
                              {dueLabel(ct.due_hint, ct.created_at)}
                            </span>
                          )}
                        </div>
                      </div>
                      <div className="context-task-actions">
                        <button
                          type="button"
                          className="mini-btn active-choice"
                          disabled={busy || !onUpdateContextTaskStatus}
                          onClick={async () => {
                            if (!onUpdateContextTaskStatus) return;
                            setUpdatingContextTaskId(ct.id);
                            try {
                              await onUpdateContextTaskStatus(ct.id, 'accepted');
                            } finally {
                              setUpdatingContextTaskId(null);
                            }
                          }}
                        >
                          <Check size={12} />
                          {lang === 'de' ? 'Übernehmen' : 'Accept'}
                        </button>
                        <button
                          type="button"
                          className="mini-btn"
                          disabled={busy || !onUpdateContextTaskStatus}
                          onClick={async () => {
                            if (!onUpdateContextTaskStatus) return;
                            setUpdatingContextTaskId(ct.id);
                            try {
                              await onUpdateContextTaskStatus(ct.id, 'dismissed');
                            } finally {
                              setUpdatingContextTaskId(null);
                            }
                          }}
                        >
                          <X size={12} />
                          {lang === 'de' ? 'Verwerfen' : 'Dismiss'}
                        </button>
                      </div>
                    </div>
                    {ct.evidence_quote && (
                      <div className="context-task-quote" title={ct.rationale}>
                        „{ct.evidence_quote}“
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {/* Subtle bridges to dedicated Tasks & Context Memory pages */}
          <div className="today-context-footer" style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            {onOpenTasks && (
              <button
                type="button"
                id="today-open-tasks-btn"
                className="today-context-link"
                onClick={onOpenTasks}
              >
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <CheckSquare size={14} />
                  {lang === 'de'
                    ? 'Alle Aufgaben & Herkunft öffnen'
                    : 'Open all tasks & provenance'}
                </span>
                <ArrowRight size={13} />
              </button>
            )}
            <button
              type="button"
              id="today-open-context-btn"
              className="today-context-link"
              onClick={onOpenContext}
            >
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Layers size={14} />
                {lang === 'de'
                  ? `${todayEpisodesCount} ${todayEpisodesCount === 1 ? 'Arbeitsphase' : 'Arbeitsphasen'} im Kontext-Gedächtnis`
                  : `${todayEpisodesCount} ${todayEpisodesCount === 1 ? 'work session' : 'work sessions'} in Context Memory`}
              </span>
              <ArrowRight size={13} />
            </button>
          </div>
        </section>
      </div>
    </div>
  );
};
