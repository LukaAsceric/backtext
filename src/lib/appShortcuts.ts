import type { Language } from '../types';
import type { GuideNavKey } from '../components/SetupGuide';

/** Sidebar order — the index + 1 is the digit used with Cmd. */
export const NAV_SHORTCUT_ORDER: GuideNavKey[] = [
  'today',
  'tasks',
  'meetings',
  'context',
  'people',
  'recipes',
  'personalization',
];

export const MEETING_TAB_ORDER = ['notes', 'enhanced', 'transcript', 'slides', 'cheatsheet'] as const;
export type MeetingTabKey = (typeof MEETING_TAB_ORDER)[number];

export type AppShortcutAction =
  | { type: 'navigate'; nav: GuideNavKey }
  | { type: 'meeting-tab'; tab: MeetingTabKey }
  | { type: 'new-meeting' }
  | { type: 'stop-meeting' }
  | { type: 'focus-search' }
  | { type: 'search-settings' }
  | { type: 'search-all' }
  | { type: 'toggle-sidebar' }
  | { type: 'toggle-help' }
  | { type: 'move-row'; delta: 1 | -1; viaArrow: boolean }
  | { type: 'toggle-task' };

type ShortcutKeyEvent = Pick<
  KeyboardEvent,
  'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'key' | 'code'
>;

/**
 * Maps a key event to an in-app action. Plain keys (J/K/E/?) never fire while typing.
 * Digits match `code`, because Option+digit yields special characters on macOS layouts.
 */
export function resolveAppShortcut(e: ShortcutKeyEvent, typing: boolean): AppShortcutAction | null {
  const key = e.key.toLowerCase();

  if (e.metaKey && e.ctrlKey) {
    return key === 's' && !e.altKey && !e.shiftKey ? { type: 'toggle-sidebar' } : null;
  }

  if (e.metaKey || e.ctrlKey) {
    const digit = /^Digit([1-9])$/.exec(e.code)?.[1];
    // "/" needs Shift on German keyboards, so Shift is deliberately ignored here.
    if (key === '/' && !e.altKey) return { type: 'toggle-help' };
    if (e.shiftKey) {
      if (e.altKey) return null;
      if (key === 'e') return { type: 'stop-meeting' };
      if (key === 'p') return { type: 'search-settings' };
      if (key === 'f') return { type: 'search-all' };
      return null;
    }
    if (digit) {
      const index = Number(digit) - 1;
      if (e.altKey) {
        const tab = MEETING_TAB_ORDER[index];
        return tab ? { type: 'meeting-tab', tab } : null;
      }
      const nav = NAV_SHORTCUT_ORDER[index];
      return nav ? { type: 'navigate', nav } : null;
    }
    if (e.altKey) return null;
    if (key === ',') return { type: 'navigate', nav: 'settings' };
    if (key === 'n') return { type: 'new-meeting' };
    if (key === 'f') return { type: 'focus-search' };
    return null;
  }

  if (e.altKey || typing) return null;
  if (e.key === '?') return { type: 'toggle-help' };
  if (e.shiftKey) return null;
  if (key === 'j') return { type: 'move-row', delta: 1, viaArrow: false };
  if (key === 'k') return { type: 'move-row', delta: -1, viaArrow: false };
  if (key === 'arrowdown') return { type: 'move-row', delta: 1, viaArrow: true };
  if (key === 'arrowup') return { type: 'move-row', delta: -1, viaArrow: true };
  if (key === 'e') return { type: 'toggle-task' };
  return null;
}

const NON_TEXT_INPUT_TYPES = new Set(['checkbox', 'radio', 'button', 'submit', 'range', 'color', 'file']);

export function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLInputElement) return !NON_TEXT_INPUT_TYPES.has(target.type);
  return (
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    target.isContentEditable ||
    target.closest('[contenteditable="true"]') !== null
  );
}

export function navShortcutLabel(nav: GuideNavKey): string {
  if (nav === 'settings') return '⌘,';
  return `⌘${NAV_SHORTCUT_ORDER.indexOf(nav) + 1}`;
}

export interface ShortcutHelpGroup {
  title: string;
  items: Array<{ label: string; keys: string[] }>;
}

export function getShortcutHelp(lang: Language): ShortcutHelpGroup[] {
  const de = lang === 'de';
  return [
    {
      title: de ? 'Navigation' : 'Navigation',
      items: [
        { label: de ? 'Heute' : 'Today', keys: ['⌘1'] },
        { label: de ? 'Aufgaben' : 'Tasks', keys: ['⌘2'] },
        { label: 'Meetings', keys: ['⌘3'] },
        { label: de ? 'Kontext-Gedächtnis' : 'Context Memory', keys: ['⌘4'] },
        { label: de ? 'Kontakte' : 'Contacts', keys: ['⌘5'] },
        { label: 'Recipes & Templates', keys: ['⌘6'] },
        { label: de ? 'Personalisierung' : 'Personalization', keys: ['⌘7'] },
        { label: de ? 'Einstellungen' : 'Settings', keys: ['⌘,'] },
      ],
    },
    {
      title: 'Meetings',
      items: [
        { label: de ? 'Neue Aufnahme starten' : 'Start new recording', keys: ['⌘N'] },
        { label: de ? 'Aufnahme beenden' : 'Stop recording', keys: ['⇧⌘E'] },
        {
          label: de
            ? 'Notizen, KI-Notizen, Transkript, Captures, Spickzettel'
            : 'Notes, AI notes, transcript, captures, cheat sheet',
          keys: ['⌥⌘1', '–', '5'],
        },
      ],
    },
    {
      title: de ? 'Listen' : 'Lists',
      items: [
        { label: de ? 'Nächster / voriger Eintrag' : 'Next / previous item', keys: ['J', 'K'] },
        { label: de ? 'Öffnen' : 'Open', keys: ['↩'] },
        { label: de ? 'Aufgabe abhaken' : 'Complete task', keys: ['E'] },
        { label: de ? 'Suchen' : 'Search', keys: ['⌘F'] },
      ],
    },
    {
      title: de ? 'Allgemein' : 'General',
      items: [
        { label: de ? 'Alles durchsuchen' : 'Search everything', keys: ['⇧⌘F'] },
        { label: de ? 'Einstellungen durchsuchen' : 'Search settings', keys: ['⇧⌘P'] },
        { label: de ? 'KI-Chat' : 'AI chat', keys: ['⌘K'] },
        { label: de ? 'Seitenleiste' : 'Sidebar', keys: ['⌃⌘S'] },
        { label: de ? 'Größer / kleiner / 100 %' : 'Zoom in / out / 100 %', keys: ['⌘+', '⌘−', '⌘0'] },
        { label: de ? 'Diese Übersicht' : 'This overview', keys: ['?', '⌘/'] },
      ],
    },
  ];
}
