import React, { useEffect, useMemo, useState } from 'react';
import {
  ArrowRight,
  Calendar,
  Camera,
  Check,
  CheckCircle2,
  CheckSquare,
  ExternalLink,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  SlidersHorizontal,
  Sparkles,
  Square,
  Trash2,
  User,
  X,
} from 'lucide-react';
import type { ContextTask, Language, Meeting } from '../types';
import {
  buildUnifiedTasks,
  directionLabel,
  filterUnifiedTasks,
  isSafeHttpUrl,
  sourceKindLabel,
  type TaskSourceFilter,
  type TaskStatusFilter,
  type UnifiedTaskItem,
} from '../lib/tasksViewModel';
import { formatDueHint } from '../lib/dueDate';
import { TaskEditDialog, type TaskFormValues } from '../components/TaskEditDialog';

interface TasksViewProps {
  lang: Language;
  currentUserName?: string | null;
  currentUserEmail?: string | null;
  meetings: Meeting[];
  contextTasks: ContextTask[];
  initialFilter?: TaskStatusFilter;
  navNonce?: number;
  onToggleMeetingActionItem: (meetingId: string, actionId: string) => Promise<void>;
  onDeleteMeetingActionItem?: (meetingId: string, actionId: string) => Promise<void>;
  onUpdateContextTaskStatus: (
    id: string,
    status: 'accepted' | 'completed' | 'dismissed',
  ) => Promise<void>;
  onDeleteContextTask: (id: string) => Promise<void>;
  /** `dueHint` is `null` or the picked `YYYY-MM-DD` day. */
  onCreateTask?: (values: TaskFormValues) => Promise<ContextTask>;
  onEditTask?: (item: UnifiedTaskItem, values: TaskFormValues) => Promise<void>;
  onLoadContextTaskScreenshot?: (id: string) => Promise<string | null>;
  onLoadDismissedContextTasks: () => Promise<ContextTask[]>;
  onScanContextTasks: () => Promise<{ created: number; completed: number } | void>;
  onOpenMeeting: (meetingId: string) => void;
  onOpenSettings: () => void;
}

function isSafeRasterScreenshotUrl(raw: string | null | undefined): raw is string {
  if (!raw) return false;
  return /^data:image\/(jpeg|jpg|png|webp);base64,[A-Za-z0-9+/=]+$/i.test(raw.trim());
}

function formatTimestamp(raw: string | null | undefined, lang: Language): string {
  if (!raw) return '—';
  const dt = new Date(raw);
  if (Number.isNaN(dt.getTime())) return raw;
  return new Intl.DateTimeFormat(lang === 'de' ? 'de-DE' : 'en-US', {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(dt);
}

export const TasksView: React.FC<TasksViewProps> = ({
  lang,
  currentUserName,
  currentUserEmail,
  meetings,
  contextTasks,
  initialFilter,
  navNonce,
  onToggleMeetingActionItem,
  onDeleteMeetingActionItem,
  onUpdateContextTaskStatus,
  onDeleteContextTask,
  onCreateTask,
  onEditTask,
  onLoadContextTaskScreenshot,
  onLoadDismissedContextTasks,
  onScanContextTasks,
  onOpenMeeting,
  onOpenSettings,
}) => {
  const [statusFilter, setStatusFilter] = useState<TaskStatusFilter>(initialFilter ?? 'open');
  const [sourceFilter, setSourceFilter] = useState<TaskSourceFilter>('all');
  const [assignedToMeOnly, setAssignedToMeOnly] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [dismissedTasks, setDismissedTasks] = useState<ContextTask[] | null>(null);
  const [loadingDismissed, setLoadingDismissed] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [scanNotice, setScanNotice] = useState<string | null>(null);
  const [screenshotCache, setScreenshotCache] = useState<Record<string, string | null>>({});
  const [loadingScreenshotId, setLoadingScreenshotId] = useState<string | null>(null);
  const [screenshotLightboxOpen, setScreenshotLightboxOpen] = useState(false);
  /** Open dialog: `null` item means a new task. */
  const [editing, setEditing] = useState<{ item: UnifiedTaskItem | null } | null>(null);

  useEffect(() => {
    if (initialFilter) {
      setStatusFilter(initialFilter);
    }
  }, [initialFilter, navNonce]);

  useEffect(() => {
    if ((statusFilter === 'dismissed' || statusFilter === 'all') && dismissedTasks === null) {
      let cancelled = false;
      setLoadingDismissed(true);
      onLoadDismissedContextTasks()
        .then((list) => {
          if (!cancelled) setDismissedTasks(list);
        })
        .catch(() => {
          if (!cancelled) setDismissedTasks([]);
        })
        .finally(() => {
          if (!cancelled) setLoadingDismissed(false);
        });
      return () => {
        cancelled = true;
      };
    }
    return undefined;
  }, [statusFilter, dismissedTasks, onLoadDismissedContextTasks]);

  const mergedContextTasks = useMemo(() => {
    const map = new Map<string, ContextTask>();
    for (const ct of contextTasks) {
      map.set(ct.id, ct);
    }
    if (dismissedTasks) {
      for (const dt of dismissedTasks) {
        if (!map.has(dt.id)) {
          map.set(dt.id, dt);
        }
      }
    }
    return Array.from(map.values());
  }, [contextTasks, dismissedTasks]);

  const allItems = useMemo(
    () => buildUnifiedTasks(meetings, mergedContextTasks, currentUserName, currentUserEmail),
    [meetings, mergedContextTasks, currentUserName, currentUserEmail],
  );

  const counts = useMemo(() => {
    let open = 0;
    let suggested = 0;
    let completed = 0;
    let dismissed = 0;
    let total = 0;
    for (const it of allItems) {
      if (assignedToMeOnly && !it.assignedToMe) continue;
      total += 1;
      if (it.status === 'open') open += 1;
      else if (it.status === 'suggested') suggested += 1;
      else if (it.status === 'completed') completed += 1;
      else if (it.status === 'dismissed') dismissed += 1;
    }
    return { open, suggested, completed, dismissed, all: total };
  }, [allItems, assignedToMeOnly]);

  const filteredItems = useMemo(
    () =>
      filterUnifiedTasks(allItems, statusFilter, sourceFilter, searchQuery, assignedToMeOnly),
    [allItems, statusFilter, sourceFilter, searchQuery, assignedToMeOnly],
  );

  useEffect(() => {
    if (filteredItems.length === 0) {
      setSelectedKey(null);
      return;
    }
    if (!selectedKey || !filteredItems.some((i) => i.key === selectedKey)) {
      setSelectedKey(filteredItems[0].key);
    }
  }, [filteredItems, selectedKey]);

  const selectedItem: UnifiedTaskItem | null = useMemo(
    () => filteredItems.find((i) => i.key === selectedKey) ?? null,
    [filteredItems, selectedKey],
  );

  // Lazy-load context task screenshot when selecting a context task that has one stored
  const selectedContextTaskId = selectedItem?.origin === 'context' ? selectedItem.contextTaskId : undefined;
  const selectedHasScreenshot = Boolean(selectedItem?.origin === 'context' && selectedItem.hasScreenshot);

  useEffect(() => {
    setScreenshotLightboxOpen(false);
    if (
      !selectedContextTaskId ||
      !selectedHasScreenshot ||
      !onLoadContextTaskScreenshot ||
      selectedContextTaskId in screenshotCache
    ) {
      return;
    }
    let cancelled = false;
    setLoadingScreenshotId(selectedContextTaskId);
    onLoadContextTaskScreenshot(selectedContextTaskId)
      .then((dataUrl) => {
        if (cancelled) return;
        setScreenshotCache((prev) => ({
          ...prev,
          [selectedContextTaskId]: isSafeRasterScreenshotUrl(dataUrl) ? dataUrl : null,
        }));
      })
      .catch(() => {
        if (cancelled) return;
        setScreenshotCache((prev) => ({ ...prev, [selectedContextTaskId]: null }));
      })
      .finally(() => {
        if (!cancelled) {
          setLoadingScreenshotId((curr) => (curr === selectedContextTaskId ? null : curr));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [selectedContextTaskId, selectedHasScreenshot, onLoadContextTaskScreenshot, screenshotCache]);

  // Close screenshot lightbox on Escape
  useEffect(() => {
    if (!screenshotLightboxOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setScreenshotLightboxOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [screenshotLightboxOpen]);

  const selectedScreenshotUrl =
    selectedContextTaskId && selectedHasScreenshot ? screenshotCache[selectedContextTaskId] ?? null : null;

  const handleToggleComplete = async (item: UnifiedTaskItem) => {
    setBusyKey(item.key);
    try {
      if (item.origin === 'meeting' && item.meetingId && item.actionId) {
        await onToggleMeetingActionItem(item.meetingId, item.actionId);
      } else if (item.origin === 'context' && item.contextTaskId) {
        await onUpdateContextTaskStatus(
          item.contextTaskId,
          item.status === 'completed' ? 'accepted' : 'completed',
        );
      }
    } finally {
      setBusyKey(null);
    }
  };

  const handleContextTransition = async (
    item: UnifiedTaskItem,
    next: 'accepted' | 'completed' | 'dismissed',
  ) => {
    if (!item.contextTaskId) return;
    setBusyKey(item.key);
    try {
      await onUpdateContextTaskStatus(item.contextTaskId, next);
      if (next === 'dismissed' && dismissedTasks !== null) {
        const refreshed = await onLoadDismissedContextTasks();
        setDismissedTasks(refreshed);
      } else if (next === 'accepted' && dismissedTasks !== null) {
        setDismissedTasks((prev) =>
          prev ? prev.filter((d) => d.id !== item.contextTaskId) : prev,
        );
      }
    } finally {
      setBusyKey(null);
    }
  };

  const canDeleteItem = (item: UnifiedTaskItem): boolean =>
    (item.origin === 'context' && Boolean(item.contextTaskId)) ||
    (item.origin === 'meeting' &&
      Boolean(item.meetingId && item.actionId && onDeleteMeetingActionItem));

  const handleDeleteTask = async (item: UnifiedTaskItem) => {
    if (!canDeleteItem(item)) return;
    setBusyKey(item.key);
    try {
      if (item.origin === 'context' && item.contextTaskId) {
        await onDeleteContextTask(item.contextTaskId);
        if (dismissedTasks !== null) {
          setDismissedTasks((prev) =>
            prev ? prev.filter((d) => d.id !== item.contextTaskId) : prev,
          );
        }
      } else if (
        item.origin === 'meeting' &&
        item.meetingId &&
        item.actionId &&
        onDeleteMeetingActionItem
      ) {
        await onDeleteMeetingActionItem(item.meetingId, item.actionId);
      }
    } finally {
      setBusyKey(null);
    }
  };

  const canEditItem = (item: UnifiedTaskItem): boolean =>
    Boolean(onEditTask) && (item.status === 'open' || item.status === 'completed');

  const handleSaveTask = async (values: TaskFormValues) => {
    const item = editing?.item;
    if (item) {
      await onEditTask?.(item, values);
      return;
    }
    if (!onCreateTask) return;
    const created = await onCreateTask(values);
    // Show the new task even if a filter would hide it
    setStatusFilter('open');
    setSourceFilter('all');
    setSearchQuery('');
    setSelectedKey(`ctx:${created.id}`);
  };

  const now = new Date();
  const dueLabel = (item: UnifiedTaskItem) =>
    formatDueHint(item.dueDate ?? item.dueHint, now, lang);
  const overdueLabel = lang === 'de' ? 'Überfällig' : 'Overdue';
  const isManual = selectedItem?.sourceKind === 'manual';

  const statusLabel = (s: UnifiedTaskItem['status']) => {
    if (s === 'open') return lang === 'de' ? 'Offen' : 'Open';
    if (s === 'suggested') return lang === 'de' ? 'Vorschlag' : 'Suggestion';
    if (s === 'completed') return lang === 'de' ? 'Erledigt' : 'Completed';
    return lang === 'de' ? 'Verworfen' : 'Dismissed';
  };

  const safeUrl = isSafeHttpUrl(selectedItem?.sourceUrl);

  return (
    <div id="tasks-page" className="page-container tasks-page">
      <header className="page-header">
        <div>
          <h1 className="page-title">{lang === 'de' ? 'Aufgaben' : 'Tasks'}</h1>
          <p className="page-subtitle">
            {lang === 'de'
              ? 'Aufgaben aus Meetings und deinem Arbeitskontext, jeweils mit Quelle.'
              : 'Tasks from meetings and your work context, each with its source.'}
          </p>
        </div>
        <div className="header-actions">
          {onCreateTask && (
            <button
              type="button"
              id="new-task-btn"
              className="btn btn-primary"
              onClick={() => setEditing({ item: null })}
            >
              <Plus size={13} />
              {lang === 'de' ? 'Neue Aufgabe' : 'New task'}
            </button>
          )}
          <button
            type="button"
            id="tasks-scan-now-btn"
            className="btn"
            disabled={scanning}
            onClick={async () => {
              setScanning(true);
              setScanNotice(null);
              try {
                const res = await onScanContextTasks();
                const created = res?.created ?? 0;
                const completed = res?.completed ?? 0;
                if (created > 0 || completed > 0) {
                  setScanNotice(
                    lang === 'de'
                      ? `${created} neu · ${completed} automatisch erledigt`
                      : `${created} new · ${completed} auto-completed`,
                  );
                } else {
                  setScanNotice(
                    lang === 'de' ? 'Keine neuen Treffer' : 'No new matches',
                  );
                }
              } finally {
                setScanning(false);
              }
            }}
          >
            <RefreshCw size={13} className={scanning ? 'spin-icon' : ''} />
            {lang === 'de' ? 'Jetzt prüfen' : 'Scan now'}
          </button>
          <button
            type="button"
            id="tasks-open-settings-btn"
            className="btn"
            title={lang === 'de' ? 'Aufgaben-Einstellungen öffnen' : 'Open task settings'}
            onClick={onOpenSettings}
          >
            <SlidersHorizontal size={13} />
            {lang === 'de' ? 'Einstellungen' : 'Settings'}
          </button>
        </div>
      </header>

      {scanNotice && (
        <div className="pill pill-sage" style={{ alignSelf: 'flex-start', marginBottom: 10 }}>
          <CheckCircle2 size={12} />
          {scanNotice}
        </div>
      )}

      <div className="tasks-toolbar">
        <div className="tasks-filter-pills" role="tablist">
          {(
            [
              ['open', lang === 'de' ? 'Offen' : 'Open', counts.open],
              ['suggested', lang === 'de' ? 'Vorschläge' : 'Suggestions', counts.suggested],
              ['completed', lang === 'de' ? 'Erledigt' : 'Completed', counts.completed],
              ['dismissed', lang === 'de' ? 'Verworfen' : 'Dismissed', dismissedTasks ? counts.dismissed : null],
              ['all', lang === 'de' ? 'Alle' : 'All', counts.all],
            ] as Array<[TaskStatusFilter, string, number | null]>
          ).map(([id, label, count]) => (
            <button
              key={id}
              type="button"
              id={`tasks-filter-${id}`}
              role="tab"
              aria-selected={statusFilter === id}
              className={`tasks-pill-btn ${statusFilter === id ? 'active' : ''}`}
              onClick={() => setStatusFilter(id)}
            >
              <span>{label}</span>
              {count !== null && count > 0 && <span className="mono-ts">{count}</span>}
            </button>
          ))}
        </div>

        <div className="tasks-toolbar-right">
          <button
            type="button"
            id="tasks-filter-assigned-me"
            aria-pressed={assignedToMeOnly}
            className={`mini-btn tasks-assigned-toggle ${assignedToMeOnly ? 'active-choice' : ''}`}
            onClick={() => setAssignedToMeOnly((prev) => !prev)}
            title={
              lang === 'de'
                ? 'Nur Aufgaben anzeigen, die mir zugewiesen sind'
                : 'Show only tasks assigned to me'
            }
          >
            <User size={12} />
            <span>{lang === 'de' ? 'Mir zugewiesen' : 'Assigned to me'}</span>
          </button>

          <div className="tasks-source-pills">
            {(
              [
                ['all', lang === 'de' ? 'Alle Quellen' : 'All Sources'],
                ['meeting', 'Meetings'],
                ['context', lang === 'de' ? 'Kontext' : 'Context'],
              ] as Array<[TaskSourceFilter, string]>
            ).map(([src, label]) => (
              <button
                key={src}
                type="button"
                id={`tasks-source-${src}`}
                className={`mini-btn ${sourceFilter === src ? 'active-choice' : ''}`}
                onClick={() => setSourceFilter(src)}
              >
                {label}
              </button>
            ))}
          </div>

          <div className="tasks-search-wrap">
            <Search size={13} />
            <input
              type="search"
              id="tasks-search-input"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={lang === 'de' ? 'Aufgaben filtern…' : 'Filter tasks…'}
            />
          </div>
        </div>
      </div>

      <div className="tasks-split">
        <section className="surface-sheet tasks-list-pane" aria-label={lang === 'de' ? 'Aufgabenliste' : 'Task list'}>
          {loadingDismissed && statusFilter === 'dismissed' ? (
            <div className="tasks-empty">
              {lang === 'de' ? 'Lade verworfene Vorschläge…' : 'Loading dismissed suggestions…'}
            </div>
          ) : filteredItems.length === 0 ? (
            <div className="tasks-empty">
              {statusFilter === 'suggested'
                ? lang === 'de'
                  ? 'Aktuell keine offenen Vorschläge aus dem Kontext.'
                  : 'No open context suggestions right now.'
                : statusFilter === 'completed'
                  ? lang === 'de'
                    ? 'Noch keine erledigten Aufgaben in dieser Ansicht.'
                    : 'No completed tasks in this view yet.'
                  : statusFilter === 'dismissed'
                    ? lang === 'de'
                      ? 'Keine verworfenen Vorschläge vorhanden.'
                      : 'No dismissed suggestions.'
                    : lang === 'de'
                      ? 'Keine Aufgaben gefunden.'
                      : 'No tasks found.'}
            </div>
          ) : (
            <div className="tasks-list">
              {filteredItems.map((item) => {
                const isSelected = selectedItem?.key === item.key;
                const busy = busyKey === item.key;
                const isAutoDone =
                  item.status === 'completed' && item.completionSource === 'context_auto';
                return (
                  <div
                    key={item.key}
                    data-task-key={item.key}
                    className={`tasks-row ${isSelected ? 'selected' : ''} ${item.status === 'completed' ? 'is-completed' : ''}`}
                    role="button"
                    tabIndex={0}
                    onClick={() => setSelectedKey(item.key)}
                    onKeyDown={(e) => {
                      // Buttons inside the row keep their own Enter and Space
                      if (e.target !== e.currentTarget) return;
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        setSelectedKey(item.key);
                      }
                    }}
                  >
                    <div className="tasks-row-check-wrap" onClick={(e) => e.stopPropagation()}>
                      {item.status === 'suggested' ? (
                        <Sparkles size={15} className="tasks-row-suggest-icon" />
                      ) : item.status === 'dismissed' ? (
                        <X size={15} style={{ color: 'var(--text-tertiary)' }} />
                      ) : (
                        <button
                          type="button"
                          className="today-action-check"
                          disabled={busy}
                          aria-label={
                            item.status === 'completed'
                              ? lang === 'de'
                                ? 'Wieder öffnen'
                                : 'Reopen task'
                              : lang === 'de'
                                ? 'Als erledigt markieren'
                                : 'Mark complete'
                          }
                          onClick={() => void handleToggleComplete(item)}
                        >
                          {item.status === 'completed' ? (
                            <CheckSquare size={15} />
                          ) : (
                            <Square size={15} />
                          )}
                        </button>
                      )}
                    </div>

                    <div className="tasks-row-body">
                      <div className="tasks-row-title">{item.task}</div>
                      <div className="tasks-row-meta">
                        <span className={`pill ${item.origin === 'meeting' ? '' : 'pill-sage'}`}>
                          {item.origin === 'meeting'
                            ? item.meetingTitle || 'Meeting'
                            : item.sourceKind === 'manual'
                              ? sourceKindLabel(item.sourceKind, lang)
                              : item.sourceApp || (lang === 'de' ? 'Kontext' : 'Context')}
                        </span>
                        {item.overdue && (
                          <span className="pill pill-terracotta">{overdueLabel}</span>
                        )}
                        {item.dueHint && <span className="pill pill-ochre">{dueLabel(item)}</span>}
                        {item.origin === 'context' && item.hasScreenshot && (
                          <span
                            className="mono-ts tasks-row-shot-badge"
                            title={lang === 'de' ? 'Screenshot gespeichert' : 'Screenshot attached'}
                          >
                            <Camera size={11} />
                          </span>
                        )}
                        {item.status === 'suggested' && typeof item.confidence === 'number' && (
                          <span className="mono-ts">{Math.round(item.confidence * 100)} %</span>
                        )}
                        {isAutoDone && (
                          <span className="pill pill-terracotta">
                            {lang === 'de' ? 'Auto-erledigt' : 'Auto-completed'}
                          </span>
                        )}
                      </div>
                    </div>

                    <div className="tasks-row-actions" onClick={(e) => e.stopPropagation()}>
                      {item.status === 'suggested' && (
                        <div className="tasks-row-quick-actions">
                          <button
                            type="button"
                            className="mini-btn active-choice"
                            disabled={busy}
                            title={lang === 'de' ? 'Übernehmen' : 'Accept'}
                            onClick={() => void handleContextTransition(item, 'accepted')}
                          >
                            <Check size={12} />
                          </button>
                          <button
                            type="button"
                            className="mini-btn"
                            disabled={busy}
                            title={lang === 'de' ? 'Verwerfen' : 'Dismiss'}
                            onClick={() => void handleContextTransition(item, 'dismissed')}
                          >
                            <X size={12} />
                          </button>
                        </div>
                      )}
                      {canEditItem(item) && (
                        <button
                          type="button"
                          className="tasks-row-edit-btn"
                          data-edit-task-key={item.key}
                          disabled={busy}
                          title={lang === 'de' ? 'Aufgabe bearbeiten' : 'Edit task'}
                          aria-label={lang === 'de' ? 'Aufgabe bearbeiten' : 'Edit task'}
                          onClick={() => setEditing({ item })}
                        >
                          <Pencil size={13} />
                        </button>
                      )}
                      {canDeleteItem(item) && (
                        <button
                          type="button"
                          className="tasks-row-delete-btn"
                          data-delete-task-key={item.key}
                          disabled={busy}
                          title={lang === 'de' ? 'Aufgabe löschen' : 'Delete task'}
                          aria-label={lang === 'de' ? 'Aufgabe löschen' : 'Delete task'}
                          onClick={() => void handleDeleteTask(item)}
                        >
                          <Trash2 size={13} />
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        <aside className="surface-sheet tasks-detail-pane" id="tasks-detail-pane">
          {!selectedItem ? (
            <div className="tasks-empty">
              {lang === 'de'
                ? 'Wähle eine Aufgabe aus, um Herkunft, Zitat und Statusdetails zu sehen.'
                : 'Select a task to inspect its origin, evidence quote, and status details.'}
            </div>
          ) : (
            <div className="tasks-detail-content">
              <div className="tasks-detail-badges">
                <span
                  className={`pill ${
                    selectedItem.status === 'completed'
                      ? 'pill-sage'
                      : selectedItem.status === 'suggested'
                        ? 'pill-ochre'
                        : ''
                  }`}
                >
                  {statusLabel(selectedItem.status)}
                </span>
                <span className="pill">
                  {selectedItem.origin === 'meeting'
                    ? lang === 'de'
                      ? 'Meeting-Aufgabe'
                      : 'Meeting Task'
                    : isManual
                      ? sourceKindLabel('manual', lang)
                      : lang === 'de'
                      ? 'Kontext-Aufgabe'
                      : 'Context Task'}
                </span>
                {selectedItem.status === 'completed' &&
                  selectedItem.completionSource === 'context_auto' && (
                    <span className="pill pill-terracotta">
                      {lang === 'de' ? 'Auto-erledigt' : 'Auto-completed'}
                    </span>
                  )}
              </div>

              <h2 className="tasks-detail-title">{selectedItem.task}</h2>

              <div className="tasks-detail-actions">
                {selectedItem.status === 'suggested' && (
                  <>
                    <button
                      type="button"
                      id="task-detail-accept-btn"
                      className="btn btn-primary"
                      disabled={busyKey === selectedItem.key}
                      onClick={() => void handleContextTransition(selectedItem, 'accepted')}
                    >
                      <Check size={13} />
                      {lang === 'de' ? 'Übernehmen' : 'Accept'}
                    </button>
                    <button
                      type="button"
                      id="task-detail-dismiss-btn"
                      className="btn"
                      disabled={busyKey === selectedItem.key}
                      onClick={() => void handleContextTransition(selectedItem, 'dismissed')}
                    >
                      <X size={13} />
                      {lang === 'de' ? 'Verwerfen' : 'Dismiss'}
                    </button>
                  </>
                )}

                {selectedItem.status === 'open' && (
                  <button
                    type="button"
                    id="task-detail-complete-btn"
                    className="btn btn-primary"
                    disabled={busyKey === selectedItem.key}
                    onClick={() => void handleToggleComplete(selectedItem)}
                  >
                    <CheckSquare size={13} />
                    {lang === 'de' ? 'Als erledigt markieren' : 'Mark complete'}
                  </button>
                )}

                {selectedItem.status === 'completed' && (
                  <button
                    type="button"
                    id="task-detail-reopen-btn"
                    className="btn"
                    disabled={busyKey === selectedItem.key}
                    onClick={() => void handleToggleComplete(selectedItem)}
                  >
                    <RotateCcw size={13} />
                    {lang === 'de' ? 'Wieder öffnen' : 'Reopen'}
                  </button>
                )}

                {selectedItem.status === 'dismissed' && selectedItem.origin === 'context' && (
                  <button
                    type="button"
                    id="task-detail-restore-btn"
                    className="btn"
                    disabled={busyKey === selectedItem.key}
                    onClick={() => void handleContextTransition(selectedItem, 'accepted')}
                  >
                    <RotateCcw size={13} />
                    {lang === 'de' ? 'Wiederherstellen' : 'Restore'}
                  </button>
                )}

                {selectedItem.origin === 'meeting' && selectedItem.meetingId && (
                  <button
                    type="button"
                    id="task-detail-open-meeting-btn"
                    className="btn"
                    onClick={() => onOpenMeeting(selectedItem.meetingId!)}
                  >
                    <Calendar size={13} />
                    {lang === 'de' ? 'Meeting öffnen' : 'Open meeting'}
                    <ArrowRight size={12} />
                  </button>
                )}

                {canEditItem(selectedItem) && (
                  <button
                    type="button"
                    id="task-detail-edit-btn"
                    className="btn"
                    disabled={busyKey === selectedItem.key}
                    onClick={() => setEditing({ item: selectedItem })}
                  >
                    <Pencil size={13} />
                    {lang === 'de' ? 'Bearbeiten' : 'Edit'}
                  </button>
                )}

                {canDeleteItem(selectedItem) && (
                  <button
                    type="button"
                    id="task-detail-delete-btn"
                    className="btn"
                    disabled={busyKey === selectedItem.key}
                    onClick={() => void handleDeleteTask(selectedItem)}
                  >
                    <Trash2 size={13} />
                    {lang === 'de' ? 'Löschen' : 'Delete'}
                  </button>
                )}
              </div>

              <div className="tasks-detail-section">
                <div className="tasks-detail-section-label">
                  {lang === 'de' ? 'Herkunft & Metadaten' : 'Origin & Metadata'}
                </div>
                <dl className="tasks-meta-grid">
                  <dt>{lang === 'de' ? 'Verantwortlich' : 'Owner'}</dt>
                  <dd>{selectedItem.owner}</dd>

                  {selectedItem.requester && (
                    <>
                      <dt>{lang === 'de' ? 'Angefragt von' : 'Requested by'}</dt>
                      <dd>{selectedItem.requester}</dd>
                    </>
                  )}

                  {selectedItem.dueHint && (
                    <>
                      <dt>{lang === 'de' ? 'Frist' : 'Due'}</dt>
                      <dd>
                        {dueLabel(selectedItem)}
                        {selectedItem.overdue ? ` · ${overdueLabel}` : ''}
                      </dd>
                    </>
                  )}

                  {selectedItem.projectTag && (
                    <>
                      <dt>{lang === 'de' ? 'Projekt' : 'Project'}</dt>
                      <dd>{selectedItem.projectTag}</dd>
                    </>
                  )}

                  {selectedItem.origin === 'meeting' ? (
                    <>
                      <dt>Meeting</dt>
                      <dd>{selectedItem.meetingTitle || '—'}</dd>
                      {selectedItem.meetingApp && (
                        <>
                          <dt>App</dt>
                          <dd>{selectedItem.meetingApp}</dd>
                        </>
                      )}
                      <dt>{lang === 'de' ? 'Datum' : 'Date'}</dt>
                      <dd>{formatTimestamp(selectedItem.meetingStartedAt, lang)}</dd>
                    </>
                  ) : (
                    <>
                      <dt>{lang === 'de' ? 'Quelle' : 'Source'}</dt>
                      <dd>
                        {sourceKindLabel(selectedItem.sourceKind, lang)}
                        {selectedItem.sourceApp && !isManual ? ` · ${selectedItem.sourceApp}` : ''}
                      </dd>
                      {selectedItem.sourceWindowTitle && (
                        <>
                          <dt>{lang === 'de' ? 'Fenster' : 'Window'}</dt>
                          <dd>{selectedItem.sourceWindowTitle}</dd>
                        </>
                      )}
                      {safeUrl && (
                        <>
                          <dt>URL</dt>
                          <dd>
                            <a
                              href={safeUrl}
                              target="_blank"
                              rel="noreferrer"
                              className="tasks-safe-link"
                            >
                              <span className="truncate">{safeUrl}</span>
                              <ExternalLink size={11} />
                            </a>
                          </dd>
                        </>
                      )}
                      {selectedItem.direction && !isManual && (
                        <>
                          <dt>{lang === 'de' ? 'Richtung' : 'Direction'}</dt>
                          <dd>{directionLabel(selectedItem.direction, lang)}</dd>
                        </>
                      )}
                      {selectedItem.extractionMode && !isManual && (
                        <>
                          <dt>{lang === 'de' ? 'Erkennung' : 'Mode'}</dt>
                          <dd>
                            {selectedItem.extractionMode === 'hybrid_llm'
                              ? lang === 'de'
                                ? 'Hybrid (KI + Regeln)'
                                : 'Hybrid (AI + rules)'
                              : lang === 'de'
                                ? 'Offline-Regeln'
                                : 'Offline rules'}
                          </dd>
                        </>
                      )}
                      {typeof selectedItem.confidence === 'number' && !isManual && (
                        <>
                          <dt>{lang === 'de' ? 'Konfidenz' : 'Confidence'}</dt>
                          <dd>{Math.round(selectedItem.confidence * 100)} %</dd>
                        </>
                      )}
                      <dt>
                        {lang === 'de' ? (isManual ? 'Angelegt am' : 'Erkannt am') : 'Created'}
                      </dt>
                      <dd>{formatTimestamp(selectedItem.createdAt, lang)}</dd>
                      {selectedItem.expiresAt && selectedItem.status === 'suggested' && (
                        <>
                          <dt>{lang === 'de' ? 'Läuft ab' : 'Expires'}</dt>
                          <dd>{formatTimestamp(selectedItem.expiresAt, lang)}</dd>
                        </>
                      )}
                    </>
                  )}
                </dl>
              </div>

              {selectedItem.evidenceQuote && (
                <div className="tasks-detail-section">
                  <div className="tasks-detail-section-label">
                    {lang === 'de' ? 'Wörtlicher Beleg' : 'Evidence Quote'}
                  </div>
                  <blockquote className="tasks-evidence-quote">
                    „{selectedItem.evidenceQuote}“
                  </blockquote>
                  {selectedItem.rationale && (
                    <div className="mono-ts" style={{ marginTop: 6 }}>
                      {selectedItem.rationale}
                    </div>
                  )}
                </div>
              )}

              {selectedItem.origin === 'context' && selectedItem.hasScreenshot && (
                <div className="tasks-detail-section" id="task-detail-screenshot">
                  <div className="tasks-detail-section-label">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                      <Camera size={12} />
                      {lang === 'de' ? 'Kontext-Screenshot' : 'Context Screenshot'}
                    </span>
                  </div>
                  {loadingScreenshotId === selectedItem.contextTaskId ? (
                    <div className="task-screenshot-loading">
                      <Loader2 size={14} className="spin-icon" />
                      <span>{lang === 'de' ? 'Lade Screenshot…' : 'Loading screenshot…'}</span>
                    </div>
                  ) : selectedScreenshotUrl ? (
                    <button
                      type="button"
                      id="task-detail-screenshot-btn"
                      className="task-screenshot-thumb-btn"
                      onClick={() => setScreenshotLightboxOpen(true)}
                      title={lang === 'de' ? 'Screenshot vergrößern' : 'Enlarge screenshot'}
                    >
                      <img
                        src={selectedScreenshotUrl}
                        alt={selectedItem.sourceWindowTitle || selectedItem.task}
                        className="task-screenshot-thumb-img"
                      />
                    </button>
                  ) : (
                    <div className="mono-ts">
                      {lang === 'de'
                        ? 'Kein Screenshot verfügbar.'
                        : 'Screenshot unavailable.'}
                    </div>
                  )}
                </div>
              )}

              {selectedItem.status === 'completed' && (
                <div className="tasks-detail-section" id="task-completion-provenance">
                  <div className="tasks-detail-section-label">
                    {lang === 'de' ? 'Abschluss-Nachweis' : 'Completion Proof'}
                  </div>
                  <dl className="tasks-meta-grid">
                    <dt>{lang === 'de' ? 'Methode' : 'Method'}</dt>
                    <dd>
                      {selectedItem.completionSource === 'context_auto'
                        ? lang === 'de'
                          ? 'Automatisch aus Kontext erkannt'
                          : 'Auto-detected from context'
                        : lang === 'de'
                          ? 'Manuell abgehakt'
                          : 'Manually completed'}
                    </dd>
                    <dt>{lang === 'de' ? 'Erledigt am' : 'Completed'}</dt>
                    <dd>{formatTimestamp(selectedItem.completedAt, lang)}</dd>
                    {selectedItem.completionApp && (
                      <>
                        <dt>App</dt>
                        <dd>{selectedItem.completionApp}</dd>
                      </>
                    )}
                  </dl>
                  {selectedItem.completionEvidence && (
                    <blockquote className="tasks-evidence-quote" style={{ marginTop: 8 }}>
                      „{selectedItem.completionEvidence}“
                    </blockquote>
                  )}
                </div>
              )}
            </div>
          )}
        </aside>
      </div>

      {editing && (
        <TaskEditDialog
          lang={lang}
          mode={editing.item ? 'edit' : 'create'}
          initial={
            editing.item
              ? {
                  task: editing.item.task,
                  dueHint: editing.item.dueHint,
                  owner: editing.item.owner,
                  projectTag: editing.item.projectTag,
                }
              : undefined
          }
          anchor={editing.item?.createdAt}
          // A blank owner keeps the stored one on edit, and means the user on create
          ownerPlaceholder={editing.item ? editing.item.owner : currentUserName}
          showProject={editing.item?.origin !== 'meeting'}
          onSave={handleSaveTask}
          onClose={() => setEditing(null)}
        />
      )}

      {screenshotLightboxOpen && selectedScreenshotUrl && selectedItem && (
        <div
          id="task-screenshot-lightbox"
          className="lightbox-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label={selectedItem.sourceWindowTitle || selectedItem.task}
          onClick={() => setScreenshotLightboxOpen(false)}
        >
          <div className="lightbox-dialog" onClick={(e) => e.stopPropagation()}>
            <div className="lightbox-header">
              <div style={{ minWidth: 0 }}>
                <div
                  style={{
                    fontWeight: 600,
                    fontSize: 13.5,
                    color: '#fff',
                    overflow: 'hidden',
                    textOverflow: 'ellipsis',
                    whiteSpace: 'nowrap',
                  }}
                >
                  {selectedItem.sourceApp || (lang === 'de' ? 'Kontext-Screenshot' : 'Context Screenshot')}
                  {selectedItem.sourceWindowTitle ? ` · ${selectedItem.sourceWindowTitle}` : ''}
                </div>
                <div className="mono-ts" style={{ color: 'rgba(255,255,255,0.68)' }}>
                  {formatTimestamp(selectedItem.createdAt, lang)}
                </div>
              </div>
              <button
                type="button"
                id="task-screenshot-lightbox-close"
                className="lightbox-close-btn"
                onClick={() => setScreenshotLightboxOpen(false)}
                aria-label={lang === 'de' ? 'Schließen' : 'Close'}
              >
                <X size={16} />
              </button>
            </div>
            <div className="lightbox-stage">
              <img
                src={selectedScreenshotUrl}
                alt={selectedItem.sourceWindowTitle || selectedItem.task}
                className="lightbox-image"
              />
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
