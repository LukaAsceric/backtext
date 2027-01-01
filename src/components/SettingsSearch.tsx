import React, { useEffect, useRef, useState } from 'react';
import { Search } from 'lucide-react';
import type { Language } from '../types';
import { SETTINGS_TAB_LABELS, searchSettings, type SettingsSearchEntry } from '../lib/settingsSearch';

interface SettingsSearchProps {
  lang: Language;
  onClose: () => void;
  onSelect: (entry: SettingsSearchEntry) => void;
}

/** ⇧⌘P: finds a setting from anywhere in the app. Mounted only while open. */
export const SettingsSearch: React.FC<SettingsSearchProps> = ({ lang, onClose, onSelect }) => {
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const results = searchSettings(query, lang);
  const title = lang === 'de' ? 'Einstellungen durchsuchen' : 'Search settings';

  useEffect(() => {
    const previous = document.activeElement;
    inputRef.current?.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [active, query]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.nativeEvent.isComposing) return;
    const last = results.length - 1;
    if (e.key === 'Escape' || ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'p')) {
      onClose();
    } else if (e.key === 'ArrowDown') {
      setActive((i) => (i >= last ? 0 : i + 1));
    } else if (e.key === 'ArrowUp') {
      setActive((i) => (i <= 0 ? Math.max(last, 0) : i - 1));
    } else if (e.key === 'Enter') {
      if (results[active]) onSelect(results[active]);
    } else if (e.key !== 'Tab') {
      return;
    }
    // Tab stays in the field, the only focusable control of the dialog
    e.preventDefault();
  };

  return (
    <div
      className="hover-backdrop shortcut-help-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        id="settings-search"
        className="settings-search"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onKeyDown={onKeyDown}
      >
        <div className="settings-search-field">
          <Search size={16} />
          <input
            ref={inputRef}
            id="settings-search-field"
            role="combobox"
            aria-expanded="true"
            aria-controls="settings-search-results"
            aria-activedescendant={results[active] ? `settings-search-hit-${active}` : undefined}
            aria-label={title}
            placeholder={title}
            autoComplete="off"
            spellCheck={false}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setActive(0);
            }}
          />
        </div>
        <div ref={listRef} id="settings-search-results" className="settings-search-results" role="listbox" aria-label={title}>
          {results.map((item, i) => (
            <div
              key={item.label.en}
              id={`settings-search-hit-${i}`}
              role="option"
              aria-selected={i === active}
              className="settings-search-row"
              onMouseMove={() => setActive(i)}
              // Keeps the focus in the search field until the setting takes it
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => onSelect(item)}
            >
              <span>{item.label[lang]}</span>
              <span className="settings-search-tab">{SETTINGS_TAB_LABELS[item.tab][lang]}</span>
            </div>
          ))}
        </div>
        {results.length === 0 && (
          <p className="settings-search-empty" role="status">
            {lang === 'de' ? 'Keine Einstellung gefunden.' : 'No setting found.'}
          </p>
        )}
      </div>
    </div>
  );
};
