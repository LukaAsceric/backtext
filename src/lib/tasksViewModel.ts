import type { ContextTask, Language, Meeting } from '../types';
import { isOverdue, resolveDueDate, toIsoDay } from './dueDate';
import { isActionAssignedToUser } from './todayActions';

export type TaskStatusFilter = 'open' | 'suggested' | 'completed' | 'dismissed' | 'all';
export type TaskSourceFilter = 'all' | 'meeting' | 'context';

export interface UnifiedTaskItem {
  key: string;
  origin: 'meeting' | 'context';
  status: 'open' | 'suggested' | 'completed' | 'dismissed';
  task: string;
  owner: string;
  assignedToMe: boolean;
  requester: string | null;
  dueHint: string | null;
  /** Calendar day (`YYYY-MM-DD`) the hint resolves to, `null` if it names none. */
  dueDate: string | null;
  /** Open, explicitly dated and in the past. */
  overdue: boolean;
  projectTag: string | null;
  createdAt: string | null;
  updatedAt: string | null;
  expiresAt: string | null;
  // Meeting provenance
  meetingId?: string;
  actionId?: string;
  meetingTitle?: string;
  meetingApp?: string;
  meetingStartedAt?: string;
  // Context provenance
  contextTaskId?: string;
  sourceKind?: string;
  sourceApp?: string;
  sourceWindowTitle?: string;
  sourceUrl?: string | null;
  evidenceQuote?: string;
  rationale?: string;
  confidence?: number;
  direction?: string;
  extractionMode?: string;
  hasScreenshot?: boolean;
  // Completion provenance
  completedAt: string | null;
  completionSource: string | null;
  completionEvidence: string | null;
  completionApp: string | null;
}

export function isSafeHttpUrl(raw: string | null | undefined): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === 'https:' || parsed.protocol === 'http:') {
      return parsed.href;
    }
    return null;
  } catch {
    return null;
  }
}

export function buildUnifiedTasks(
  meetings: Meeting[],
  contextTasks: ContextTask[],
  currentUserName?: string | null,
  currentUserEmail?: string | null,
  now: Date = new Date(),
): UnifiedTaskItem[] {
  const items: UnifiedTaskItem[] = [];
  const dueFields = (
    hint: string | null | undefined,
    anchor: string | null | undefined,
    status: UnifiedTaskItem['status'],
  ) => {
    const due = resolveDueDate(hint, now, anchor);
    return {
      dueHint: hint ?? null,
      dueDate: due ? toIsoDay(due.date) : null,
      overdue: status === 'open' && isOverdue(hint, now, anchor),
    };
  };

  for (const m of meetings) {
    const selfAliases = (m.participants ?? [])
      .filter((p) => p.is_self)
      .map((p) => p.display_name)
      .filter(Boolean);

    for (const a of m.action_items ?? []) {
      const owner = a.owner || 'Ich';
      items.push({
        key: `mtg:${m.id}:${a.id}`,
        origin: 'meeting',
        status: a.completed ? 'completed' : 'open',
        task: a.task,
        owner,
        assignedToMe: isActionAssignedToUser(owner, currentUserName, selfAliases, currentUserEmail),
        requester: null,
        ...dueFields(a.due_hint, m.started_at, a.completed ? 'completed' : 'open'),
        projectTag: m.project_tag ?? null,
        createdAt: m.started_at ?? null,
        updatedAt: a.completed_at ?? m.ended_at ?? m.started_at ?? null,
        expiresAt: null,
        meetingId: m.id,
        actionId: a.id,
        meetingTitle: m.title,
        meetingApp: m.detected_app,
        meetingStartedAt: m.started_at,
        completedAt: a.completed_at ?? null,
        completionSource: a.completion_source ?? (a.completed ? 'manual' : null),
        completionEvidence: a.completion_evidence ?? null,
        completionApp: a.completion_app ?? null,
      });
    }
  }

  for (const ct of contextTasks) {
    const mappedStatus: UnifiedTaskItem['status'] =
      ct.status === 'suggested'
        ? 'suggested'
        : ct.status === 'completed'
          ? 'completed'
          : ct.status === 'dismissed'
            ? 'dismissed'
            : 'open';

    const owner = ct.owner || 'Ich';
    items.push({
      key: `ctx:${ct.id}`,
      origin: 'context',
      status: mappedStatus,
      task: ct.task,
      owner,
      assignedToMe:
        !ct.owner?.trim() ||
        isActionAssignedToUser(owner, currentUserName, [], currentUserEmail),
      requester: ct.requester ?? null,
      ...dueFields(ct.due_hint, ct.created_at, mappedStatus),
      projectTag: ct.project_tag ?? null,
      createdAt: ct.created_at ?? null,
      updatedAt: ct.updated_at ?? ct.created_at ?? null,
      expiresAt: ct.expires_at ?? null,
      contextTaskId: ct.id,
      sourceKind: ct.source_kind,
      sourceApp: ct.source_app,
      sourceWindowTitle: ct.source_window_title,
      sourceUrl: ct.source_url ?? null,
      evidenceQuote: ct.evidence_quote,
      rationale: ct.rationale,
      confidence: ct.confidence,
      direction: ct.direction,
      extractionMode: ct.extraction_mode,
      hasScreenshot: Boolean(ct.has_screenshot),
      completedAt: ct.completed_at ?? null,
      completionSource: ct.completion_source ?? (mappedStatus === 'completed' ? 'manual' : null),
      completionEvidence: ct.completion_evidence ?? null,
      completionApp: ct.completion_app ?? null,
    });
  }

  const statusRank = (s: UnifiedTaskItem['status']) => {
    if (s === 'suggested') return 0;
    if (s === 'open') return 1;
    if (s === 'completed') return 2;
    return 3;
  };

  items.sort((a, b) => {
    const rd = statusRank(a.status) - statusRank(b.status);
    if (rd !== 0) return rd;
    // Open tasks by due day, undated ones last and in the order below
    if (a.status === 'open' && a.dueDate !== b.dueDate) {
      if (a.dueDate === null) return 1;
      if (b.dueDate === null) return -1;
      return a.dueDate.localeCompare(b.dueDate);
    }
    const at = a.updatedAt || a.createdAt || '';
    const bt = b.updatedAt || b.createdAt || '';
    return bt.localeCompare(at);
  });

  return items;
}

export function filterUnifiedTasks(
  items: UnifiedTaskItem[],
  statusFilter: TaskStatusFilter,
  sourceFilter: TaskSourceFilter,
  query: string,
  assignedToMeOnly = false,
): UnifiedTaskItem[] {
  const q = query.trim().toLowerCase();
  return items.filter((item) => {
    if (assignedToMeOnly && !item.assignedToMe) return false;
    if (statusFilter !== 'all' && item.status !== statusFilter) return false;
    if (sourceFilter !== 'all' && item.origin !== sourceFilter) return false;
    if (!q) return true;
    const haystack = [
      item.task,
      item.owner,
      item.requester ?? '',
      item.dueHint ?? '',
      item.projectTag ?? '',
      item.meetingTitle ?? '',
      item.sourceApp ?? '',
      item.sourceWindowTitle ?? '',
      item.evidenceQuote ?? '',
      item.completionEvidence ?? '',
      item.completionApp ?? '',
    ]
      .join(' ')
      .toLowerCase();
    return haystack.includes(q);
  });
}

export function directionLabel(direction: string | undefined, lang: Language): string {
  switch (direction) {
    case 'self_commitment':
      return lang === 'de' ? 'Eigene Zusage' : 'Self-commitment';
    case 'direct_request_to_me':
      return lang === 'de' ? 'Direkte Anfrage' : 'Direct request';
    case 'assigned_to_me':
      return lang === 'de' ? 'Zugewiesen' : 'Assigned';
    case 'explicit_checklist':
      return lang === 'de' ? 'Checkliste' : 'Checklist';
    default:
      return direction ?? '';
  }
}

export function sourceKindLabel(kind: string | undefined, lang: Language): string {
  switch (kind) {
    case 'manual':
      return lang === 'de' ? 'Selbst angelegt' : 'Added by you';
    case 'email':
      return 'E-Mail';
    case 'chat':
      return 'Chat';
    case 'issue':
      return 'Ticket / PR';
    case 'doc':
      return lang === 'de' ? 'Notiz / Dokument' : 'Note / Doc';
    case 'dictation':
      return lang === 'de' ? 'Diktat' : 'Dictation';
    default:
      return kind ?? (lang === 'de' ? 'Kontext' : 'Context');
  }
}
