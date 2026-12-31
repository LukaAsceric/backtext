import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Send,
  ArrowUp,
  Sparkles,
  BookOpen,
  ChevronDown,
  ChevronUp,
  Copy,
  Check,
  Slash,
  Mic,
  Square,
  FilePlus2,
  X,
  FolderOpen,
  Loader2,
  Maximize2,
  Minimize2,
} from 'lucide-react';
import type {
  ChatMessage,
  Language,
  Recipe,
  TranscriptSegment,
  VoiceTypingStatePayload,
} from '../types';
import { callRpc, subscribeBacktextEvents } from '../lib/ipc';
import { t } from '../lib/i18n';
import { FormattedMarkdown } from './FormattedMarkdown';

interface RecipeChatBarProps {
  lang: Language;
  meetingId?: string | null;
  scopeFilter?: 'single_meeting' | 'all';
  scopeChip?: { label: string; onClear: () => void } | null;
  compact?: boolean;
  minimalHover?: boolean;
  hoverContextSlot?: React.ReactNode;
  placeholderOverride?: string;
  autoFocus?: boolean;
  focusSignal?: number;
  recipes: Recipe[];
  messages: ChatMessage[];
  transcript?: TranscriptSegment[];
  onJumpToTranscript?: (segmentId: string) => void;
  onOpenMeeting?: (meetingId: string) => void;
  onApplyToNotes?: (markdown: string) => Promise<void>;
  streamingText?: string | null;
  busy: boolean;
  onExecute: (input: string, recipeSlug?: string) => Promise<void>;
  onCancel?: () => void;
  onEscape?: () => void;
}

export const RecipeChatBar: React.FC<RecipeChatBarProps> = ({
  lang,
  scopeFilter = 'all',
  scopeChip = null,
  compact = false,
  minimalHover = false,
  hoverContextSlot,
  placeholderOverride,
  autoFocus = false,
  focusSignal = 0,
  recipes,
  messages,
  transcript,
  onJumpToTranscript,
  onOpenMeeting,
  onApplyToNotes,
  streamingText,
  busy,
  onExecute,
  onCancel,
  onEscape,
}) => {
  const [input, setInput] = useState('');
  const [showSlash, setShowSlash] = useState(false);
  const [selectedIdx, setSelectedIdx] = useState(0);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [appliedId, setAppliedId] = useState<string | null>(null);
  const [dictating, setDictating] = useState(false);
  const [dictationBusy, setDictationBusy] = useState(false);
  const [dictationStatus, setDictationStatus] = useState<string | null>(null);
  const [pendingPrompt, setPendingPrompt] = useState<{ text: string; slug?: string } | null>(null);
  const [thinkingSecs, setThinkingSecs] = useState(0);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const preDictationDraftRef = useRef<string>('');
  const dictatingRef = useRef<boolean>(false);

  const isWaitingForAi = busy || Boolean(pendingPrompt);
  const hasHistory =
    messages.length > 0 ||
    Boolean(streamingText && streamingText.length > 0) ||
    isWaitingForAi;

  useEffect(() => {
    dictatingRef.current = dictating;
  }, [dictating]);

  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = 'auto';
    const maxHeight = minimalHover ? 140 : 160;
    const nextHeight = Math.min(el.scrollHeight, maxHeight);
    if (nextHeight > 0) {
      el.style.height = `${nextHeight}px`;
    }
  }, [input, minimalHover]);

  useEffect(() => {
    if (autoFocus || focusSignal > 0) {
      const raf = window.requestAnimationFrame(() => {
        inputRef.current?.focus();
      });
      return () => window.cancelAnimationFrame(raf);
    }
  }, [autoFocus, focusSignal]);

  useEffect(() => {
    if ((streamingText && streamingText.length > 0) || isWaitingForAi) {
      setDrawerOpen(true);
    }
  }, [streamingText, isWaitingForAi]);

  useEffect(() => {
    if (!isWaitingForAi) {
      setThinkingSecs(0);
      return;
    }
    const id = window.setInterval(() => {
      setThinkingSecs((s) => s + 1);
    }, 1000);
    return () => window.clearInterval(id);
  }, [isWaitingForAi]);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [messages.length, streamingText, drawerOpen, expanded, isWaitingForAi, pendingPrompt]);

  // Direct inline chat dictation streaming — inserts live preview & final text straight into the chat input (no separate popup)
  useEffect(() => {
    const unsub = subscribeBacktextEvents((ev) => {
      if (ev.event !== 'voice_typing_state_changed') return;
      const p = ev.payload as VoiceTypingStatePayload;
      if (p.mode !== 'chat') return;

      if (p.active) {
        setDictating(true);
        setDictationBusy(false);
        setDictationStatus(p.status || null);
        if (p.text && p.text.trim()) {
          const base = preDictationDraftRef.current.trim();
          setInput(base ? `${base} ${p.text.trim()}` : p.text.trim());
        }
        return;
      }

      if (p.status === 'Abgebrochen') {
        setDictating(false);
        setDictationBusy(false);
        setDictationStatus(null);
        setInput(preDictationDraftRef.current);
        return;
      }

      if (p.status.includes('Transkribiert & bereinigt')) {
        setDictating(false);
        setDictationBusy(true);
        setDictationStatus(p.status);
        return;
      }

      setDictating(false);
      setDictationBusy(false);
      setDictationStatus(null);
      if (p.text && p.text.trim()) {
        const base = preDictationDraftRef.current.trim();
        setInput(base ? `${base} ${p.text.trim()}` : p.text.trim());
        window.requestAnimationFrame(() => inputRef.current?.focus());
      }
    });
    return unsub;
  }, []);

  const handleToggleChatMic = useCallback(async () => {
    if (dictationBusy) return;
    if (!dictatingRef.current) {
      preDictationDraftRef.current = input;
      setDictationBusy(true);
      try {
        const res = await callRpc('toggle_voice_typing', {
          mode: 'chat',
        });
        setDictating(res.active);
        if (res.active) {
          setDictationStatus(lang === 'de' ? 'Hört zu · Enter übernimmt' : 'Listening · Enter to insert');
          window.requestAnimationFrame(() => inputRef.current?.focus());
        } else if (res.entry?.cleaned_text) {
          const base = preDictationDraftRef.current.trim();
          setInput(base ? `${base} ${res.entry.cleaned_text}` : res.entry.cleaned_text);
          window.requestAnimationFrame(() => inputRef.current?.focus());
        }
      } catch {
        setDictating(false);
        setDictationStatus(null);
      } finally {
        setDictationBusy(false);
      }
    } else {
      setDictationBusy(true);
      setDictationStatus(lang === 'de' ? 'Transkribiert…' : 'Transcribing…');
      try {
        const res = await callRpc('toggle_voice_typing', {
          mode: 'chat',
        });
        setDictating(res.active);
        setDictationStatus(null);
        if (!res.active && res.entry?.cleaned_text) {
          const base = preDictationDraftRef.current.trim();
          setInput(base ? `${base} ${res.entry.cleaned_text}` : res.entry.cleaned_text);
          window.requestAnimationFrame(() => inputRef.current?.focus());
        }
      } catch {
        setDictating(false);
        setDictationStatus(null);
      } finally {
        setDictationBusy(false);
      }
    }
  }, [dictationBusy, input, lang]);

  const handleCancelChatMic = useCallback(async () => {
    setDictating(false);
    setDictationBusy(false);
    setDictationStatus(null);
    setInput(preDictationDraftRef.current);
    try {
      await callRpc('cancel_dictation');
    } catch {
      // ignore
    }
    window.requestAnimationFrame(() => inputRef.current?.focus());
  }, []);

  // Capture Enter (stop & insert) and Escape (cancel) anywhere in window while chat voice dictation is active
  useEffect(() => {
    if (!dictating) return;
    const onGlobalDictKey = (e: KeyboardEvent) => {
      if (e.key === 'Enter' && !e.shiftKey) {
        e.preventDefault();
        e.stopPropagation();
        void handleToggleChatMic();
      } else if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        void handleCancelChatMic();
      }
    };
    window.addEventListener('keydown', onGlobalDictKey, true);
    return () => window.removeEventListener('keydown', onGlobalDictKey, true);
  }, [dictating, handleToggleChatMic, handleCancelChatMic]);

  const availableRecipes = useMemo(() => {
    const base =
      scopeFilter === 'single_meeting'
        ? recipes.filter((r) => r.scope === 'single_meeting' || r.is_favorite)
        : recipes;
    if (!input.startsWith('/')) return base;
    const firstToken = input.split(/\s+/)[0].toLowerCase();
    const query = firstToken.slice(1);
    if (!query) return base;
    return base.filter(
      (r) =>
        r.slug.toLowerCase().includes(firstToken) ||
        r.name_de.toLowerCase().includes(query) ||
        r.name_en.toLowerCase().includes(query),
    );
  }, [recipes, scopeFilter, input]);

  useEffect(() => {
    setSelectedIdx(0);
  }, [input, availableRecipes.length, showSlash]);

  const isSlashMenuVisible =
    (showSlash || (input.startsWith('/') && !/\s/.test(input))) &&
    availableRecipes.length > 0;

  const quickChips = useMemo(
    () =>
      recipes
        .filter((r) =>
          scopeFilter === 'single_meeting' ? r.scope === 'single_meeting' : r.is_favorite,
        )
        .slice(0, compact ? 4 : 5),
    [recipes, scopeFilter, compact],
  );

  const runPrompt = async (rawValue: string, explicitSlug?: string) => {
    const val = rawValue.trim();
    if (!val || busy) return;
    const slug = explicitSlug ?? (val.startsWith('/') ? val.split(/\s+/)[0] : undefined);
    setInput('');
    setShowSlash(false);
    setDrawerOpen(true);
    setPendingPrompt({ text: val, slug });
    try {
      await onExecute(val, slug);
    } catch (err) {
      if (!String(err).includes('AI_RUN_CANCELLED')) {
        throw err;
      }
    } finally {
      setPendingPrompt(null);
    }
  };

  const submitCurrentInput = async () => {
    if (dictating) {
      await handleToggleChatMic();
      return;
    }
    if (!input.trim() || busy) return;
    if (isSlashMenuVisible && input.startsWith('/') && !/\s/.test(input)) {
      const exact = availableRecipes.find(
        (r) => r.slug.toLowerCase() === input.trim().toLowerCase(),
      );
      const chosen = exact ?? availableRecipes[selectedIdx] ?? availableRecipes[0];
      if (chosen) {
        await runPrompt(chosen.slug, chosen.slug);
        return;
      }
    }
    await runPrompt(input);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    await submitCurrentInput();
  };

  const handleSelectRecipe = async (rec: Recipe) => {
    await runPrompt(rec.slug, rec.slug);
  };

  const handleCopyMessage = async (msg: ChatMessage) => {
    try {
      await navigator.clipboard.writeText(msg.content);
      setCopiedId(msg.id);
      window.setTimeout(() => setCopiedId((prev) => (prev === msg.id ? null : prev)), 1600);
    } catch {
      // ignore clipboard errors in restricted environments
    }
  };

  const handleApplyMessageToNotes = async (msg: ChatMessage) => {
    if (!onApplyToNotes) return;
    await onApplyToNotes(msg.content);
    setAppliedId(msg.id);
    window.setTimeout(() => setAppliedId((prev) => (prev === msg.id ? null : prev)), 1800);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (dictating) {
      if (e.key === 'Enter' && !e.shiftKey) {
        e.preventDefault();
        void handleToggleChatMic();
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        void handleCancelChatMic();
        return;
      }
    }

    if (isSlashMenuVisible) {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setSelectedIdx((prev) => (prev + 1) % availableRecipes.length);
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setSelectedIdx((prev) => (prev - 1 + availableRecipes.length) % availableRecipes.length);
        return;
      }
      if (e.key === 'Tab') {
        e.preventDefault();
        const chosen = availableRecipes[selectedIdx] ?? availableRecipes[0];
        if (chosen) {
          setInput(`${chosen.slug} `);
          setShowSlash(false);
          window.requestAnimationFrame(() => {
            if (inputRef.current) {
              const len = chosen.slug.length + 1;
              inputRef.current.setSelectionRange(len, len);
            }
          });
        }
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setShowSlash(false);
        return;
      }
    } else if (e.key === 'Escape') {
      if (onEscape) {
        e.preventDefault();
        e.stopPropagation();
        onEscape();
      }
      return;
    }

    // Enter without Shift submits the chat prompt; Shift+Enter inserts a newline naturally.
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void submitCurrentInput();
    }
  };

  // Deduplicate user recipe bubble so `/follow-up-email` is never shown twice
  const renderUserPromptBody = (rawText: string, recipeSlug?: string | null) => {
    const cleanSlug = recipeSlug?.trim() || null;
    if (!cleanSlug) {
      return (
        <FormattedMarkdown
          text={rawText}
          transcript={transcript}
          onJumpToTranscript={onJumpToTranscript}
        />
      );
    }
    const trimmed = rawText.trim();
    const extraArgs = trimmed.toLowerCase().startsWith(cleanSlug.toLowerCase())
      ? trimmed.slice(cleanSlug.length).trim()
      : trimmed;
    const matchedRecipe = recipes.find((r) => r.slug.toLowerCase() === cleanSlug.toLowerCase());
    const friendlyName = matchedRecipe
      ? lang === 'de'
        ? matchedRecipe.name_de
        : matchedRecipe.name_en
      : null;

    return (
      <div className="chat-user-recipe-line">
        <span className="recipe-slug">{cleanSlug}</span>
        {extraArgs ? (
          <span style={{ whiteSpace: 'pre-wrap' }}>{extraArgs}</span>
        ) : friendlyName ? (
          <span className="chat-user-recipe-name">{friendlyName}</span>
        ) : null}
      </div>
    );
  };

  const showMessages = compact ? hasHistory && drawerOpen : hasHistory;

  return (
    <div
      className={
        minimalHover
          ? 'chat-panel chat-panel-hover'
          : compact
            ? `chat-panel chat-panel-compact ${expanded && drawerOpen ? 'chat-panel-expanded' : ''}`
            : 'chat-panel'
      }
    >
      {!compact && !minimalHover && (
        <div className="section-heading" style={{ marginBottom: 2 }}>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
            <Sparkles size={15} style={{ color: 'var(--accent-sage)' }} />
            {lang === 'de'
              ? 'KI-Assistent & Recipes (/ + Tab)'
              : 'AI Assistant & Recipes (/ + Tab)'}
          </span>
          <div style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
            <span className="mono-ts">{recipes.length} Recipes</span>
            {hasHistory && (
              <button
                type="button"
                id="toggle-chat-expand-btn"
                className="mini-btn"
                onClick={() => setExpanded((prev) => !prev)}
                title={
                  expanded
                    ? lang === 'de'
                      ? 'Chat verkleinern'
                      : 'Collapse chat height'
                    : lang === 'de'
                      ? 'Chat vergrößern'
                      : 'Expand chat height'
                }
                style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
              >
                {expanded ? <Minimize2 size={11} /> : <Maximize2 size={11} />}
                {expanded
                  ? lang === 'de'
                    ? 'Kleiner'
                    : 'Compact'
                  : lang === 'de'
                    ? 'Vergrößern'
                    : 'Expand'}
              </button>
            )}
          </div>
        </div>
      )}

      {scopeChip && (
        <div className="chat-scope-banner" id="active-chat-scope-chip">
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
            <FolderOpen size={13} style={{ color: 'var(--accent-sage)' }} />
            <strong>{lang === 'de' ? 'Kontext-Fokus:' : 'Chat Scope:'}</strong>
            <span>{scopeChip.label}</span>
          </span>
          <button
            type="button"
            className="mini-btn"
            onClick={scopeChip.onClear}
            style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
          >
            <X size={11} />
            {lang === 'de' ? 'Aufheben' : 'Clear'}
          </button>
        </div>
      )}

      {showMessages && (
        <div
          ref={scrollRef}
          className={`chat-thread-scroll ${compact ? 'compact' : ''} ${expanded ? 'expanded' : ''} ${
            minimalHover ? 'hover-thread' : ''
          }`}
        >
          {messages.map((msg) => {
            const isUser = msg.role === 'user';
            return (
              <div
                key={msg.id}
                className={`chat-bubble ${isUser ? 'user' : 'assistant'}`}
              >
                <div className="chat-bubble-header">
                  <span className="chat-bubble-author">
                    {!isUser && <Sparkles size={11} style={{ color: 'var(--accent-sage)' }} />}
                    <span>
                      {isUser
                        ? lang === 'de'
                          ? 'Du'
                          : 'You'
                        : 'backtext AI'}
                    </span>
                    {!isUser && msg.recipe_slug && (
                      <span className="recipe-slug">{msg.recipe_slug}</span>
                    )}
                  </span>
                  <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    <span className="mono-ts">
                      {new Date(msg.created_at).toLocaleTimeString([], {
                        hour: '2-digit',
                        minute: '2-digit',
                      })}
                    </span>
                    {!isUser && onApplyToNotes && (
                      <button
                        type="button"
                        className="chat-apply-btn"
                        onClick={() => handleApplyMessageToNotes(msg)}
                        title={
                          lang === 'de'
                            ? 'Antwort direkt in KI-Notizen übernehmen'
                            : 'Apply answer to AI Notes'
                        }
                      >
                        {appliedId === msg.id ? <Check size={11} /> : <FilePlus2 size={11} />}
                        <span>
                          {appliedId === msg.id
                            ? lang === 'de'
                              ? 'Übernommen'
                              : 'Applied'
                            : lang === 'de'
                              ? 'In KI-Notizen'
                              : 'Apply to Notes'}
                        </span>
                      </button>
                    )}
                    {!isUser && (
                      <button
                        type="button"
                        className="chat-copy-btn"
                        onClick={() => handleCopyMessage(msg)}
                        title={lang === 'de' ? 'Antwort kopieren' : 'Copy answer'}
                      >
                        {copiedId === msg.id ? <Check size={12} /> : <Copy size={12} />}
                      </button>
                    )}
                  </div>
                </div>
                {isUser ? (
                  renderUserPromptBody(msg.content, msg.recipe_slug)
                ) : (
                  <FormattedMarkdown
                    text={msg.content}
                    transcript={transcript}
                    onJumpToTranscript={onJumpToTranscript}
                  />
                )}
                {msg.sources && msg.sources.length > 0 && (
                  <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 4 }}>
                    {msg.sources.map((src, idx) => {
                      const canOpenMeeting = src.kind === 'meeting' && Boolean(onOpenMeeting);
                      return canOpenMeeting ? (
                        <button
                          key={`${src.ref_id}-${idx}`}
                          type="button"
                          className="pill pill-sage"
                          style={{ cursor: 'pointer', border: '1px solid rgba(47, 107, 83, 0.24)' }}
                          title={src.snippet}
                          onClick={() => onOpenMeeting?.(src.ref_id)}
                        >
                          <BookOpen size={11} />
                          {src.label.slice(0, 42)} ↗
                        </button>
                      ) : (
                        <span
                          key={`${src.ref_id}-${idx}`}
                          className="pill pill-neutral"
                          title={src.snippet}
                        >
                          <BookOpen size={11} />
                          {src.kind}: {src.label.slice(0, 42)}
                        </span>
                      );
                    })}
                  </div>
                )}
              </div>
            );
          })}
          {pendingPrompt &&
            !(
              messages.length > 0 &&
              messages[messages.length - 1].role === 'user' &&
              messages[messages.length - 1].content.trim() === pendingPrompt.text
            ) && (
              <div className="chat-bubble user optimistic" id="chat-optimistic-user-bubble">
                <div className="chat-bubble-header">
                  <span className="chat-bubble-author">
                    <span>{lang === 'de' ? 'Du' : 'You'}</span>
                  </span>
                </div>
                {renderUserPromptBody(pendingPrompt.text, pendingPrompt.slug)}
              </div>
            )}
          {streamingText && streamingText.length > 0 ? (
            <div className="chat-bubble assistant streaming" id="chat-streaming-bubble">
              <div className="chat-bubble-header">
                <span className="chat-bubble-author" style={{ color: 'var(--accent-sage)' }}>
                  <Loader2 size={11} className="spin-icon" />
                  {lang === 'de' ? 'backtext AI · antwortet…' : 'backtext AI · streaming…'}
                </span>
                {onCancel && (
                  <button
                    type="button"
                    id="chat-stream-stop-btn"
                    className="chat-stop-inline-btn"
                    onClick={onCancel}
                    title={lang === 'de' ? 'KI-Lauf anhalten' : 'Stop AI run'}
                  >
                    <Square size={10} fill="currentColor" />
                    <span>{lang === 'de' ? 'Anhalten' : 'Stop'}</span>
                  </button>
                )}
              </div>
              <FormattedMarkdown
                text={streamingText}
                transcript={transcript}
                onJumpToTranscript={onJumpToTranscript}
              />
            </div>
          ) : isWaitingForAi ? (
            <div
              className="chat-bubble assistant streaming chat-thinking-bubble"
              id="chat-thinking-bubble"
              role="status"
              aria-live="polite"
            >
              <div className="chat-bubble-header">
                <span className="chat-bubble-author" style={{ color: 'var(--accent-sage)' }}>
                  <Loader2 size={12} className="spin-icon" />
                  <span>
                    {lang === 'de'
                      ? 'backtext AI · verarbeitet Anfrage'
                      : 'backtext AI · processing request'}
                  </span>
                  <span className="thinking-dots" aria-hidden="true">
                    <span />
                    <span />
                    <span />
                  </span>
                </span>
                <div style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
                  {thinkingSecs > 0 && (
                    <span className="mono-ts">{thinkingSecs}s</span>
                  )}
                  {onCancel && (
                    <button
                      type="button"
                      id="chat-stream-stop-btn"
                      className="chat-stop-inline-btn"
                      onClick={onCancel}
                      title={lang === 'de' ? 'KI-Lauf anhalten' : 'Stop AI run'}
                    >
                      <Square size={10} fill="currentColor" />
                      <span>{lang === 'de' ? 'Anhalten' : 'Stop'}</span>
                    </button>
                  )}
                </div>
              </div>
              <div className="chat-thinking-hint">
                {thinkingSecs >= 4
                  ? lang === 'de'
                    ? 'Analysiert Transkript, Notizen & Kontext…'
                    : 'Analyzing transcript, notes & context…'
                  : lang === 'de'
                    ? 'Verbindet mit KI-Modell…'
                    : 'Connecting to AI model…'}
              </div>
            </div>
          ) : null}
        </div>
      )}

      {/* Quick Recipe Pills Strip + Compact History & Expand Toggles (hidden in sleek minimal Hover mode) */}
      {!minimalHover && (
        <div className="chat-quick-strip">
          <div className="recipe-chips-row">
            {quickChips.map((rec) => (
              <button
                key={rec.id}
                type="button"
                className="recipe-chip"
                disabled={isWaitingForAi}
                onClick={() => handleSelectRecipe(rec)}
                title={lang === 'de' ? rec.description_de : rec.description_en}
              >
                <span className="recipe-slug">{rec.slug}</span>
                <span>{lang === 'de' ? rec.name_de : rec.name_en}</span>
              </button>
            ))}
          </div>

          {compact && hasHistory && (
            <div style={{ display: 'inline-flex', alignItems: 'center', gap: 5, flexShrink: 0 }}>
              <button
                type="button"
                id="toggle-chat-expand-btn"
                className={`mini-btn ${expanded && drawerOpen ? 'active-choice' : ''}`}
                onClick={() => {
                  if (!drawerOpen) {
                    setDrawerOpen(true);
                    setExpanded(true);
                  } else {
                    setExpanded((prev) => !prev);
                  }
                }}
                title={
                  expanded && drawerOpen
                    ? lang === 'de'
                      ? 'Chat verkleinern'
                      : 'Compact chat'
                    : lang === 'de'
                      ? 'Chat vergrößern'
                      : 'Expand chat'
                }
                style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
              >
                {expanded && drawerOpen ? <Minimize2 size={11} /> : <Maximize2 size={11} />}
                {expanded && drawerOpen
                  ? lang === 'de'
                    ? 'Kleiner'
                    : 'Compact'
                  : lang === 'de'
                    ? 'Größer'
                    : 'Expand'}
              </button>
              <button
                type="button"
                className={`mini-btn ${isWaitingForAi ? 'active-choice' : ''}`}
                onClick={() => setDrawerOpen((prev) => !prev)}
                style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
              >
                {isWaitingForAi ? (
                  <>
                    <Loader2 size={11} className="spin-icon" />
                    {lang === 'de' ? 'Verarbeitet…' : 'Thinking…'}
                  </>
                ) : (
                  <>
                    {drawerOpen ? <ChevronDown size={12} /> : <ChevronUp size={12} />}
                    Chat ({messages.length})
                  </>
                )}
              </button>
            </div>
          )}
        </div>
      )}

      {/* Composer with Slash Menu, Tab Autocomplete & Direct Inline Voice Dictation */}
      <form className="chat-input-wrap" onSubmit={handleSubmit}>
        {isSlashMenuVisible && (
          <div className="slash-menu" role="listbox" aria-label="Recipes">
            <div className="slash-menu-list">
              {availableRecipes.map((rec, idx) => (
                <button
                  key={rec.id}
                  type="button"
                  role="option"
                  aria-selected={idx === selectedIdx}
                  className={`slash-item ${idx === selectedIdx ? 'active' : ''}`}
                  onMouseEnter={() => setSelectedIdx(idx)}
                  onClick={() => handleSelectRecipe(rec)}
                >
                  <div style={{ minWidth: 0 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                      <span className="recipe-slug">{rec.slug}</span>
                      <span style={{ fontWeight: 600, fontSize: 13 }}>
                        {lang === 'de' ? rec.name_de : rec.name_en}
                      </span>
                    </div>
                    <div
                      style={{
                        fontSize: 12,
                        color: 'var(--text-secondary)',
                        marginTop: 2,
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                        whiteSpace: 'nowrap',
                      }}
                    >
                      {lang === 'de' ? rec.description_de : rec.description_en}
                    </div>
                  </div>
                  <span className="pill pill-neutral" style={{ flexShrink: 0 }}>
                    {idx === selectedIdx ? 'Tab ↹' : rec.scope.replace('_', ' ')}
                  </span>
                </button>
              ))}
            </div>
            <div className="slash-menu-footer">
              <span>↑↓ {lang === 'de' ? 'Wählen' : 'Select'}</span>
              <span>Tab {lang === 'de' ? 'Vervollständigen' : 'Autocomplete'}</span>
              <span>Enter {lang === 'de' ? 'Ausführen' : 'Run'}</span>
              <span>Esc {lang === 'de' ? 'Schließen' : 'Close'}</span>
            </div>
          </div>
        )}

        {minimalHover ? (
          <div
            className={`hover-composer-box ${isWaitingForAi ? 'is-busy' : ''} ${
              dictating ? 'is-dictating' : ''
            }`}
          >
            <textarea
              ref={inputRef}
              id="recipe-chat-input"
              className="hover-composer-input"
              rows={1}
              value={input}
              onChange={(e) => {
                const v = e.target.value;
                setInput(v);
                if (v.startsWith('/') && !/\s/.test(v)) {
                  setShowSlash(true);
                } else if (!v.startsWith('/') || /\s/.test(v)) {
                  setShowSlash(false);
                }
              }}
              onKeyDown={handleKeyDown}
              placeholder={
                isWaitingForAi
                  ? lang === 'de'
                    ? 'KI verarbeitet deine Anfrage…'
                    : 'AI is processing…'
                  : dictating
                    ? lang === 'de'
                      ? 'Sprich jetzt — Enter zum Übernehmen, Esc zum Abbrechen…'
                      : 'Speak now — Enter to insert, Esc to cancel…'
                    : placeholderOverride ||
                      (lang === 'de'
                        ? 'Frag backtext etwas… (Shift+Enter für Zeilenumbruch)'
                        : 'Ask backtext anything… (Shift+Enter for new line)')
              }
              disabled={isWaitingForAi}
              autoComplete="off"
            />

            <div className="hover-composer-toolbar">
              <div className="hover-composer-actions">
                <button
                  type="button"
                  id="toggle-slash-recipes-btn"
                  className={`hover-ghost-icon ${isSlashMenuVisible ? 'active' : ''}`}
                  disabled={isWaitingForAi}
                  title={lang === 'de' ? 'Recipes (/)' : 'Recipes (/)'}
                  onClick={() => {
                    setShowSlash((prev) => !prev);
                    inputRef.current?.focus();
                  }}
                >
                  <Slash size={15} />
                </button>

                <button
                  type="button"
                  id="chat-voice-mic-btn"
                  className={`hover-ghost-icon ${dictating ? 'recording' : ''}`}
                  disabled={isWaitingForAi || dictationBusy}
                  onClick={() => void handleToggleChatMic()}
                  title={
                    dictating
                      ? lang === 'de'
                        ? 'Diktat beenden & übernehmen (Enter)'
                        : 'Stop & insert (Enter)'
                      : lang === 'de'
                        ? 'Direkt in Eingabefeld diktieren'
                        : 'Dictate directly into input'
                  }
                >
                  {dictating ? <Square size={13} /> : <Mic size={15} />}
                </button>

                {dictating && (
                  <span className="hover-dictation-hint" id="chat-inline-dictation-badge">
                    <span className="status-dot recording" />
                    {lang === 'de' ? 'Enter übernimmt · Esc bricht ab' : 'Enter inserts · Esc cancels'}
                  </span>
                )}
                {!dictating && dictationStatus && (
                  <span className="hover-dictation-hint">{dictationStatus}</span>
                )}
                {!dictating && !dictationStatus && hoverContextSlot}
              </div>

              {isWaitingForAi && onCancel ? (
                <button
                  type="button"
                  id="recipe-chat-stop-btn"
                  className="hover-send-circle stop ready"
                  onClick={onCancel}
                  title={lang === 'de' ? 'KI-Lauf anhalten' : 'Stop AI run'}
                  aria-label={lang === 'de' ? 'KI-Lauf anhalten' : 'Stop AI run'}
                >
                  <Square size={12} fill="currentColor" />
                </button>
              ) : (
                <button
                  type="submit"
                  id="recipe-chat-submit"
                  className={`hover-send-circle ${isWaitingForAi ? 'busy' : ''} ${
                    dictating || input.trim() ? 'ready' : ''
                  }`}
                  disabled={isWaitingForAi || (!dictating && !input.trim())}
                  title={
                    dictating
                      ? lang === 'de'
                        ? 'Diktat übernehmen (Enter)'
                        : 'Finish dictation (Enter)'
                      : t(lang, 'send')
                  }
                >
                  {isWaitingForAi ? (
                    <Loader2 size={15} className="spin-icon" />
                  ) : (
                    <ArrowUp size={16} strokeWidth={2.2} />
                  )}
                </button>
              )}
            </div>
          </div>
        ) : (
          <div
            className={`chat-composer ${isWaitingForAi ? 'is-busy' : ''} ${
              dictating ? 'is-dictating' : ''
            }`}
          >
            <button
              type="button"
              id="toggle-slash-recipes-btn"
              className={`composer-slash-btn ${isSlashMenuVisible ? 'active' : ''}`}
              disabled={isWaitingForAi}
              title={
                lang === 'de'
                  ? 'Recipes öffnen (/ tippen, Tab zum Vervollständigen)'
                  : 'Open Recipes (type /, Tab to complete)'
              }
              onClick={() => {
                setShowSlash((prev) => !prev);
                inputRef.current?.focus();
              }}
            >
              <Slash size={13} />
            </button>

            <textarea
              ref={inputRef}
              id="recipe-chat-input"
              className="composer-input"
              rows={1}
              value={input}
              onChange={(e) => {
                const v = e.target.value;
                setInput(v);
                if (v.startsWith('/') && !/\s/.test(v)) {
                  setShowSlash(true);
                } else if (!v.startsWith('/') || /\s/.test(v)) {
                  setShowSlash(false);
                }
              }}
              onKeyDown={handleKeyDown}
              placeholder={
                isWaitingForAi
                  ? lang === 'de'
                    ? 'KI verarbeitet deine Anfrage…'
                    : 'AI is processing your request…'
                  : dictating
                    ? lang === 'de'
                      ? 'Diktat aktiv — Enter übernimmt Text, Esc bricht ab…'
                      : 'Listening — Enter inserts text, Esc cancels…'
                    : dictationStatus
                      ? dictationStatus
                      : scopeChip
                        ? lang === 'de'
                          ? `Frage über „${scopeChip.label}“ stellen…`
                          : `Ask across "${scopeChip.label}"…`
                        : compact
                          ? lang === 'de'
                            ? 'Frage zum Meeting, /rewrite oder / Recipe… (Shift+Enter: Umbruch)'
                            : 'Ask about this meeting, /rewrite, or / Recipe… (Shift+Enter: new line)'
                          : t(lang, 'chatPlaceholder')
              }
              disabled={isWaitingForAi}
              autoComplete="off"
            />

            {dictating && (
              <span
                id="chat-inline-dictation-badge"
                className="pill pill-terracotta"
                style={{ fontSize: 10.8, padding: '2px 7px', flexShrink: 0 }}
              >
                <span className="status-dot recording" />
                {lang === 'de' ? 'Enter ↵' : 'Enter ↵'}
              </span>
            )}

            <button
              type="button"
              id="chat-voice-mic-btn"
              className={`composer-mic-btn ${dictating ? 'active' : ''}`}
              disabled={isWaitingForAi || dictationBusy}
              onClick={() => void handleToggleChatMic()}
              title={
                dictating
                  ? lang === 'de'
                    ? 'Diktat beenden & Text übernehmen (Enter)'
                    : 'Stop dictation & insert text (Enter)'
                  : lang === 'de'
                    ? 'Direkt in Chat diktieren'
                    : 'Dictate directly into chat'
              }
            >
              {dictating ? <Square size={12} /> : <Mic size={14} />}
            </button>

            {isWaitingForAi && onCancel ? (
              <button
                type="button"
                id="recipe-chat-stop-btn"
                className="composer-send-btn stop"
                onClick={onCancel}
                title={lang === 'de' ? 'KI-Lauf anhalten' : 'Stop AI run'}
                aria-label={lang === 'de' ? 'KI-Lauf anhalten' : 'Stop AI run'}
              >
                <Square size={12} fill="currentColor" />
              </button>
            ) : (
              <button
                type="submit"
                id="recipe-chat-submit"
                className={`composer-send-btn ${isWaitingForAi ? 'busy' : ''}`}
                disabled={isWaitingForAi || (!dictating && !input.trim())}
                title={
                  dictating
                    ? lang === 'de'
                      ? 'Diktat übernehmen (Enter)'
                      : 'Insert dictation (Enter)'
                    : isWaitingForAi
                      ? lang === 'de'
                        ? 'Verarbeitet…'
                        : 'Processing…'
                      : t(lang, 'send')
                }
              >
                {isWaitingForAi ? <Loader2 size={14} className="spin-icon" /> : <Send size={14} />}
              </button>
            )}
          </div>
        )}
      </form>
    </div>
  );
};
