import type { Language } from '../types';

/**
 * Due hints (`"2027-01-06"`, `"Mittwoch"`, `"bis 4.12."`) resolved to local calendar days.
 * Never parses a bare `YYYY-MM-DD` through `new Date(string)`, which would mean UTC.
 */
export interface ResolvedDueDate {
  /** Local midnight. */
  date: Date;
  /** The hint carries its own day and month (only those can become overdue). */
  explicit: boolean;
}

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

export function normalizeWords(raw: string): string[] {
  return raw
    .toLowerCase()
    .replace(/[()[\]{}:;,.!?„“"'`]/g, ' ')
    .split(/\s+/)
    .map((w) => w.trim())
    .filter(Boolean);
}

function stripHint(hint: string | null | undefined): string {
  return (hint ?? '')
    .trim()
    .replace(/^[([]+|[)\]]+$/g, '')
    .trim()
    .toLowerCase();
}

/** No hint at all, or a placeholder such as `"offen"` or `"TBD"`. */
export function isUndatedHint(hint: string | null | undefined): boolean {
  const clean = stripHint(hint);
  return !clean || UNDATED_PLACEHOLDERS.has(clean);
}

function toLocalDayStart(dt: Date): Date {
  return new Date(dt.getFullYear(), dt.getMonth(), dt.getDate());
}

function addLocalDays(dt: Date, days: number): Date {
  return new Date(dt.getFullYear(), dt.getMonth(), dt.getDate() + days);
}

/** `null` for days that do not exist, such as 30 February. */
function calendarDay(year: number, month: number, day: number): ResolvedDueDate | null {
  const date = new Date(year, month - 1, day);
  if (date.getMonth() !== month - 1 || date.getDate() !== day) return null;
  return { date, explicit: true };
}

/**
 * A date written without a year is the first such day from 30 days before its anchor on: a
 * deadline lies ahead, or only shortly behind.
 */
function explicitDay(
  yearRaw: string | undefined,
  month: number,
  day: number,
  anchor: Date,
): ResolvedDueDate | null {
  if (yearRaw) {
    const year = yearRaw.length === 2 ? 2000 + Number(yearRaw) : Number(yearRaw);
    return calendarDay(year, month, day);
  }
  const earliest = addLocalDays(anchor, -30);
  // Eight years reach the next 29 February even across a century without one
  for (let offset = 0; offset <= 8; offset += 1) {
    const candidate = calendarDay(earliest.getFullYear() + offset, month, day);
    if (candidate && candidate.date >= earliest) return candidate;
  }
  return null;
}

const DATE_CONTEXT_WORDS = new Set([
  ...Object.keys(FULL_WEEKDAY_MAP),
  ...Object.keys(SHORT_DE_WEEKDAY_MAP),
  ...['bis', 'spätestens', 'spaetestens', 'ende', 'am', 'zum', 'den', 'ab', 'um', 'uhr'],
  ...['due', 'by', 'until', 'on', 'at', 'latest', 'the', 'eod', 'eob', 'fällig', 'frist', 'deadline'],
]);

/** "10", "14:30", "14.30uhr", "5pm". */
const CLOCK_TIME = /^\d{1,2}(?:[:.]\d{2})?(?:uhr|h|am|pm)?$/;

/**
 * "2.4" or "2/4" may be a version or a chapter. Without a year or a trailing dot it counts as a
 * date only if everything around it is about dates.
 */
function hasOnlyDateContext(hint: string, pair: string): boolean {
  return hint
    .replace(pair, ' ')
    .split(/[\s,;()–-]+/)
    .map((word) => word.replace(/\.+$/, ''))
    .every((word) => !word || DATE_CONTEXT_WORDS.has(word) || CLOCK_TIME.test(word));
}

/**
 * Resolves a due hint to a calendar day. Relative hints (`"Heute"`, `"Freitag"`) count from
 * `anchor` (meeting start or task creation), falling back to `now`.
 */
export function resolveDueDate(
  hint: string | null | undefined,
  now: Date,
  anchor?: Date | string | null,
): ResolvedDueDate | null {
  if (isUndatedHint(hint)) return null;
  const clean = stripHint(hint);

  const parsedAnchor = anchor ? new Date(anchor) : now;
  const base = toLocalDayStart(Number.isNaN(parsedAnchor.getTime()) ? now : parsedAnchor);
  const relative = (days: number): ResolvedDueDate => ({
    date: addLocalDays(base, days),
    explicit: false,
  });

  // 1. ISO date: YYYY-MM-DD (or YYYY/MM/DD)
  const iso = clean.match(/\b(\d{4})[-/](\d{1,2})[-/](\d{1,2})\b/);
  if (iso) return calendarDay(Number(iso[1]), Number(iso[2]), Number(iso[3]));

  // 2. German/European dotted date: DD.MM.YYYY, DD.MM.YY, or DD.MM(.)
  const eu = clean.match(/\b(\d{1,2})\.(\d{1,2})(?:\.(\d{2,4}))?\.?(?!\d)/);
  // A two-digit year before last year is no deadline but a version number ("1.9.20")
  const isVersion = eu?.[3]?.length === 2 && 2000 + Number(eu[3]) < base.getFullYear() - 1;
  if (eu && !isVersion && (eu[3] || eu[0].endsWith('.') || hasOnlyDateContext(clean, eu[0]))) {
    const d = Number(eu[1]);
    const m = Number(eu[2]);
    if (m >= 1 && m <= 12 && d >= 1 && d <= 31) return explicitDay(eu[3], m, d, base);
  }

  // 3. Slash date: DD/MM/YYYY or MM/DD/YYYY (when year or day/month present)
  const slash = clean.match(/\b(\d{1,2})\/(\d{1,2})(?:\/(\d{2,4}))?\b\.?/);
  if (slash && (slash[3] || slash[0].endsWith('.') || hasOnlyDateContext(clean, slash[0]))) {
    const a = Number(slash[1]);
    const b = Number(slash[2]);
    const isUsOrder = b > 12 && a <= 12;
    return explicitDay(slash[3], isUsOrder ? a : b, isUsOrder ? b : a, base);
  }

  // 4. Named month date: "4. Dezember", "04 Dez 2026", "Dec 4", "December 4, 2026"
  const dayFirst = clean.match(/\b(\d{1,2})\.?\s+([a-zäöüß]+)(?:[\s,]+(\d{4}))?\b/i);
  if (dayFirst && MONTH_MAP[dayFirst[2]]) {
    return explicitDay(dayFirst[3], MONTH_MAP[dayFirst[2]], Number(dayFirst[1]), base);
  }
  const monthFirst = clean.match(
    /\b([a-zäöüß]+)\.?\s+(\d{1,2})(?:st|nd|rd|th)?(?:[\s,]+(\d{4}))?\b/i,
  );
  if (monthFirst && MONTH_MAP[monthFirst[1]]) {
    return explicitDay(monthFirst[3], MONTH_MAP[monthFirst[1]], Number(monthFirst[2]), base);
  }

  // 5. Relative day words (check "übermorgen" before "morgen" — use Unicode-safe token check!)
  const tokens = normalizeWords(clean);
  if (
    tokens.includes('übermorgen') ||
    tokens.includes('uebermorgen') ||
    clean.includes('day after tomorrow')
  ) {
    return relative(2);
  }
  if (tokens.includes('morgen') || tokens.includes('tomorrow')) return relative(1);
  if (tokens.includes('gestern') || tokens.includes('yesterday')) return relative(-1);
  if (
    tokens.some((tok) =>
      ['heute', 'today', 'eod', 'eob', 'sofort', 'asap', 'jetzt'].includes(tok),
    ) ||
    clean.includes('end of day') ||
    clean.includes('so bald wie möglich') ||
    clean.includes('so schnell wie möglich')
  ) {
    return relative(0);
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
      let delta = (targetWeekday - base.getDay() + 7) % 7;
      if (isExplicitNext && delta === 0) delta = 7;
      return relative(delta);
    }
  }

  // 7. Anything else ("Nächste Woche", "Nächster Sync", "KW 50", "Q1") stays text.
  return null;
}

export function toIsoDay(date: Date): string {
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${date.getFullYear()}-${month}-${day}`;
}

export function isOverdue(
  hint: string | null | undefined,
  now: Date,
  anchor?: Date | string | null,
): boolean {
  const due = resolveDueDate(hint, now, anchor);
  return Boolean(due?.explicit && due.date < toLocalDayStart(now));
}

export function formatDueDate(date: Date, now: Date, lang: Language): string {
  const day = toIsoDay(date);
  if (day === toIsoDay(now)) return lang === 'de' ? 'Heute' : 'Today';
  if (day === toIsoDay(addLocalDays(now, 1))) return lang === 'de' ? 'Morgen' : 'Tomorrow';
  if (day === toIsoDay(addLocalDays(now, -1))) return lang === 'de' ? 'Gestern' : 'Yesterday';
  return new Intl.DateTimeFormat(lang === 'de' ? 'de-DE' : 'en-US', {
    weekday: 'short',
    day: 'numeric',
    month: 'short',
    ...(date.getFullYear() === now.getFullYear() ? {} : { year: 'numeric' }),
  }).format(date);
}

/** What to show for a hint: the resolved date, or the hint itself if it names no day. */
export function formatDueHint(
  hint: string | null | undefined,
  now: Date,
  lang: Language,
  anchor?: Date | string | null,
): string | null {
  const due = resolveDueDate(hint, now, anchor);
  if (due) return formatDueDate(due.date, now, lang);
  return hint?.trim() || null;
}
