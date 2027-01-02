import type { Language, LiveAssistState, ScreenShareState } from '../types';

export interface AnswerLine {
  text: string;
  /** Where the statement comes from. `general` is not backed by any meeting. */
  origin: 'meeting' | 'source' | 'general' | null;
  /** Title of the earlier meeting for `source`. */
  label: string;
}

export interface ParsedAnswer {
  question: string;
  answer: AnswerLine | null;
  points: AnswerLine[];
  followUp: string;
}

const TAG = /\s*\[(T|A|Q\d+)\]\s*/g;

/** Splits off the source tags. Anything without a known source counts as general knowledge. */
function parseLine(raw: string, sources: LiveAssistState['sources'], complete: boolean): AnswerLine {
  const tags = [...raw.matchAll(TAG)].map((m) => m[1]);
  // A tag that is still arriving must not flash up as text.
  const text = raw.replace(TAG, ' ').replace(/\s*\[[A-Z]?\d*$/, '').replace(/\s+([.,!?])/g, '$1').trim();
  const labels = tags.flatMap((tag) => sources.find((s) => s.tag === tag)?.label ?? []);
  if (tags.includes('A') || (complete && !tags.includes('T') && labels.length === 0)) {
    return { text, origin: 'general', label: '' };
  }
  if (labels.length > 0) return { text, origin: 'source', label: [...new Set(labels)].join(' · ') };
  return { text, origin: tags.includes('T') ? 'meeting' : null, label: '' };
}

/** Reads the line format that the answer prompt asks for. It also works while text still arrives. */
export function parseAnswer(
  text: string,
  sources: LiveAssistState['sources'],
  done: boolean,
): ParsedAnswer {
  const out: ParsedAnswer = { question: '', answer: null, points: [], followUp: '' };
  const lines = text
    .split('\n')
    .map((l) => l.replace(/\*\*/g, '').trim())
    .filter(Boolean);
  const loose: string[] = [];
  lines.forEach((line, i) => {
    const complete = done || i < lines.length - 1;
    const field = /^(FRAGE|ANTWORT|RÜCKFRAGE):\s*(.*)$/.exec(line);
    if (field?.[1] === 'FRAGE') out.question = field[2];
    else if (field?.[1] === 'ANTWORT') out.answer = parseLine(field[2], sources, complete);
    else if (field) out.followUp = field[2];
    else if (/^[-•]\s*/.test(line)) {
      out.points.push(parseLine(line.replace(/^[-•]\s*/, ''), sources, complete));
    } else loose.push(line);
  });
  if (!out.answer && loose.length > 0 && (done || lines.length > 1)) {
    out.answer = parseLine(loose.join(' '), sources, done);
  }
  return out;
}

const KEY_SYMBOLS: Record<string, string> = {
  Alt: '⌥',
  Option: '⌥',
  Shift: '⇧',
  Control: '⌃',
  Ctrl: '⌃',
  Command: '⌘',
  Cmd: '⌘',
  Super: '⌘',
  CommandOrControl: '⌘',
};

export function formatKeyCombo(spec: string, lang: Language): string {
  return spec
    .split('+')
    .map((k) => KEY_SYMBOLS[k] ?? (k === 'Space' ? (lang === 'de' ? 'Leertaste' : 'Space') : k))
    .join(' ');
}

export function shareBlockText(blocked: ScreenShareState, lang: Language): string {
  if (blocked === 'sharing') {
    return lang === 'de'
      ? 'Ausgeblendet, solange du deinen Bildschirm teilst.'
      : 'Hidden while you share your screen.';
  }
  return lang === 'de'
    ? 'Ausgeblendet, weil backtext nicht erkennen kann, ob du deinen Bildschirm teilst. Prüfe die Berechtigungen für Bildschirmaufnahme und Bedienungshilfen.'
    : 'Hidden, because backtext cannot tell whether you share your screen. Check the screen recording and accessibility permissions.';
}
