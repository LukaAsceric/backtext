import React, { useEffect, useRef, useState } from 'react';
import {
  ArrowRight,
  History,
  Loader2,
  Maximize2,
  MessageSquare,
  Minimize2,
  Plus,
  Search,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import type {
  AiProviderSettings,
  ChatMessage,
  ChatThreadSummary,
  Language,
  MemorySearchHit,
  Recipe,
  TranscriptSegment,
} from '../types';
import { ChatModelSwitcher } from './ChatModelSwitcher';
import { RecipeChatBar } from './RecipeChatBar';

interface UnifiedCommandDockProps {
  lang: Language;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  mode: 'chat' | 'search';
  onModeChange: (mode: 'chat' | 'search') => void;
  scopeLabel: string;
  isScoped: boolean;
  onClearScope?: () => void;
  meetingId?: string | null;
  transcript?: TranscriptSegment[];
  onJumpToTranscript?: (segmentId: string) => void;
  onOpenMeeting: (meetingId: string) => void;
  onOpenContext: () => void;
  onApplyToNotes?: (markdown: string) => Promise<void>;
  recipes: Recipe[];
  messages: ChatMessage[];
  threads: ChatThreadSummary[];
  activeThreadId: string;
  onSelectThread: (threadId: string) => Promise<void>;
  onNewThread: () => void;
  onDeleteThread: (threadId: string) => Promise<void>;
  streamingText?: string | null;
  busy: boolean;
  onExecuteChat: (input: string, recipeSlug?: string) => Promise<void>;
  onSearchMemory: (query: string) => Promise<MemorySearchHit[]>;
  aiSettings?: AiProviderSettings;
  ollamaModels?: string[];
  onSaveAiSettings?: (next: AiProviderSettings) => Promise<void>;
  onFetchProviderModels?: (provider: string) => Promise<string[]>;
}

function resolveHitMeetingId(hit: MemorySearchHit): string | null {
  const metaMid = hit.metadata?.meeting_id;
  if (typeof metaMid === 'string' && metaMid.trim()) return metaMid.trim();
  if (hit.id.startsWith('meeting:')) return hit.id.slice('meeting:'.length);
  return null;
}

export const UnifiedCommandDock: React.FC<UnifiedCommandDockProps> = ({
  lang,
  open,
  onOpenChange,
  mode,
  onModeChange,
  scopeLabel,
  isScoped,
  onClearScope,
  meetingId,
  transcript,
  onJumpToTranscript,
  onOpenMeeting,
  onOpenContext,
  onApplyToNotes,
  recipes,
  messages,
  threads,
  activeThreadId,
  onSelectThread,
  onNewThread,
  onDeleteThread,
  streamingText,
  busy,
  onExecuteChat,
  onSearchMemory,
  aiSettings,
  ollamaModels,
  onSaveAiSettings,
  onFetchProviderModels,
}) => {
  const [large, setLarge] = useState(false);
  const [threadsOpen, setThreadsOpen] = useState(false);
  const [focusSignal, setFocusSignal] = useState(0);
  const [searchQuery, setSearchQuery] = useState('');
  const [searchHits, setSearchHits] = useState<MemorySearchHit[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [sheetMounted, setSheetMounted] = useState(open);
  const [sheetVisible, setSheetVisible] = useState(open);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  // Smooth mount + double-rAF enter & timed exit animation for the Command & Chat sheet
  useEffect(() => {
    if (open) {
      setSheetMounted(true);
      let raf2 = 0;
      const raf1 = window.requestAnimationFrame(() => {
        raf2 = window.requestAnimationFrame(() => {
          setSheetVisible(true);
        });
      });
      return () => {
        window.cancelAnimationFrame(raf1);
        if (raf2) window.cancelAnimationFrame(raf2);
      };
    }
    setSheetVisible(false);
    const timer = window.setTimeout(() => {
      setSheetMounted(false);
    }, 230);
    return () => window.clearTimeout(timer);
  }, [open]);

  // Global Cmd+K / Ctrl+K shortcut to toggle Unified Command & Chat Dock
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        if (open) {
          onOpenChange(false);
          setThreadsOpen(false);
        } else {
          onOpenChange(true);
          setFocusSignal((n) => n + 1);
        }
      } else if (e.key === 'Escape' && open) {
        if (threadsOpen) {
          e.preventDefault();
          setThreadsOpen(false);
        } else if (mode === 'search') {
          e.preventDefault();
          onOpenChange(false);
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, threadsOpen, mode, onOpenChange]);

  // Focus appropriate input whenever dock opens or switches mode
  useEffect(() => {
    if (!open) {
      setThreadsOpen(false);
      return;
    }
    if (mode === 'search') {
      const raf = window.requestAnimationFrame(() => searchInputRef.current?.focus());
      return () => window.cancelAnimationFrame(raf);
    }
    setFocusSignal((n) => n + 1);
  }, [open, mode, activeThreadId]);

  // Debounced live memory search while in search mode
  useEffect(() => {
    if (!open || mode !== 'search') return;
    const trimmed = searchQuery.trim();
    if (!trimmed) {
      setSearchHits(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      setSearching(true);
      try {
        const res = await onSearchMemory(trimmed);
        if (!cancelled) setSearchHits(res);
      } finally {
        if (!cancelled) setSearching(false);
      }
    }, 220);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, mode, searchQuery, onSearchMemory]);

  const handleSearchSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = searchQuery.trim();
    if (!trimmed) {
      setSearchHits(null);
      return;
    }
    setSearching(true);
    try {
      const res = await onSearchMemory(trimmed);
      setSearchHits(res);
    } finally {
      setSearching(false);
    }
  };

  const handleOpenHit = (hit: MemorySearchHit) => {
    const mid = resolveHitMeetingId(hit);
    if (mid) {
      onOpenMeeting(mid);
    } else {
      onOpenContext();
    }
    onOpenChange(false);
  };

  const placeholderText = isScoped
    ? lang === 'de'
      ? `Frage zu „${scopeLabel}“ oder / Recipe…`
      : `Ask about “${scopeLabel}” or type / for Recipes…`
    : lang === 'de'
      ? 'Frag backtext etwas oder tippe / für Recipes…'
      : 'Ask backtext anything or type / for Recipes…';

  return (
    <>
      {sheetMounted && (
        <div
          className={`unified-dock-backdrop ${sheetVisible ? 'is-visible' : ''}`}
          onClick={() => {
            setThreadsOpen(false);
            onOpenChange(false);
          }}
        />
      )}

      <div className="unified-dock-layer" id="unified-command-dock">
        <div
          className={`unified-dock-pill ${open ? 'is-hidden' : ''}`}
          id="unified-command-dock-pill"
          aria-hidden={open}
        >
          <button
            type="button"
            id="unified-dock-open-chat-btn"
            className="unified-dock-pill-main"
            tabIndex={open ? -1 : 0}
            onClick={() => {
              onModeChange('chat');
              onOpenChange(true);
              setFocusSignal((n) => n + 1);
            }}
          >
            <Sparkles
              size={14}
              className={busy ? 'spin-icon' : undefined}
              style={{ color: 'var(--accent-sage)', flexShrink: 0 }}
            />
            <span className="unified-dock-pill-placeholder">
              {busy
                ? lang === 'de'
                  ? 'KI verarbeitet deine Anfrage…'
                  : 'AI is thinking…'
                : lang === 'de'
                  ? 'backtext fragen, suchen oder / Recipe…'
                  : 'Ask backtext, search, or / Recipe…'}
            </span>
          </button>

          <div className="unified-dock-pill-actions">
            <button
              type="button"
              id="unified-dock-pill-scope"
              className={`unified-dock-scope-pill ${isScoped ? 'scoped' : ''}`}
              tabIndex={open ? -1 : 0}
              title={
                lang === 'de'
                  ? `Aktiver Kontext: ${scopeLabel}`
                  : `Active context: ${scopeLabel}`
              }
              onClick={() => {
                onModeChange('chat');
                onOpenChange(true);
                setFocusSignal((n) => n + 1);
              }}
            >
              <span className="truncate">{scopeLabel}</span>
            </button>

            <button
              type="button"
              id="unified-dock-search-trigger"
              className="unified-dock-icon-btn"
              tabIndex={open ? -1 : 0}
              title={lang === 'de' ? 'Gedächtnis durchsuchen' : 'Search memory'}
              onClick={() => {
                onModeChange('search');
                onOpenChange(true);
              }}
            >
              <Search size={13} />
            </button>

            <button
              type="button"
              className="unified-dock-kbd"
              tabIndex={open ? -1 : 0}
              title="⌘K"
              onClick={() => {
                onOpenChange(true);
                setFocusSignal((n) => n + 1);
              }}
            >
              ⌘K
            </button>
          </div>
        </div>

        {sheetMounted && (
          <div
            className={`unified-dock-sheet ${large ? 'is-large' : ''} ${sheetVisible ? 'is-visible' : ''}`}
            id="unified-command-sheet"
            onClick={(e) => e.stopPropagation()}
          >
            {/* Unified Sheet Top Bar */}
            <div className="unified-dock-header">
              <div className="unified-dock-header-left">
                <div className="unified-dock-mode-switch" role="tablist">
                  <button
                    type="button"
                    role="tab"
                    id="unified-dock-tab-chat"
                    aria-selected={mode === 'chat'}
                    className={`unified-dock-mode-btn ${mode === 'chat' ? 'active' : ''}`}
                    onClick={() => onModeChange('chat')}
                  >
                    <Sparkles size={12} />
                    {lang === 'de' ? 'KI-Chat' : 'AI Chat'}
                  </button>
                  <button
                    type="button"
                    role="tab"
                    id="unified-dock-tab-search"
                    aria-selected={mode === 'search'}
                    className={`unified-dock-mode-btn ${mode === 'search' ? 'active' : ''}`}
                    onClick={() => onModeChange('search')}
                  >
                    <Search size={12} />
                    {lang === 'de' ? 'Suche' : 'Search'}
                  </button>
                </div>

                {mode === 'chat' && (
                  <span
                    className={`unified-dock-scope-chip ${isScoped ? 'scoped' : ''}`}
                    id="unified-dock-scope-chip"
                  >
                    <span className="truncate">{scopeLabel}</span>
                    {isScoped && onClearScope && (
                      <button
                        type="button"
                        id="unified-dock-clear-scope-btn"
                        className="unified-dock-scope-clear"
                        title={
                          lang === 'de'
                            ? 'Auf gesamten Workspace erweitern'
                            : 'Broaden to entire workspace'
                        }
                        onClick={onClearScope}
                      >
                        <X size={11} />
                      </button>
                    )}
                  </span>
                )}
              </div>

              <div className="unified-dock-header-right">
                {mode === 'chat' && aiSettings && onSaveAiSettings && onFetchProviderModels && (
                  <ChatModelSwitcher
                    idPrefix="dock-chat-model"
                    lang={lang}
                    aiSettings={aiSettings}
                    ollamaModels={ollamaModels}
                    placement="up"
                    onSaveAiSettings={onSaveAiSettings}
                    onFetchProviderModels={onFetchProviderModels}
                  />
                )}

                {mode === 'chat' && (
                  <div style={{ position: 'relative' }}>
                    <button
                      type="button"
                      id="unified-dock-threads-btn"
                      className={`mini-btn ${threadsOpen ? 'active-choice' : ''}`}
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                      onClick={() => setThreadsOpen((prev) => !prev)}
                      title={lang === 'de' ? 'Chat-Verlauf' : 'Chat history'}
                    >
                      <History size={11} />
                      <span>{lang === 'de' ? 'Verlauf' : 'Threads'}</span>
                    </button>

                    {threadsOpen && (
                      <div className="unified-dock-threads-popover" id="unified-dock-threads-popover">
                        <div className="unified-dock-threads-head">
                          <span>{lang === 'de' ? 'Letzte Chats' : 'Recent Chats'}</span>
                          <button
                            type="button"
                            className="mini-btn"
                            onClick={() => {
                              onNewThread();
                              setThreadsOpen(false);
                            }}
                          >
                            <Plus size={10} style={{ verticalAlign: 'middle', marginRight: 3 }} />
                            {lang === 'de' ? 'Neu' : 'New'}
                          </button>
                        </div>

                        {threads.length === 0 ? (
                          <div className="unified-dock-threads-empty">
                            {lang === 'de'
                              ? 'Noch keine gespeicherten Chats.'
                              : 'No saved threads yet.'}
                          </div>
                        ) : (
                          <div className="unified-dock-threads-list">
                            {threads.map((th) => {
                              const active = th.thread_id === activeThreadId;
                              return (
                                <div
                                  key={th.thread_id}
                                  className={`unified-dock-thread-item ${active ? 'active' : ''}`}
                                >
                                  <button
                                    type="button"
                                    className="unified-dock-thread-select"
                                    onClick={async () => {
                                      await onSelectThread(th.thread_id);
                                      setThreadsOpen(false);
                                    }}
                                  >
                                    <MessageSquare size={11} style={{ flexShrink: 0 }} />
                                    <span className="truncate">{th.title}</span>
                                    <span className="mono-ts" style={{ flexShrink: 0 }}>
                                      {th.message_count}
                                    </span>
                                  </button>
                                  {!th.meeting_id && (
                                    <button
                                      type="button"
                                      className="unified-dock-thread-del"
                                      title={lang === 'de' ? 'Thread löschen' : 'Delete thread'}
                                      onClick={async (e) => {
                                        e.stopPropagation();
                                        await onDeleteThread(th.thread_id);
                                      }}
                                    >
                                      <Trash2 size={11} />
                                    </button>
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                )}

                {mode === 'chat' && (
                  <button
                    type="button"
                    id="unified-dock-new-thread-btn"
                    className="mini-btn"
                    style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}
                    title={lang === 'de' ? 'Neuen Chat starten' : 'Start new chat'}
                    onClick={() => {
                      onNewThread();
                      setThreadsOpen(false);
                    }}
                  >
                    <Plus size={11} />
                    <span>{lang === 'de' ? 'Neu' : 'New'}</span>
                  </button>
                )}

                <button
                  type="button"
                  id="unified-dock-size-btn"
                  className="hover-close-btn"
                  title={
                    large
                      ? lang === 'de'
                        ? 'Kompakt'
                        : 'Compact'
                      : lang === 'de'
                        ? 'Vergrößern'
                        : 'Expand'
                  }
                  onClick={() => setLarge((prev) => !prev)}
                >
                  {large ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
                </button>

                <button
                  type="button"
                  id="unified-dock-close-btn"
                  className="hover-close-btn"
                  title="ESC"
                  aria-label="Close"
                  onClick={() => {
                    setThreadsOpen(false);
                    onOpenChange(false);
                  }}
                >
                  <X size={14} />
                </button>
              </div>
            </div>

            {/* Sheet Body: Chat OR Hybrid Search */}
            {mode === 'chat' ? (
              <div className="unified-dock-chat-body">
                <RecipeChatBar
                  lang={lang}
                  meetingId={meetingId}
                  scopeFilter={meetingId ? 'single_meeting' : 'all'}
                  minimalHover
                  autoFocus
                  focusSignal={focusSignal}
                  placeholderOverride={placeholderText}
                  hoverContextSlot={
                    meetingId ? (
                      <span className="unified-dock-composer-hint">
                        {lang === 'de'
                          ? 'Tipp: /rewrite für Notizen · Quellen anklickbar'
                          : 'Tip: /rewrite edits notes · clickable sources'}
                      </span>
                    ) : undefined
                  }
                  recipes={recipes}
                  messages={messages}
                  transcript={transcript}
                  onJumpToTranscript={(segId) => {
                    onJumpToTranscript?.(segId);
                    onOpenChange(false);
                  }}
                  onOpenMeeting={(mid) => {
                    onOpenMeeting(mid);
                    onOpenChange(false);
                  }}
                  onApplyToNotes={onApplyToNotes}
                  streamingText={streamingText}
                  busy={busy}
                  onExecute={onExecuteChat}
                  onEscape={() => {
                    if (threadsOpen) {
                      setThreadsOpen(false);
                    } else {
                      onOpenChange(false);
                    }
                  }}
                />
              </div>
            ) : (
              <div className="unified-dock-search-body">
                <form className="unified-dock-search-form" onSubmit={handleSearchSubmit}>
                  <Search size={15} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
                  <input
                    ref={searchInputRef}
                    id="unified-dock-search-input"
                    className="unified-dock-search-input"
                    value={searchQuery}
                    onChange={(e) => setSearchQuery(e.target.value)}
                    placeholder={
                      lang === 'de'
                        ? 'Meetings, Transkripte, Screen-OCR, Kontakte durchsuchen…'
                        : 'Search meetings, transcripts, screen OCR, contacts…'
                    }
                    autoComplete="off"
                  />
                  {searching && <Loader2 size={14} className="spin-icon" />}
                  {searchQuery && !searching && (
                    <button
                      type="button"
                      className="hover-close-btn"
                      onClick={() => {
                        setSearchQuery('');
                        setSearchHits(null);
                        searchInputRef.current?.focus();
                      }}
                    >
                      <X size={13} />
                    </button>
                  )}
                </form>

                <div className="unified-dock-search-results">
                  {!searchQuery.trim() ? (
                    <div className="unified-dock-search-empty">
                      {lang === 'de'
                        ? 'Lokale Hybrid-Suche (BM25 + semantische Vektoren) über Meetings, Transkripte, Screen-Captures und Arbeitskontext.'
                        : 'Local hybrid search (BM25 + semantic vectors) across meetings, transcripts, screen captures, and work context.'}
                    </div>
                  ) : searchHits && searchHits.length === 0 ? (
                    <div className="unified-dock-search-empty">
                      {lang === 'de'
                        ? `Keine Treffer für „${searchQuery.trim()}“.`
                        : `No results for “${searchQuery.trim()}”.`}
                    </div>
                  ) : searchHits ? (
                    searchHits.map((hit) => (
                      <button
                        key={hit.id}
                        type="button"
                        className="unified-dock-hit-row"
                        onClick={() => handleOpenHit(hit)}
                      >
                        <div className="unified-dock-hit-top">
                          <span className="unified-dock-hit-title">{hit.title}</span>
                          <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
                            <span className="pill pill-sage">{hit.source_kind}</span>
                            <span className="mono-ts">{Math.round(hit.score * 100)}%</span>
                            <ArrowRight size={12} style={{ color: 'var(--text-tertiary)' }} />
                          </div>
                        </div>
                        {hit.snippet && (
                          <div className="unified-dock-hit-snippet">{hit.snippet}</div>
                        )}
                      </button>
                    ))
                  ) : null}
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    </>
  );
};
