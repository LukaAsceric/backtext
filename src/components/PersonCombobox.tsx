import React, { useEffect, useMemo, useRef, useState } from 'react';
import { AudioLines, Check, Search, UserPlus, X } from 'lucide-react';
import type { Language, Person } from '../types';
import { parseContactFromEmail } from '../lib/emailParser';

export interface PersonSelection {
  personId?: string;
  fullName: string;
  email?: string;
  company?: string;
  isNew: boolean;
}

interface PersonComboboxProps {
  id?: string;
  lang: Language;
  persons: Person[];
  currentName?: string;
  currentPersonId?: string | null;
  excludePersonIds?: string[];
  placeholder?: string;
  createActionLabel?: string;
  autoFocus?: boolean;
  compact?: boolean;
  clearOnSelect?: boolean;
  onSelect: (selection: PersonSelection) => Promise<void> | void;
  onCancel?: () => void;
}

/**
 * Searchable + creatable Combobox for linking detected speakers or meeting participants
 * to existing Contacts (`persons`) — or creating a brand-new Person directly inline
 * (including automatic Name + Company extraction when an email address is typed).
 */
export const PersonCombobox: React.FC<PersonComboboxProps> = ({
  id = 'person-combobox',
  lang,
  persons,
  currentName = '',
  currentPersonId,
  excludePersonIds,
  placeholder,
  createActionLabel,
  autoFocus = false,
  compact = false,
  clearOnSelect = false,
  onSelect,
  onCancel,
}) => {
  const containerRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const [open, setOpen] = useState(autoFocus);
  const [query, setQuery] = useState(clearOnSelect ? '' : currentName);
  const [isTyping, setIsTyping] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!clearOnSelect && !isTyping) {
      setQuery(currentName);
    }
  }, [currentName, clearOnSelect, isTyping]);

  useEffect(() => {
    if (autoFocus) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [autoFocus]);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
        setIsTyping(false);
        if (!clearOnSelect) {
          setQuery(currentName);
        } else {
          setQuery('');
        }
        onCancel?.();
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    return () => document.removeEventListener('mousedown', onPointerDown);
  }, [currentName, clearOnSelect, onCancel]);

  const excludeSet = useMemo(
    () => new Set((excludePersonIds ?? []).filter(Boolean)),
    [excludePersonIds],
  );

  const filteredPersons = useMemo(() => {
    const eligible = persons.filter((p) => !excludeSet.has(p.id));
    const q = isTyping ? query.trim().toLowerCase() : '';
    const sorted = [...eligible].sort((a, b) => {
      // Prioritize contacts that already have a trained voiceprint or recent meeting
      const vpDiff = (b.voiceprint_samples > 0 ? 1 : 0) - (a.voiceprint_samples > 0 ? 1 : 0);
      if (vpDiff !== 0 && !q) return vpDiff;
      return a.full_name.localeCompare(b.full_name, lang === 'de' ? 'de' : 'en');
    });
    if (!q) return sorted;
    const tokens = q.split(/\s+/).filter(Boolean);
    return sorted.filter((p) => {
      const hay = `${p.full_name} ${p.email ?? ''} ${p.company ?? ''} ${p.role_notes ?? ''}`.toLowerCase();
      return tokens.every((tok) => hay.includes(tok));
    });
  }, [persons, excludeSet, isTyping, query, lang]);

  // Parse inline creation candidate (handles both plain names and email addresses!)
  const createCandidate = useMemo<PersonSelection | null>(() => {
    const trimmed = isTyping ? query.trim() : '';
    if (!trimmed) return null;

    const looksLikeEmail = trimmed.includes('@') && trimmed.includes('.');
    if (looksLikeEmail) {
      const exactByEmail = persons.some(
        (p) => p.email?.toLowerCase() === trimmed.toLowerCase(),
      );
      if (exactByEmail) return null;
      const parsed = parseContactFromEmail(trimmed);
      return {
        fullName: parsed.fullName || trimmed.split('@')[0],
        email: trimmed,
        company: parsed.company || undefined,
        isNew: true,
      };
    }

    const exactByName = persons.some(
      (p) => p.full_name.trim().toLowerCase() === trimmed.toLowerCase(),
    );
    if (exactByName) return null;

    return {
      fullName: trimmed,
      isNew: true,
    };
  }, [isTyping, query, persons]);

  const totalOptions = filteredPersons.length + (createCandidate ? 1 : 0);

  useEffect(() => {
    setActiveIndex(0);
  }, [query, filteredPersons.length, open]);

  useEffect(() => {
    if (!open || !listRef.current) return;
    const el = listRef.current.querySelector<HTMLElement>(`[data-person-idx="${activeIndex}"]`);
    el?.scrollIntoView({ block: 'nearest' });
  }, [activeIndex, open]);

  const commit = async (selection: PersonSelection) => {
    if (submitting || !selection.fullName.trim()) return;
    setSubmitting(true);
    try {
      await onSelect(selection);
      setOpen(false);
      setIsTyping(false);
      setQuery(clearOnSelect ? '' : selection.fullName);
    } finally {
      setSubmitting(false);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (!open) {
        setOpen(true);
        return;
      }
      if (totalOptions > 0) {
        setActiveIndex((prev) => Math.min(prev + 1, totalOptions - 1));
      }
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (!open) {
        setOpen(true);
        return;
      }
      setActiveIndex((prev) => Math.max(prev - 1, 0));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (open && activeIndex < filteredPersons.length) {
        const p = filteredPersons[activeIndex];
        void commit({
          personId: p.id,
          fullName: p.full_name,
          email: p.email ?? undefined,
          company: p.company ?? undefined,
          isNew: false,
        });
      } else if (createCandidate) {
        void commit(createCandidate);
      } else if (filteredPersons.length === 1) {
        const p = filteredPersons[0];
        void commit({
          personId: p.id,
          fullName: p.full_name,
          email: p.email ?? undefined,
          company: p.company ?? undefined,
          isNew: false,
        });
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setOpen(false);
      setIsTyping(false);
      setQuery(clearOnSelect ? '' : currentName);
      onCancel?.();
    }
  };

  const effectivePlaceholder =
    placeholder ??
    (lang === 'de'
      ? 'Kontakt suchen oder Namen / E-Mail anlegen…'
      : 'Search contacts or type name / email to create…');

  return (
    <div
      className={`person-combobox ${compact ? 'is-compact' : ''}`}
      ref={containerRef}
    >
      <div className={`person-combobox-input-wrap ${open ? 'open' : ''}`}>
        <Search size={compact ? 12 : 13} className="model-combobox-icon" />
        <input
          ref={inputRef}
          id={id}
          role="combobox"
          aria-expanded={open}
          aria-autocomplete="list"
          aria-controls={`${id}-listbox`}
          className="person-combobox-input"
          value={query}
          disabled={submitting}
          placeholder={effectivePlaceholder}
          onFocus={() => {
            setOpen(true);
            if (!clearOnSelect && query === currentName && currentName) {
              // Selecting current placeholder text lets the user immediately start searching
              inputRef.current?.select();
            }
          }}
          onChange={(e) => {
            setQuery(e.target.value);
            setIsTyping(true);
            if (!open) setOpen(true);
          }}
          onKeyDown={handleKeyDown}
        />
        {query && (open || isTyping) && (
          <button
            type="button"
            className="model-combobox-icon-btn"
            title={lang === 'de' ? 'Leeren' : 'Clear'}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              setQuery('');
              setIsTyping(true);
              setOpen(true);
              inputRef.current?.focus();
            }}
          >
            <X size={12} />
          </button>
        )}
      </div>

      {open && (
        <div className="person-combobox-popover" id={`${id}-listbox`} role="listbox">
          <div className="model-combobox-list" ref={listRef}>
            {filteredPersons.map((p, idx) => {
              const isCurrent =
                (currentPersonId && p.id === currentPersonId) ||
                (currentName && p.full_name.toLowerCase() === currentName.toLowerCase());
              const isActive = idx === activeIndex;
              const meta = [p.company, p.email].filter(Boolean).join(' · ');
              return (
                <button
                  key={p.id}
                  type="button"
                  role="option"
                  aria-selected={Boolean(isCurrent)}
                  data-person-idx={idx}
                  className={`person-combobox-option ${isActive ? 'active' : ''} ${
                    isCurrent ? 'selected' : ''
                  }`}
                  onMouseEnter={() => setActiveIndex(idx)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    void commit({
                      personId: p.id,
                      fullName: p.full_name,
                      email: p.email ?? undefined,
                      company: p.company ?? undefined,
                      isNew: false,
                    });
                  }}
                >
                  <div className="person-combobox-option-main">
                    <span className="person-combobox-option-name">{p.full_name}</span>
                    {meta && <span className="person-combobox-option-meta">{meta}</span>}
                  </div>
                  <div className="person-combobox-option-badges">
                    {p.voiceprint_samples > 0 && (
                      <span
                        className="pill pill-sage"
                        style={{ padding: '1px 6px', fontSize: 10.2 }}
                        title={
                          lang === 'de'
                            ? `Trainiertes Stimmprofil (${p.voiceprint_samples} Proben)`
                            : `Trained voiceprint (${p.voiceprint_samples} samples)`
                        }
                      >
                        <AudioLines size={9} />
                        {lang === 'de' ? 'Stimme' : 'Voice'}
                      </span>
                    )}
                    {isCurrent && <Check size={13} style={{ color: 'var(--accent-sage)' }} />}
                  </div>
                </button>
              );
            })}

            {createCandidate && (
              <button
                type="button"
                role="option"
                aria-selected={false}
                data-person-idx={filteredPersons.length}
                className={`person-combobox-option person-combobox-create ${
                  activeIndex === filteredPersons.length ? 'active' : ''
                }`}
                onMouseEnter={() => setActiveIndex(filteredPersons.length)}
                onMouseDown={(e) => {
                  e.preventDefault();
                  void commit(createCandidate);
                }}
              >
                <UserPlus size={13} style={{ flexShrink: 0, color: 'var(--accent-sage)' }} />
                <div className="person-combobox-option-main">
                  <span className="person-combobox-option-name">
                    {createActionLabel
                      ? `${createActionLabel}: „${createCandidate.fullName}“`
                      : lang === 'de'
                        ? `„${createCandidate.fullName}“ neu anlegen & zuordnen`
                        : `Create & assign “${createCandidate.fullName}”`}
                  </span>
                  {(createCandidate.email || createCandidate.company) && (
                    <span className="person-combobox-option-meta">
                      {[createCandidate.company, createCandidate.email].filter(Boolean).join(' · ')}
                    </span>
                  )}
                </div>
              </button>
            )}

            {filteredPersons.length === 0 && !createCandidate && (
              <div className="person-combobox-empty">
                {lang === 'de'
                  ? 'Namen oder E-Mail tippen, um neuen Kontakt anzulegen…'
                  : 'Type a name or email to create a new contact…'}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
};
