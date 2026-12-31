import type { ActionItem, Meeting } from '../types';

export interface TodayActionItemView {
  meetingId: string;
  meetingTitle: string;
  actionId: string;
  task: string;
  owner: string;
  dueHint: string | null;
  hasTodayDate: boolean;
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

const UNDATED_PLACEHOLDERS = new Set([
  'offen',
  'open',
  'tbd',
  'tba',
  'keins',
  'kein datum',
  'ohne frist',
  'ohne datum',
  'no date',
  'none',
  'n/a',
  '-',
  '–',
  '—',
]);

const MONTH_MAP: Record<string, number> = {
  jan: 1,
  januar: 1,
  january: 1,
  feb: 2,
  februar: 2,
  february: 2,
  mar: 3,
  mär: 3,
  maer: 3,
  märz: 3,
  maerz: 3,
  march: 3,
  apr: 4,
  april: 4,
  mai: 5,
  may: 5,
  jun: 6,
  juni: 6,
  june: 6,
  jul: 7,
  juli: 7,
  july: 7,
  aug: 8,
  august: 8,
  sep: 9,
  sept: 9,
  september: 9,
  okt: 10,
  oct: 10,
  oktober: 10,
  october: 10,
  nov: 11,
  november: 11,
  dez: 12,
  dec: 12,
  dezember: 12,
  december: 12,
};

const FULL_WEEKDAY_MAP: Record<string, number> = {
  sonntag: 0,
  sunday: 0,
  sun: 0,
  montag: 1,
  monday: 1,
  mon: 1,
  dienstag: 2,
  tuesday: 2,
  tue: 2,
  tues: 2,
  mittwoch: 3,
  wednesday: 3,
  wed: 3,
  donnerstag: 4,
  thursday: 4,
  thu: 4,
  thur: 4,
  thurs: 4,
  freitag: 5,
  friday: 5,
  fri: 5,
  samstag: 6,
  sonnabend: 6,
  saturday: 6,
  sat: 6,
};

const SHORT_DE_WEEKDAY_MAP: Record<string, number> = {
  so: 0,
  mo: 1,
  di: 2,
  mi: 3,
  do: 4,
  fr: 5,
  sa: 6,
};

const WEEKDAY_PREFIX_WORDS = new Set([
  'bis',
  'am',
  'ab',
  'by',
  'on',
  'diesen',
  'diesem',
  'nächsten',
  'naechsten',
  'kommenden',
  'next',
  'this',
]);

function normalizeWords(raw: string): string[] {
  return raw
    .toLowerCase()
    .replace(/[()[\]{}:;,.!?„“"'`]/g, ' ')
    .split(/\s+/)
    .map((w) => w.trim())
    .filter(Boolean);
}

function toLocalDayStart(dt: Date): Date {
  return new Date(dt.getFullYear(), dt.getMonth(), dt.getDate());
}

function isSameLocalDay(a: Date, b: Date): boolean {
  return (
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate()
  );
}

function addLocalDays(dt: Date, days: number): Date {
  return new Date(dt.getFullYear(), dt.getMonth(), dt.getDate() + days);
}

function parseAnchorDate(
  meetingDate: Date | string | null | undefined,
  fallbackNow: Date,
): Date {
  if (!meetingDate) return toLocalDayStart(fallbackNow);
  const parsed = meetingDate instanceof Date ? meetingDate : new Date(meetingDate);
  if (Number.isNaN(parsed.getTime())) return toLocalDayStart(fallbackNow);
  return toLocalDayStart(parsed);
}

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
  const raw = (dueHint ?? '').trim();
  if (!raw) {
    return { include: true, hasTodayDate: false };
  }

  const clean = raw
    .replace(/^[([]+|[)\]]+$/g, '')
    .trim()
    .toLowerCase();

  if (!clean || UNDATED_PLACEHOLDERS.has(clean)) {
    return { include: true, hasTodayDate: false };
  }

  const today = toLocalDayStart(now);
  const anchor = parseAnchorDate(meetingDate, now);

  // 1. ISO date: YYYY-MM-DD (or YYYY/MM/DD)
  const isoMatch = clean.match(/\b(\d{4})[-/](\d{1,2})[-/](\d{1,2})\b/);
  if (isoMatch) {
    const y = Number(isoMatch[1]);
    const m = Number(isoMatch[2]);
    const d = Number(isoMatch[3]);
    const matches =
      y === today.getFullYear() && m === today.getMonth() + 1 && d === today.getDate();
    return { include: matches, hasTodayDate: matches };
  }

  // 2. German/European dotted date: DD.MM.YYYY, DD.MM.YY, or DD.MM(.)
  const euDateMatch = clean.match(/\b(\d{1,2})\.(\d{1,2})(?:\.(\d{2,4}))?\.?(?!\d)/);
  if (euDateMatch) {
    const d = Number(euDateMatch[1]);
    const m = Number(euDateMatch[2]);
    const yRaw = euDateMatch[3];
    if (m >= 1 && m <= 12 && d >= 1 && d <= 31) {
      const y = yRaw
        ? yRaw.length === 2
          ? 2000 + Number(yRaw)
          : Number(yRaw)
        : today.getFullYear();
      const matches =
        y === today.getFullYear() && m === today.getMonth() + 1 && d === today.getDate();
      return { include: matches, hasTodayDate: matches };
    }
  }

  // 3. Slash date: DD/MM/YYYY or MM/DD/YYYY (when year or day/month present)
  const slashMatch = clean.match(/\b(\d{1,2})\/(\d{1,2})(?:\/(\d{2,4}))?\b/);
  if (slashMatch) {
    const a = Number(slashMatch[1]);
    const b = Number(slashMatch[2]);
    const yRaw = slashMatch[3];
    const y = yRaw
      ? yRaw.length === 2
        ? 2000 + Number(yRaw)
        : Number(yRaw)
      : today.getFullYear();
    if (y !== today.getFullYear()) {
      return { include: false, hasTodayDate: false };
    }
    const isUsOrder = b > 12 && a <= 12;
    const d = isUsOrder ? b : a;
    const m = isUsOrder ? a : b;
    const matches = m === today.getMonth() + 1 && d === today.getDate();
    return { include: matches, hasTodayDate: matches };
  }

  // 4. Named month date: "4. Dezember", "04 Dez 2026", "Dec 4", "December 4, 2026"
  const dayFirstMonth = clean.match(
    /\b(\d{1,2})\.?\s+([a-zäöüß]+)(?:[\s,]+(\d{4}))?\b/i,
  );
  if (dayFirstMonth && MONTH_MAP[dayFirstMonth[2]]) {
    const d = Number(dayFirstMonth[1]);
    const m = MONTH_MAP[dayFirstMonth[2]];
    const y = dayFirstMonth[3] ? Number(dayFirstMonth[3]) : today.getFullYear();
    const matches =
      y === today.getFullYear() && m === today.getMonth() + 1 && d === today.getDate();
    return { include: matches, hasTodayDate: matches };
  }

  const monthFirstDay = clean.match(
    /\b([a-zäöüß]+)\.?\s+(\d{1,2})(?:st|nd|rd|th)?(?:[\s,]+(\d{4}))?\b/i,
  );
  if (monthFirstDay && MONTH_MAP[monthFirstDay[1]]) {
    const m = MONTH_MAP[monthFirstDay[1]];
    const d = Number(monthFirstDay[2]);
    const y = monthFirstDay[3] ? Number(monthFirstDay[3]) : today.getFullYear();
    const matches =
      y === today.getFullYear() && m === today.getMonth() + 1 && d === today.getDate();
    return { include: matches, hasTodayDate: matches };
  }

  // 5. Relative day words (check "übermorgen" before "morgen" — use Unicode-safe token check!)
  const tokens = normalizeWords(clean);
  if (
    tokens.includes('übermorgen') ||
    tokens.includes('uebermorgen') ||
    clean.includes('day after tomorrow')
  ) {
    const matches = isSameLocalDay(addLocalDays(anchor, 2), today);
    return { include: matches, hasTodayDate: matches };
  }
  if (tokens.includes('morgen') || tokens.includes('tomorrow')) {
    const matches = isSameLocalDay(addLocalDays(anchor, 1), today);
    return { include: matches, hasTodayDate: matches };
  }
  if (tokens.includes('gestern') || tokens.includes('yesterday')) {
    const matches = isSameLocalDay(addLocalDays(anchor, -1), today);
    return { include: matches, hasTodayDate: matches };
  }
  if (
    tokens.some((tok) =>
      ['heute', 'today', 'eod', 'eob', 'sofort', 'asap', 'jetzt'].includes(tok),
    ) ||
    clean.includes('end of day') ||
    clean.includes('so bald wie möglich') ||
    clean.includes('so schnell wie möglich')
  ) {
    const matches = isSameLocalDay(anchor, today);
    return { include: matches, hasTodayDate: matches };
  }

  // 6. Explicit weekday names (e.g. "Freitag", "bis Mittwoch", "next Friday", "bis Do.")
  const isExplicitNext = tokens.some(
    (tok) =>
      tok === 'next' ||
      tok.startsWith('nächst') ||
      tok.startsWith('naechst') ||
      tok.startsWith('kommend'),
  );
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    let targetWeekday: number | undefined;
    if (Object.prototype.hasOwnProperty.call(FULL_WEEKDAY_MAP, tok)) {
      targetWeekday = FULL_WEEKDAY_MAP[tok];
    } else if (
      Object.prototype.hasOwnProperty.call(SHORT_DE_WEEKDAY_MAP, tok) &&
      (tokens.length === 1 ||
        (i > 0 && WEEKDAY_PREFIX_WORDS.has(tokens[i - 1])) ||
        (tokens.length === 2 && /^\d{1,2}(:\d{2})?$/.test(tokens[1 - i])))
    ) {
      targetWeekday = SHORT_DE_WEEKDAY_MAP[tok];
    }
    if (targetWeekday !== undefined) {
      let delta = (targetWeekday - anchor.getDay() + 7) % 7;
      if (isExplicitNext && delta === 0) {
        delta = 7;
      }
      const resolved = addLocalDays(anchor, delta);
      const matches = isSameLocalDay(resolved, today);
      return { include: matches, hasTodayDate: matches };
    }
  }

  // 7. Any other non-empty deadline hint (e.g. "Nächste Woche", "Nächster Sync", "KW 50", "Q1")
  // does not fall specifically on today.
  return { include: false, hasTodayDate: false };
}

export function isActionDueTodayOrUndated(
  dueHint: string | null | undefined,
  now: Date = new Date(),
  meetingDate?: Date | string | null,
): boolean {
  return evaluateActionDueForToday(dueHint, now, meetingDate).include;
}

/**
 * Filters meetings' open action items down to tasks assigned to the current user that
 * are either undated or due specifically today, prioritizing items explicitly due today first.
 */
export function filterTodayActionItems(
  meetings: Meeting[],
  userDisplayName?: string | null,
  now: Date = new Date(),
  limit = 8,
): TodayActionItemView[] {
  const datedToday: TodayActionItemView[] = [];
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
      if (!dueEval.include) continue;

      const entry: TodayActionItemView = {
        meetingId: m.id,
        meetingTitle: m.title,
        actionId: act.id,
        task: act.task,
        owner: act.owner,
        dueHint: act.due_hint?.trim() || null,
        hasTodayDate: dueEval.hasTodayDate,
      };
      if (dueEval.hasTodayDate) {
        datedToday.push(entry);
      } else {
        undated.push(entry);
      }
    }
  }

  return [...datedToday, ...undated].slice(0, limit);
}
