import type { Language } from '../types';

type Phase = 'working' | 'done' | 'unchanged';

interface VoiceEditStatus {
  phase: Phase;
  label: string;
  /** Fits into the small center of the radial pop-up. */
  shortLabel: string;
}

/** Mirrors the statuses of `src-tauri/src/controller/voice_edit.rs`: [phase, de, en, short de]. */
const STATUSES: Record<string, [Phase, string, string, string]> = {
  'Bearbeite Auswahl…': ['working', 'Bearbeite Auswahl…', 'Editing selection…', 'Bearbeite…'],
  'Auswahl geändert': ['done', 'Auswahl geändert', 'Selection changed', 'Geändert'],
  'Auswahl zu lang': ['unchanged', 'Auswahl zu lang', 'Selection too long', 'Zu lang'],
  'Vertrauliche Daten erkannt': [
    'unchanged',
    'Vertrauliche Daten erkannt',
    'Sensitive data found',
    'Vertraulich',
  ],
  'Keine KI-Antwort': ['unchanged', 'Keine KI-Antwort', 'No AI answer', 'Ohne Antwort'],
  'Auswahl nicht mehr aktiv': [
    'unchanged',
    'Auswahl nicht mehr aktiv',
    'Selection no longer active',
    'Auswahl weg',
  ],
  'Andere App aktiv': ['unchanged', 'Andere App aktiv', 'Another app is active', 'Andere App'],
  'Bedienungshilfen prüfen': [
    'unchanged',
    'Bedienungshilfen prüfen',
    'Check Accessibility access',
    'Kein Zugriff',
  ],
  'Webseite nicht erkannt': [
    'unchanged',
    'Webseite nicht erkannt',
    'Website not recognized',
    'Unbekannt',
  ],
  'Prüfung fehlgeschlagen': ['unchanged', 'Prüfung fehlgeschlagen', 'Check failed', 'Ungeprüft'],
};

/** Returns `null` for every status that does not come from a voice edit. */
export function parseVoiceEditStatus(
  state: { active: boolean; status: string },
  lang: Language = 'de',
): VoiceEditStatus | null {
  if (state.active) return null;
  const [reason, suffix] = state.status.split(' · ');
  const known = STATUSES[reason];
  if (!known || (known[0] === 'unchanged') !== (suffix === 'nichts geändert')) return null;
  const [phase, de, en, shortLabel] = known;
  return { phase, label: lang === 'de' ? de : en, shortLabel };
}
