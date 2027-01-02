import type { Language } from '../types';

interface DictationError {
  label: string;
  /** Fits into the small center of the radial pop-up. */
  shortLabel: string;
}

/** Names the reason of a failed dictation (statuses of `src-tauri/src/controller/dictation.rs`). */
export function parseDictationError(
  state: { active: boolean; status: string },
  lang: Language = 'de',
): DictationError | null {
  if (state.active) return null;
  const { status } = state;
  const pick = (de: string, en: string, shortLabel: string) => ({
    label: lang === 'de' ? de : en,
    shortLabel,
  });
  if (status.startsWith('STT-Fehler')) {
    return pick('Spracherkennung ausgefallen', 'Speech recognition failed', 'Ausgefallen');
  }
  if (status.includes('Keine Sprache')) {
    return pick('Keine Sprache erkannt', 'No speech detected', 'Keine Sprache');
  }
  return status.includes('Fehler') ? pick('Fehler', 'Error', 'Fehler') : null;
}
