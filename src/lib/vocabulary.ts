import type { Language } from '../types';

/** Mirrors the limits in `crates/backtext-core/src/dictation.rs`. */
export const MAX_VOCABULARY_ENTRIES = 300;
const MIN_TERM_CHARS = 2;
const MAX_TERM_CHARS = 50;
const MAX_TERM_WORDS = 6;

/** Returns a user-facing message when `raw` is not a valid dictionary term. */
export function vocabularyTermError(raw: string, lang: Language): string | null {
  const term = raw.trim().replace(/\s+/g, ' ');
  const chars = [...term].length;
  if (chars < MIN_TERM_CHARS || chars > MAX_TERM_CHARS) {
    return lang === 'de'
      ? `Begriffe brauchen ${MIN_TERM_CHARS} bis ${MAX_TERM_CHARS} Zeichen.`
      : `Terms need ${MIN_TERM_CHARS} to ${MAX_TERM_CHARS} characters.`;
  }
  if (term.split(' ').length > MAX_TERM_WORDS) {
    return lang === 'de'
      ? `Begriffe dürfen höchstens ${MAX_TERM_WORDS} Wörter haben.`
      : `Terms can have at most ${MAX_TERM_WORDS} words.`;
  }
  return null;
}

/** Splits a comma-separated misspelling input. */
export function parseMisspellings(raw: string): string[] {
  return raw
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
}
