import React, { useEffect, useState } from 'react';
import {
  History,
  Maximize2,
  Minimize2,
  Plus,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import type {
  AiProviderSettings,
  ChatMessage,
  ChatThreadSummary,
  Language,
  Recipe,
  TranscriptSegment,
} from '../types';
import { ChatModelSwitcher } from './ChatModelSwitcher';
import { RecipeChatBar } from './RecipeChatBar';

interface UnifiedCommandDockProps {
  lang: Language;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  scopeLabel: string;
  isScoped: boolean;
  onClearScope?: () => void;
  meetingId?: string | null;
  transcript?: TranscriptSegment[];
  onJumpToTranscript?: (segmentId: string) => void;
  onOpenMeeting: (meetingId: string) => void;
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
  onCancelChat?: () => void;
  aiSettings?: AiProviderSettings;
  ollamaModels?: string[];
  onSaveAiSettings?: (next: AiProviderSettings) => Promise<void>;
  onFetchProviderModels?: (provider: string) => Promise<string[]>;
}

export const UnifiedCommandDock: React.FC<UnifiedCommandDockProps> = ({
  lang,
  open,
  onOpenChange,
  scopeLabel,
  isScoped,
  onClearScope,
  meetingId,
  transcript,
  onJumpToTranscript,
  onOpenMeeting,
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
  onCancelChat,
  aiSettings,
  ollamaModels,
  onSaveAiSettings,
  onFetchProviderModels,
}) => {
  const [large, setLarge] = useState(false);
  const [threadsOpen, setThreadsOpen] = useState(false);
  const [focusSignal, setFocusSignal] = useState(0);
  const [sheetMounted, setSheetMounted] = useState(open);
  const [sheetVisible, setSheetVisible] = useState(open);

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
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, threadsOpen, onOpenChange]);

  // Focus chat composer whenever dock opens or active thread switches
  useEffect(() => {
    if (!open) {
      setThreadsOpen(false);
      return;
    }
    setFocusSignal((n) => n + 1);
  }, [open, activeThreadId]);

  const placeholderText = isScoped
    ? lang === 'de'
      ? meetingId
        ? 'Frag etwas oder /rewrite für Notizen…'
        : 'Frag etwas…'
      : meetingId
        ? 'Ask anything or /rewrite the notes…'
        : 'Ask anything…'
    : lang === 'de'
      ? 'Frag backtext…'
      : 'Ask backtext…';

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
                  ? 'Antwortet…'
                  : 'Replying…'
                : lang === 'de'
                  ? 'Frag backtext…'
                  : 'Ask backtext…'}
            </span>
          </button>

          <div className="unified-dock-pill-actions">
            {isScoped && (
              <button
                type="button"
                id="unified-dock-pill-scope"
                className="unified-dock-scope-pill"
                tabIndex={open ? -1 : 0}
                title={
                  lang === 'de'
                    ? `Aktiver Kontext: ${scopeLabel}`
                    : `Active context: ${scopeLabel}`
                }
                onClick={() => {
                  onOpenChange(true);
                  setFocusSignal((n) => n + 1);
                }}
              >
                <span className="truncate">{scopeLabel}</span>
              </button>
            )}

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
                <span
                  className="unified-dock-scope-chip"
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
                      aria-label={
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
              </div>

              <div className="unified-dock-header-right">
                <div style={{ position: 'relative' }}>
                  <button
                    type="button"
                    id="unified-dock-threads-btn"
                    className={`hover-close-btn ${threadsOpen ? 'active' : ''}`}
                    onClick={() => setThreadsOpen((prev) => !prev)}
                    title={lang === 'de' ? 'Chat-Verlauf' : 'Chat history'}
                    aria-label={lang === 'de' ? 'Chat-Verlauf' : 'Chat history'}
                    aria-expanded={threadsOpen}
                  >
                    <History size={14} />
                  </button>

                  {threadsOpen && (
                    <div className="unified-dock-threads-popover" id="unified-dock-threads-popover">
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
                                  <span className="truncate">{th.title}</span>
                                </button>
                                {!th.meeting_id && (
                                  <button
                                    type="button"
                                    className="unified-dock-thread-del"
                                    title={lang === 'de' ? 'Chat löschen' : 'Delete chat'}
                                    aria-label={lang === 'de' ? 'Chat löschen' : 'Delete chat'}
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

                <button
                  type="button"
                  id="unified-dock-new-thread-btn"
                  className="hover-close-btn"
                  title={lang === 'de' ? 'Neuen Chat starten' : 'Start new chat'}
                  aria-label={lang === 'de' ? 'Neuen Chat starten' : 'Start new chat'}
                  onClick={() => {
                    onNewThread();
                    setThreadsOpen(false);
                  }}
                >
                  <Plus size={15} />
                </button>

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

            <div className="unified-dock-chat-body">
              <RecipeChatBar
                lang={lang}
                meetingId={meetingId}
                scopeFilter={meetingId ? 'single_meeting' : 'all'}
                minimalHover
                autoFocus
                focusSignal={focusSignal}
                placeholderOverride={placeholderText}
                composerTrailingSlot={
                  aiSettings && onSaveAiSettings && onFetchProviderModels ? (
                    <ChatModelSwitcher
                      idPrefix="dock-chat-model"
                      lang={lang}
                      aiSettings={aiSettings}
                      ollamaModels={ollamaModels}
                      placement="up"
                      onSaveAiSettings={onSaveAiSettings}
                      onFetchProviderModels={onFetchProviderModels}
                    />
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
                onCancel={onCancelChat}
                onEscape={() => {
                  if (threadsOpen) {
                    setThreadsOpen(false);
                  } else {
                    onOpenChange(false);
                  }
                }}
              />
            </div>
          </div>
        )}
      </div>
    </>
  );
};
