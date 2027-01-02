import React, { useEffect, useMemo, useRef, useState } from 'react';
import { FileText, Layers, MessageSquareQuote, Monitor, Search, User } from 'lucide-react';
import type { Language, Meeting, Person, TextSearchHit } from '../types';
import { useTextSearch } from '../hooks/useTextSearch';

export type SearchTarget =
  | { kind: 'meeting'; meetingId: string; segmentId?: string }
  | { kind: 'person'; personId: string }
  | { kind: 'context' };

interface SearchRow {
  key: string;
  icon: React.ReactNode;
  title: string;
  detail: string;
  excerpt?: string;
  target: SearchTarget;
}

interface GlobalSearchProps {
  lang: Language;
  meetings: Meeting[];
  persons: Person[];
  onClose: () => void;
  onSelect: (target: SearchTarget) => void;
}

/** One meeting can match in many places; more rows than this would bury the other results. */
const MAX_ROWS_PER_MEETING = 3;
const MAX_ROWS = 40;

const fold = (s: string) => s.toLowerCase().normalize('NFD').replace(/\p{Diacritic}/gu, '');

function matchesAll(query: string, ...fields: Array<string | null | undefined>): boolean {
  const text = fold(fields.filter(Boolean).join(' '));
  return fold(query)
    .split(/\s+/)
    .filter(Boolean)
    .every((word) => text.includes(word));
}

export function buildSearchRows(
  query: string,
  hits: TextSearchHit[],
  meetings: Meeting[],
  persons: Person[],
  lang: Language,
): SearchRow[] {
  const q = query.trim();
  if (q.length < 2) return [];
  const de = lang === 'de';
  const date = (iso: string) =>
    new Date(iso).toLocaleDateString(de ? 'de-DE' : 'en-GB', {
      day: '2-digit',
      month: 'short',
      year: 'numeric',
    });
  const rows: SearchRow[] = [];

  for (const p of persons.filter((x) => matchesAll(q, x.full_name, x.email, x.company)).slice(0, 5)) {
    rows.push({
      key: `person:${p.id}`,
      icon: <User size={15} />,
      title: p.full_name,
      detail: p.company ?? (de ? 'Kontakt' : 'Contact'),
      target: { kind: 'person', personId: p.id },
    });
  }

  const byId = new Map(meetings.map((m) => [m.id, m]));
  const perMeeting = new Map<string, number>();
  const hasMeetingHit = new Set(
    hits.filter((h) => h.source_kind === 'meeting').map((h) => String(h.metadata.meeting_id)),
  );
  for (const m of meetings) {
    if (hasMeetingHit.has(m.id)) continue;
    if (!matchesAll(q, m.title, ...m.participants.map((p) => p.display_name))) continue;
    if (perMeeting.size >= 8) break;
    perMeeting.set(m.id, 1);
    rows.push({
      key: `title:${m.id}`,
      icon: <FileText size={15} />,
      title: m.title,
      detail: date(m.started_at),
      target: { kind: 'meeting', meetingId: m.id },
    });
  }

  for (const hit of hits) {
    if (rows.length >= MAX_ROWS) break;
    const meeting = byId.get(String(hit.metadata.meeting_id ?? ''));
    if (meeting) {
      const count = perMeeting.get(meeting.id) ?? 0;
      if (count >= MAX_ROWS_PER_MEETING) continue;
      perMeeting.set(meeting.id, count + 1);
      const isTranscript = hit.source_kind === 'transcript';
      const isScreen = hit.source_kind === 'screenshare';
      const place = isTranscript
        ? de
          ? 'Transkript'
          : 'Transcript'
        : isScreen
          ? de
            ? 'Geteilter Bildschirm'
            : 'Shared screen'
          : de
            ? 'Notizen'
            : 'Notes';
      rows.push({
        key: hit.doc_id,
        icon: isTranscript ? (
          <MessageSquareQuote size={15} />
        ) : isScreen ? (
          <Monitor size={15} />
        ) : (
          <FileText size={15} />
        ),
        title: meeting.title,
        detail: `${place} · ${date(meeting.started_at)}`,
        excerpt: hit.excerpt,
        target: {
          kind: 'meeting',
          meetingId: meeting.id,
          segmentId: isTranscript ? hit.doc_id.slice('transcript:'.length) : undefined,
        },
      });
    } else if (!hit.metadata.meeting_id) {
      rows.push({
        key: hit.doc_id,
        icon: <Layers size={15} />,
        title: hit.title,
        detail: `${de ? 'Kontext' : 'Context'} · ${date(hit.timestamp)}`,
        excerpt: hit.excerpt,
        target: { kind: 'context' },
      });
    }
  }
  return rows;
}

const Excerpt: React.FC<{ text: string }> = ({ text }) => (
  <span className="global-search-excerpt">
    {text
      .replace(/[#*`>]+/g, '')
      // eslint-disable-next-line no-control-regex -- U+0002/U+0003 mark the matches
      .split(/\u0002([^\u0003]*)\u0003/)
      .map((part, i) => (i % 2 === 1 ? <mark key={i}>{part}</mark> : part))}
  </span>
);

/** ⇧⌘F: literal search over meetings, AI notes, transcripts, contacts and context. */
export const GlobalSearch: React.FC<GlobalSearchProps> = ({
  lang,
  meetings,
  persons,
  onClose,
  onSelect,
}) => {
  const de = lang === 'de';
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const { hits, pending, failed } = useTextSearch(query);
  const rows = useMemo(
    () => buildSearchRows(query, hits, meetings, persons, lang),
    [query, hits, meetings, persons, lang],
  );
  const title = de ? 'Alles durchsuchen' : 'Search everything';

  useEffect(() => {
    const previous = document.activeElement;
    inputRef.current?.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [active, rows]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.nativeEvent.isComposing) return;
    const last = rows.length - 1;
    if (
      e.key === 'Escape' ||
      ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'f')
    ) {
      onClose();
    } else if (e.key === 'ArrowDown') {
      setActive((i) => (i >= last ? 0 : i + 1));
    } else if (e.key === 'ArrowUp') {
      setActive((i) => (i <= 0 ? Math.max(last, 0) : i - 1));
    } else if (e.key === 'Enter') {
      if (rows[active]) onSelect(rows[active].target);
    } else if (e.key !== 'Tab') {
      return;
    }
    // Tab stays in the field, the only focusable control of the dialog
    e.preventDefault();
  };

  let message: string | null = null;
  if (query.trim().length < 2) {
    message = de
      ? 'Sucht in Meetings, KI-Notizen, Transkripten, Kontakten und Kontext.'
      : 'Searches meetings, AI notes, transcripts, contacts and context.';
  } else if (failed) {
    message = de ? 'Die Suche hat nicht geklappt. Bitte noch einmal versuchen.' : 'The search failed. Please try again.';
  } else if (rows.length === 0 && !pending) {
    message = de ? 'Nichts gefunden.' : 'Nothing found.';
  }

  return (
    <div
      className="hover-backdrop shortcut-help-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        id="global-search"
        className="settings-search global-search"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onKeyDown={onKeyDown}
      >
        <div className="settings-search-field">
          <Search size={16} />
          <input
            ref={inputRef}
            id="global-search-field"
            role="combobox"
            aria-expanded="true"
            aria-controls="global-search-results"
            aria-activedescendant={rows[active] ? `global-search-hit-${active}` : undefined}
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
        <div
          ref={listRef}
          id="global-search-results"
          className="settings-search-results"
          role="listbox"
          aria-label={title}
        >
          {rows.map((row, i) => (
            <div
              key={row.key}
              id={`global-search-hit-${i}`}
              role="option"
              aria-selected={i === active}
              className="settings-search-row global-search-row"
              onMouseMove={() => setActive(i)}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => onSelect(row.target)}
            >
              <span className="global-search-icon">{row.icon}</span>
              <span className="global-search-text">
                <span className="global-search-title">{row.title}</span>
                {row.excerpt && <Excerpt text={row.excerpt} />}
              </span>
              <span className="settings-search-tab">{row.detail}</span>
            </div>
          ))}
        </div>
        {message && (
          <p className="settings-search-empty" role="status">
            {message}
          </p>
        )}
      </div>
    </div>
  );
};
