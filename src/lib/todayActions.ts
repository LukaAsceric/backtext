import type { ActionItem, Meeting } from '../types';
import { isOverdue, isUndatedHint, normalizeWords, resolveDueDate, toIsoDay } from './dueDate';

export interface TodayActionItemView {
  meetingId: string;
  meetingTitle: string;
  actionId: string;
  task: string;
  owner: string;
  dueHint: string | null;
  hasTodayDate: boolean;
  overdue: boolean;
}

const SELF_TOKENS = new Set(['ich', 'me', 'self', 'myself', 'selbst', 'mir', 'i']);
const GENERIC_NON_PERSON_TOKENS = new Set([
  'team',
  'alle',
  'all',
  'everyone',
  'unbekannt',
  'unknown',
  'tbd',
  'offen',
  'open',
  'none',
]);

/**
 * Returns `true` when an action item's `owner` refers to the current user — matching
 * self pronouns ("Ich", "Me", "Self") as well as the user's profile display name,
 * first name, or self-marked meeting participant aliases (including multi-owner strings
 * like `"Luka & Anna"` or `"Ich, Tobias"`).
 */
export function isActionAssignedToUser(
  owner: string | null | undefined,
  userDisplayName?: string | null,
  extraSelfNames: string[] = [],
  userEmail?: string | null,
): boolean {
  const trimmed = (owner ?? '').trim();
  if (!trimmed) return false;

  const fullSelfCandidates = new Set<string>();
  const firstNameCandidates = new Set<string>();

  const normalizedEmail = (userEmail ?? '').trim().toLowerCase();
  const emailCandidates: string[] = [];
  if (normalizedEmail && normalizedEmail.includes('@')) {
    fullSelfCandidates.add(normalizedEmail);
    const localPart = normalizedEmail.slice(0, normalizedEmail.indexOf('@'));
    if (localPart) {
      emailCandidates.push(localPart.replace(/[._-]+/g, ' '));
    }
  }

  for (const candidate of [userDisplayName, ...extraSelfNames, ...emailCandidates]) {
    const clean = (candidate ?? '').trim();
    if (!clean) continue;
    const words = normalizeWords(clean);
    if (words.length === 0) continue;
    const joined = words.join(' ');
    if (!GENERIC_NON_PERSON_TOKENS.has(joined)) {
      fullSelfCandidates.add(joined);
    }
    const first = words[0];
    if (first.length >= 2 && !GENERIC_NON_PERSON_TOKENS.has(first)) {
      firstNameCandidates.add(first);
    }
  }

  // Split multi-owner specifications like "Luka & Anna", "Ich, Tobias", "Luka / Team"
  const segments = trimmed
    .split(/[,;&+/|]|\band\b|\bund\b/i)
    .map((s) => s.trim())
    .filter(Boolean);

  for (const seg of segments) {
    if (normalizedEmail && seg.toLowerCase() === normalizedEmail) {
      return true;
    }
    const words = normalizeWords(seg);
    if (words.length === 0) continue;
    const joined = words.join(' ');

    if (SELF_TOKENS.has(joined) || words.some((w) => SELF_TOKENS.has(w))) {
      return true;
    }
    if (fullSelfCandidates.has(joined)) {
      return true;
    }
    if (words.some((w) => firstNameCandidates.has(w))) {
      return true;
    }
  }

  return false;
}

/**
 * Evaluates whether a `due_hint` is undated (show on Today) or resolves to today's calendar date.
 * Relative hints (`"Heute"`, `"Morgen"`, `"Freitag"`, etc.) are anchored to `meetingDate` when
 * provided (falling back to `now`), so yesterday's `"Morgen"` accurately lands on today and
 * older meetings' `"Heute"` / past weekdays do not stay stuck forever.
 */
export function evaluateActionDueForToday(
  dueHint: string | null | undefined,
  now: Date = new Date(),
  meetingDate?: Date | string | null,
): { include: boolean; hasTodayDate: boolean } {
  const due = resolveDueDate(dueHint, now, meetingDate);
  if (!due) {
    // Undated hints show on Today; any other text ("Nächster Sync", "KW 50") does not.
    const undated = isUndatedHint(dueHint);
    return { include: undated, hasTodayDate: false };
  }
  const matches = toIsoDay(due.date) === toIsoDay(now);
  return { include: matches, hasTodayDate: matches };
}

export function isActionDueTodayOrUndated(
  dueHint: string | null | undefined,
  now: Date = new Date(),
  meetingDate?: Date | string | null,
): boolean {
  return evaluateActionDueForToday(dueHint, now, meetingDate).include;
}

/**
 * Filters meetings' open action items down to tasks assigned to the current user that are
 * undated, due today or overdue (explicit dates only), in the order today, overdue, undated.
 */
export function filterTodayActionItems(
  meetings: Meeting[],
  userDisplayName?: string | null,
  now: Date = new Date(),
  limit = 8,
): TodayActionItemView[] {
  const datedToday: TodayActionItemView[] = [];
  const overdueItems: TodayActionItemView[] = [];
  const undated: TodayActionItemView[] = [];
  const sorted = [...meetings].sort((a, b) => b.started_at.localeCompare(a.started_at));

  for (const m of sorted) {
    const selfAliases = (m.participants ?? [])
      .filter((p) => p.is_self && p.display_name?.trim())
      .map((p) => p.display_name.trim());

    for (const act of (m.action_items ?? []) as ActionItem[]) {
      if (act.completed) continue;
      if (!isActionAssignedToUser(act.owner, userDisplayName, selfAliases)) continue;

      const dueEval = evaluateActionDueForToday(act.due_hint, now, m.started_at);
      const overdue = isOverdue(act.due_hint, now, m.started_at);
      if (!dueEval.include && !overdue) continue;

      const entry: TodayActionItemView = {
        meetingId: m.id,
        meetingTitle: m.title,
        actionId: act.id,
        task: act.task,
        owner: act.owner,
        dueHint: act.due_hint?.trim() || null,
        hasTodayDate: dueEval.hasTodayDate,
        overdue,
      };
      if (dueEval.hasTodayDate) {
        datedToday.push(entry);
      } else if (overdue) {
        overdueItems.push(entry);
      } else {
        undated.push(entry);
      }
    }
  }

  return [...datedToday, ...overdueItems, ...undated].slice(0, limit);
}
