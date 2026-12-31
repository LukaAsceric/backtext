import React, { useEffect, useState } from 'react';
import { EyeOff, X } from 'lucide-react';
import type {
  AiProviderSettings,
  ChatMessage,
  ContextSnapshot,
  Language,
  Recipe,
} from '../types';
import { hideNativeHoverOverlay, subscribeHoverShown } from '../lib/ipc';
import { ChatModelSwitcher } from './ChatModelSwitcher';
import { RecipeChatBar } from './RecipeChatBar';

interface HoverModalProps {
  open: boolean;
  standaloneWindow?: boolean;
  lang: Language;
  frontSnapshot: ContextSnapshot | undefined;
  recipes: Recipe[];
  messages: ChatMessage[];
  streamingText?: string | null;
  busy: boolean;
  onClose: () => void;
  onExecute: (input: string, recipeSlug?: string) => Promise<void>;
  onCancel?: () => void;
  aiSettings?: AiProviderSettings;
  ollamaModels?: string[];
  onSaveAiSettings?: (next: AiProviderSettings) => Promise<void>;
  onFetchProviderModels?: (provider: string) => Promise<string[]>;
}

export const HoverModal: React.FC<HoverModalProps> = ({
  open,
  standaloneWindow = false,
  lang,
  frontSnapshot,
  recipes,
  messages,
  streamingText,
  busy,
  onClose,
  onExecute,
  onCancel,
  aiSettings,
  ollamaModels,
  onSaveAiSettings,
  onFetchProviderModels,
}) => {
  const [focusSignal, setFocusSignal] = useState(0);

  useEffect(() => {
    if (open || standaloneWindow) {
      setFocusSignal((n) => n + 1);
    }
  }, [open, standaloneWindow]);

  useEffect(() => {
    if (!open && !standaloneWindow) return;
    const bumpFocus = () => setFocusSignal((n) => n + 1);
    window.addEventListener('focus', bumpFocus);
    const unsub = subscribeHoverShown(bumpFocus);
    return () => {
      window.removeEventListener('focus', bumpFocus);
      unsub();
    };
  }, [open, standaloneWindow]);

  if (!open && !standaloneWindow) return null;

  const handleDismiss = async () => {
    if (standaloneWindow) {
      await hideNativeHoverOverlay();
    } else {
      onClose();
    }
  };

  const dialog = (
    <div
      className={`hover-dialog hover-dialog-minimal ${standaloneWindow ? 'standalone' : ''}`}
      id="hover-assistant-dialog"
    >
      <div className="hover-minimal-topbar">
        <div className="hover-minimal-brand">
          <span
            className="hover-stealth-dot"
            title={
              lang === 'de'
                ? 'Unsichtbar bei Screen-Sharing (NSWindowSharingNone)'
                : 'Hidden from Screen Sharing'
            }
          >
            <EyeOff size={12} />
          </span>
          <span>backtext</span>
          {frontSnapshot?.app_name && (
            <span className="hover-minimal-context-title">
              · {frontSnapshot.app_name}
              {frontSnapshot.window_title ? ` — ${frontSnapshot.window_title.slice(0, 42)}` : ''}
            </span>
          )}
        </div>
        <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
          {aiSettings && onSaveAiSettings && onFetchProviderModels && (
            <ChatModelSwitcher
              idPrefix="hover-chat-model"
              lang={lang}
              aiSettings={aiSettings}
              ollamaModels={ollamaModels}
              placement="down"
              onSaveAiSettings={onSaveAiSettings}
              onFetchProviderModels={onFetchProviderModels}
            />
          )}
          <button
            type="button"
            className="hover-close-btn"
            onClick={handleDismiss}
            title="ESC"
            aria-label="Close"
          >
            <X size={13} />
          </button>
        </div>
      </div>

      <RecipeChatBar
        lang={lang}
        scopeFilter="all"
        minimalHover
        autoFocus
        focusSignal={focusSignal}
        recipes={recipes}
        messages={messages}
        streamingText={streamingText}
        busy={busy}
        onExecute={onExecute}
        onCancel={onCancel}
        onEscape={handleDismiss}
      />
    </div>
  );

  if (standaloneWindow) {
    return dialog;
  }

  return (
    <div className="hover-backdrop" onClick={handleDismiss}>
      <div onClick={(e) => e.stopPropagation()}>{dialog}</div>
    </div>
  );
};
