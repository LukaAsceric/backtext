import React, { useMemo, useState } from 'react';
import {
  Mic,
  ArrowRight,
  Layers,
  Calendar,
  CheckSquare,
  Square,
  RefreshCw,
  Trash2,
} from 'lucide-react';
import type {
  ContextEpisode,
  DaemonTelemetry,
  Language,
  Meeting,
  PermissionStatus,
} from '../types';
import { t } from '../lib/i18n';

interface TodayViewProps {
  lang: Language;
  permissions: PermissionStatus;
  telemetry: DaemonTelemetry;
  meetings: Meeting[];
  episodes: ContextEpisode[];
  onStartAdhocMeeting: () => Promise<void>;
  onStartScheduledMeeting: (meetingId: string) => Promise<void>;
  onOpenMeeting: (meetingId: string) => void;
  onToggleActionItem?: (meetingId: string, actionId: string) => Promise<void>;
  onOpenContext?: () => void;
  onRequestPermission: (kind: string) => Promise<void>;
  onRefreshPermissions: () => Promise<void>;
  onClearDemoData: () => Promise<void>;
  onSyncCalendars: () => Promise<void>;
}

function stripMarkdownToLine(raw: string | null | undefined): string {
  if (!raw) return '';
  return raw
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
  permissions,
  telemetry,
  meetings,
  episodes,
  onStartAdhocMeeting,
  onStartScheduledMeeting,
  onOpenMeeting,
  onToggleActionItem,
  onOpenContext,
  onRequestPermission,
  onRefreshPermissions,
  onClearDemoData,
  onSyncCalendars,
}) => {
  const [syncingCal, setSyncingCal] = useState(false);
  const [checkingPerms, setCheckingPerms] = useState(false);
  const [togglingActionKey, setTogglingActionKey] = useState<string | null>(null);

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

  // Aggregate open (uncompleted) action items across meetings
  const openActionItems = useMemo(() => {
    const items: Array<{
      meetingId: string;
      meetingTitle: string;
      actionId: string;
      task: string;
      owner: string;
    }> = [];
    const sorted = [...meetings].sort((a, b) => b.started_at.localeCompare(a.started_at));
    for (const m of sorted) {
      for (const act of m.action_items ?? []) {
        if (!act.completed) {
          items.push({
            meetingId: m.id,
            meetingTitle: m.title,
            actionId: act.id,
            task: act.task,
            owner: act.owner,
          });
        }
      }
    }
    return items.slice(0, 8);
  }, [meetings]);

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
                    ['screen', 'ScreenCaptureKit', permissions.screen_capture_granted],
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

        <section className="surface-sheet today-actions-card" id="today-actions-card">
          <h2 className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <CheckSquare size={15} />
              {lang === 'de' ? 'Offene Aufgaben' : 'Open Action Items'}
            </span>
            <span className="mono-ts">{openActionItems.length}</span>
          </h2>

          {openActionItems.length === 0 ? (
            <div style={{ fontSize: 13, color: 'var(--text-secondary)', padding: '6px 0' }}>
              {lang === 'de'
                ? 'Alles erledigt – keine offenen Action Items aus deinen letzten Meetings.'
                : 'All clear — no open action items from your recent meetings.'}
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
                        {item.owner && <span className="mono-ts">{item.owner}</span>}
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
            </div>
          )}

          {/* Subtle single-line bridge to Context Memory instead of duplicating full episode cards */}
          <div className="today-context-footer">
            <button
              type="button"
              id="today-open-context-btn"
              className="today-context-link"
              onClick={onOpenContext}
            >
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Layers size={14} />
                {lang === 'de'
                  ? `${todayEpisodesCount} ${todayEpisodesCount === 1 ? 'Arbeits-Episode' : 'Arbeits-Episoden'} im Kontext-Gedächtnis`
                  : `${todayEpisodesCount} ${todayEpisodesCount === 1 ? 'work episode' : 'work episodes'} in Context Memory`}
              </span>
              <ArrowRight size={13} />
            </button>
          </div>
        </section>
      </div>
    </div>
  );
};
