import React, { useEffect, useRef } from 'react';
import { X } from 'lucide-react';
import type { Language } from '../types';
import type { GuideNavKey } from './SetupGuide';
import { getShortcutHelp, isTypingTarget, resolveAppShortcut } from '../lib/appShortcuts';

interface AppShortcutsProps {
  lang: Language;
  helpOpen: boolean;
  onHelpOpenChange: (open: boolean) => void;
  onNavigate: (nav: GuideNavKey) => void;
  onNewMeeting: () => void;
  onStopMeeting: () => void;
  onToggleSidebar: () => void;
  onSearchSettings: () => void;
  onSearchAll: () => void;
  /** Called when a shortcut moves the user to the page behind the chat sheet. */
  onLeaveChat: () => void;
}

const ROW_SELECTOR = [
  '.today-meeting-row',
  '.today-action-row',
  '.tasks-row',
  '.meeting-list-card',
  '.contacts-company-header',
  '.studio-list-item',
]
  .map((s) => `main ${s}`)
  .join(', ');

const SEARCH_SELECTOR = 'main input[id$="search-input"]';
const BLOCKING_SELECTOR = '[aria-modal="true"], [role="dialog"], .hover-backdrop';

function focusRow(row: HTMLElement): void {
  if (row.tabIndex < 0) row.tabIndex = -1;
  row.focus();
  row.scrollIntoView?.({ block: 'nearest' });
}

/** Moves focus through the visible list. Returns false when the key should keep its default. */
function moveRow(delta: 1 | -1, viaArrow: boolean): boolean {
  const rows = Array.from(document.querySelectorAll<HTMLElement>(ROW_SELECTOR));
  if (rows.length === 0) return false;
  const active = document.activeElement;
  const current = rows.findIndex((row) => row === active || row.contains(active));
  // Arrow keys keep scrolling the page until the user is actually inside a list
  if (viaArrow && current < 0) return false;
  if (current >= 0) {
    focusRow(rows[Math.min(rows.length - 1, Math.max(0, current + delta))]);
  } else {
    focusRow(rows.find((row) => row.matches('.active, .selected')) ?? rows[0]);
  }
  return true;
}

function toggleFocusedTask(): boolean {
  const row = document.activeElement?.closest('.tasks-row, .today-action-row');
  const check = row?.querySelector<HTMLButtonElement>('.today-action-check');
  if (!check || check.disabled) return false;
  check.click();
  return true;
}

function focusSearch(): void {
  const focusField = () => {
    const field = document.querySelector<HTMLInputElement>(SEARCH_SELECTOR);
    field?.focus();
    field?.select();
    return Boolean(field);
  };
  if (focusField()) return;
  // The meeting search lives in the collapsible list pane: open it first
  const toggle = document.querySelector<HTMLButtonElement>('#toggle-meeting-list-btn');
  if (toggle) {
    toggle.click();
    window.setTimeout(focusField, 0);
    return;
  }
  document.querySelector<HTMLButtonElement>('#settings-search-btn')?.click();
}

export const AppShortcuts: React.FC<AppShortcutsProps> = (props) => {
  const { lang, helpOpen, onHelpOpenChange } = props;
  const propsRef = useRef(props);
  useEffect(() => {
    propsRef.current = props;
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      if (document.querySelector('.shortcut-recorder-live')) return;
      const p = propsRef.current;

      if (e.key === 'Escape') {
        if (p.helpOpen) {
          e.preventDefault();
          p.onHelpOpenChange(false);
        } else if (e.target instanceof HTMLInputElement && e.target.matches(SEARCH_SELECTOR)) {
          e.target.blur();
        }
        return;
      }

      // ↓ in a search field jumps straight into the results
      if (
        e.key === 'ArrowDown' &&
        e.target instanceof HTMLInputElement &&
        e.target.matches(SEARCH_SELECTOR)
      ) {
        const first = document.querySelector<HTMLElement>(ROW_SELECTOR);
        if (first) {
          e.preventDefault();
          focusRow(first);
        }
        return;
      }

      const action = resolveAppShortcut(e, isTypingTarget(e.target));
      if (!action) return;
      if (action.type === 'toggle-help' && p.helpOpen) {
        e.preventDefault();
        p.onHelpOpenChange(false);
        return;
      }
      if (document.querySelector(BLOCKING_SELECTOR)) return;
      if (e.repeat && action.type !== 'move-row') {
        e.preventDefault();
        return;
      }

      const chatOpen = Boolean(document.querySelector('.unified-dock-sheet.is-visible'));
      switch (action.type) {
        case 'move-row':
          if (chatOpen || !moveRow(action.delta, action.viaArrow)) return;
          break;
        case 'toggle-task':
          if (chatOpen || !toggleFocusedTask()) return;
          break;
        case 'meeting-tab': {
          const tab = document.querySelector<HTMLButtonElement>(`#meeting-tab-${action.tab}`);
          if (!tab) return;
          p.onLeaveChat();
          tab.click();
          break;
        }
        case 'navigate':
          p.onLeaveChat();
          p.onNavigate(action.nav);
          break;
        case 'new-meeting':
          p.onLeaveChat();
          p.onNewMeeting();
          break;
        case 'stop-meeting':
          p.onLeaveChat();
          p.onStopMeeting();
          break;
        case 'focus-search':
          p.onLeaveChat();
          focusSearch();
          break;
        case 'search-settings':
          p.onLeaveChat();
          p.onSearchSettings();
          break;
        case 'search-all':
          p.onLeaveChat();
          p.onSearchAll();
          break;
        case 'toggle-sidebar':
          p.onToggleSidebar();
          break;
        case 'toggle-help':
          p.onHelpOpenChange(true);
          break;
      }
      e.preventDefault();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const closeBtnRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!helpOpen) return;
    const previous = document.activeElement;
    closeBtnRef.current?.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus();
    };
  }, [helpOpen]);

  if (!helpOpen) return null;
  const title = lang === 'de' ? 'Tastaturkürzel' : 'Keyboard shortcuts';

  return (
    <div
      className="hover-backdrop shortcut-help-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget) onHelpOpenChange(false);
      }}
    >
      <div
        id="shortcut-help"
        className="shortcut-help"
        role="dialog"
        aria-modal="true"
        aria-label={title}
      >
        <div className="shortcut-help-head">
          <h2>{title}</h2>
          <button
            ref={closeBtnRef}
            type="button"
            id="shortcut-help-close-btn"
            className="icon-ghost-btn"
            style={{ opacity: 1 }}
            aria-label={lang === 'de' ? 'Schließen' : 'Close'}
            onClick={() => onHelpOpenChange(false)}
            onKeyDown={(e) => {
              // The close button is the dialog's only control, so focus stays on it
              if (e.key === 'Tab') e.preventDefault();
            }}
          >
            <X size={15} />
          </button>
        </div>
        <div className="shortcut-help-grid">
          {getShortcutHelp(lang).map((group) => (
            <section key={group.title}>
              <h3>{group.title}</h3>
              <dl>
                {group.items.map((item) => (
                  <div key={item.label} className="shortcut-help-row">
                    <dt>{item.label}</dt>
                    <dd>
                      {item.keys.map((k) => (k === '–' ? <span key={k}>–</span> : <kbd key={k}>{k}</kbd>))}
                    </dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
};
