import React, { useEffect, useMemo, useRef, useState } from 'react';
import { ChevronDown, Cpu, RotateCcw } from 'lucide-react';
import type { AiProviderSettings, Language } from '../types';
import { ModelCombobox } from './ModelCombobox';

export const LLM_PROVIDER_DEFAULT_MODELS: Record<string, string> = {
  hybrid_auto: 'claude-sonnet-4-20250514',
  claude_cli: 'sonnet',
  codex_cli: 'default',
  antigravity_cli: 'default',
  openrouter: 'anthropic/claude-sonnet-4',
  primalabs: 'primalabs-ai/DeepSeek-V4.1-Flash-1017',
  anthropic: 'claude-sonnet-4-20250514',
  openai: 'gpt-4o-mini',
  gemini: 'gemini-2.5-flash',
  local_ollama: 'qwen3:8b',
};

export const LLM_PROVIDER_PRESET_MODELS: Record<string, string[]> = {
  claude_cli: [
    'default',
    'sonnet',
    'opus',
    'haiku',
    'fable',
    'claude-sonnet-5-5',
    'claude-opus-5-5',
    'claude-haiku-5-5',
  ],
  codex_cli: [
    'default',
    'gpt-6.2-sol',
    'gpt-6.2-astra',
    'gpt-6.1-sol',
    'gpt-6.1-terra',
    'gpt-6-luna',
  ],
  antigravity_cli: [
    'default',
    'gemini-3.8-flash-high',
    'gemini-3.8-flash-medium',
    'gemini-3.8-flash-low',
    'gemini-3.1-pro-high',
    'claude-sonnet-4-6',
    'claude-opus-4-6-thinking',
  ],
  openrouter: [
    'anthropic/claude-sonnet-4',
    'openai/gpt-4o-mini',
    'openai/gpt-4.1',
    'google/gemini-2.5-flash',
    'openrouter/auto',
  ],
  anthropic: ['claude-sonnet-4-20250514', 'claude-3-7-sonnet-latest', 'claude-3-5-haiku-latest'],
  openai: ['gpt-4o-mini', 'gpt-4.1', 'gpt-4.1-mini', 'o4-mini'],
  gemini: ['gemini-2.5-flash', 'gemini-2.5-pro', 'gemini-2.0-flash'],
};

const PROVIDER_SHORT_LABELS: Record<string, string> = {
  hybrid_auto: 'Auto',
  claude_cli: 'Claude CLI',
  codex_cli: 'Codex CLI',
  antigravity_cli: 'Antigravity',
  openrouter: 'OpenRouter',
  primalabs: 'PrimaLabs',
  anthropic: 'Anthropic',
  openai: 'OpenAI',
  gemini: 'Gemini',
  local_ollama: 'Ollama',
};

function resolveProviderLabel(provider: string, aiSettings: AiProviderSettings): string {
  if (provider.startsWith('custom:')) {
    const id = provider.slice('custom:'.length);
    const ep = (aiSettings.custom_llm_endpoints ?? []).find((e) => e.id === id);
    if (ep?.name) return ep.name;
  }
  return PROVIDER_SHORT_LABELS[provider] || provider || 'Auto';
}

function shortenModelBadge(
  provider: string,
  model: string,
  aiSettings: AiProviderSettings,
): string {
  const m = model.trim();
  if (!m || m === 'default') {
    const provLabel = resolveProviderLabel(provider, aiSettings);
    return m === 'default' ? `${provLabel} · Std` : provLabel;
  }
  const tail = m.includes('/') ? m.slice(m.lastIndexOf('/') + 1) : m;
  return tail.length > 22 ? `${tail.slice(0, 21)}…` : tail;
}

interface ChatModelSwitcherProps {
  idPrefix?: string;
  lang: Language;
  aiSettings: AiProviderSettings;
  ollamaModels?: string[];
  placement?: 'up' | 'down';
  onSaveAiSettings: (next: AiProviderSettings) => Promise<void>;
  onFetchProviderModels: (provider: string) => Promise<string[]>;
}

/**
 * Compact inline Chat model selector (used in UnifiedCommandDock and HoverModal).
 * Edits ONLY `chat_llm_provider` and `chat_llm_model` so Chat model choice stays
 * completely independent from Dictation polishing and main settings.
 */
export const ChatModelSwitcher: React.FC<ChatModelSwitcherProps> = ({
  idPrefix = 'chat-model',
  lang,
  aiSettings,
  ollamaModels = [],
  placement = 'up',
  onSaveAiSettings,
  onFetchProviderModels,
}) => {
  const [open, setOpen] = useState(false);
  const [fetchedModels, setFetchedModels] = useState<string[]>([]);
  const [fetchedForProvider, setFetchedForProvider] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const wrapRef = useRef<HTMLDivElement | null>(null);

  const customEndpoints = useMemo(
    () => aiSettings.custom_llm_endpoints ?? [],
    [aiSettings.custom_llm_endpoints],
  );
  const chatProviderOverride = (aiSettings.chat_llm_provider ?? '').trim();
  const chatModelOverride = (aiSettings.chat_llm_model ?? '').trim();
  const hasCustomOverride = Boolean(chatProviderOverride || chatModelOverride);

  const effectiveProvider = chatProviderOverride || aiSettings.llm_provider || 'hybrid_auto';
  const effectiveModel = chatModelOverride || aiSettings.llm_model || '';

  const badgeText = shortenModelBadge(effectiveProvider, effectiveModel, aiSettings);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        setOpen(false);
      }
    };
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    if (fetchedForProvider === effectiveProvider) return;
    let cancelled = false;
    setLoading(true);
    onFetchProviderModels(effectiveProvider)
      .then((list) => {
        if (!cancelled) {
          setFetchedModels(list);
          setFetchedForProvider(effectiveProvider);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setFetchedModels([]);
          setFetchedForProvider(effectiveProvider);
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, effectiveProvider, fetchedForProvider, onFetchProviderModels]);

  const modelOptions = useMemo(() => {
    if (fetchedForProvider === effectiveProvider && fetchedModels.length > 0) {
      return Array.from(new Set(fetchedModels));
    }
    if (effectiveProvider.startsWith('custom:')) {
      const id = effectiveProvider.slice('custom:'.length);
      const ep = customEndpoints.find((e) => e.id === id);
      const defaults = ep?.default_model ? [ep.default_model] : [];
      return Array.from(new Set([...defaults, ...(effectiveModel ? [effectiveModel] : [])]));
    }
    if (effectiveProvider === 'local_ollama') {
      return Array.from(new Set([...ollamaModels, ...(effectiveModel ? [effectiveModel] : [])]));
    }
    const presets = LLM_PROVIDER_PRESET_MODELS[effectiveProvider] ?? [];
    return Array.from(new Set([...presets, ...(effectiveModel ? [effectiveModel] : [])]));
  }, [
    fetchedForProvider,
    effectiveProvider,
    fetchedModels,
    customEndpoints,
    ollamaModels,
    effectiveModel,
  ]);

  const handleProviderChange = async (nextProvider: string) => {
    setFetchedForProvider(null);
    setFetchedModels([]);
    if (!nextProvider) {
      await onSaveAiSettings({
        ...aiSettings,
        chat_llm_provider: '',
        chat_llm_model: '',
      });
      return;
    }
    if (nextProvider.startsWith('custom:')) {
      const id = nextProvider.slice('custom:'.length);
      const ep = customEndpoints.find((e) => e.id === id);
      await onSaveAiSettings({
        ...aiSettings,
        chat_llm_provider: nextProvider,
        chat_llm_model: ep?.default_model ?? '',
      });
      return;
    }
    const defaultModel = LLM_PROVIDER_DEFAULT_MODELS[nextProvider] ?? '';
    await onSaveAiSettings({
      ...aiSettings,
      chat_llm_provider: nextProvider,
      chat_llm_model: nextProvider === 'primalabs' ? '' : defaultModel,
    });
  };

  const handleModelChange = async (nextModel: string) => {
    const trimmed = nextModel.trim();
    if (!trimmed) return;
    await onSaveAiSettings({
      ...aiSettings,
      chat_llm_provider: chatProviderOverride || effectiveProvider,
      chat_llm_model: trimmed,
    });
  };

  return (
    <div ref={wrapRef} style={{ position: 'relative' }}>
      <button
        type="button"
        id={`${idPrefix}-switcher-btn`}
        className={`mini-btn chat-model-trigger-btn ${open || hasCustomOverride ? 'active-choice' : ''}`}
        title={
          lang === 'de'
            ? 'Chat-Modell wählen (unabhängig vom Diktat-Modell)'
            : 'Choose Chat model (independent of Dictation model)'
        }
        onClick={() => setOpen((prev) => !prev)}
      >
        <Cpu size={11} style={{ flexShrink: 0 }} />
        <span className="truncate" style={{ maxWidth: 132 }}>
          {badgeText}
        </span>
        <ChevronDown size={10} style={{ flexShrink: 0, opacity: 0.72 }} />
      </button>

      {open && (
        <div
          id={`${idPrefix}-popover`}
          className={`chat-model-popover ${placement === 'down' ? 'placement-down' : 'placement-up'}`}
          onClick={(e) => e.stopPropagation()}
        >
          <div className="unified-dock-threads-head">
            <span>{lang === 'de' ? 'Chat-Modell' : 'Chat Model'}</span>
            {hasCustomOverride && (
              <button
                type="button"
                id={`${idPrefix}-reset-btn`}
                className="mini-btn"
                style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}
                onClick={() =>
                  void onSaveAiSettings({
                    ...aiSettings,
                    chat_llm_provider: '',
                    chat_llm_model: '',
                  })
                }
              >
                <RotateCcw size={10} />
                {lang === 'de' ? 'Standard' : 'Default'}
              </button>
            )}
          </div>

          <div className="mono-ts" style={{ fontSize: 10.8, lineHeight: 1.35 }}>
            {lang === 'de'
              ? 'Gilt nur für den Chat — Diktat-Feinschliff bleibt unabhängig.'
              : 'Applies to Chat only — Dictation polish stays independent.'}
          </div>

          <label className="settings-field-label" style={{ gap: 4 }}>
            <span style={{ fontSize: 11.4 }}>{lang === 'de' ? 'Provider' : 'Provider'}</span>
            <select
              id={`${idPrefix}-provider-select`}
              className="select-field"
              style={{ fontSize: 12, padding: '5px 8px' }}
              value={chatProviderOverride}
              onChange={(e) => void handleProviderChange(e.target.value)}
            >
              <option value="">
                {lang === 'de'
                  ? `Wie Haupt-LLM (${resolveProviderLabel(aiSettings.llm_provider, aiSettings)})`
                  : `Same as Main LLM (${resolveProviderLabel(aiSettings.llm_provider, aiSettings)})`}
              </option>
              <optgroup label={lang === 'de' ? 'Abo-CLIs' : 'Subscriptions'}>
                <option value="claude_cli">Claude Abo (claude CLI)</option>
                <option value="codex_cli">ChatGPT / Codex Abo (codex CLI)</option>
                <option value="antigravity_cli">Antigravity Abo (agy CLI)</option>
              </optgroup>
              <optgroup label={lang === 'de' ? 'API-Provider' : 'API Providers'}>
                <option value="openrouter">OpenRouter</option>
                <option value="primalabs">PrimaLabs</option>
                <option value="anthropic">Anthropic (API)</option>
                <option value="openai">OpenAI (API)</option>
                <option value="gemini">Google Gemini (API)</option>
              </optgroup>
              {customEndpoints.length > 0 && (
                <optgroup label={lang === 'de' ? 'Eigene Endpunkte' : 'Custom Endpoints'}>
                  {customEndpoints.map((ep) => (
                    <option key={ep.id} value={`custom:${ep.id}`}>
                      {ep.name}
                    </option>
                  ))}
                </optgroup>
              )}
              <optgroup label={lang === 'de' ? 'Lokal & Auto' : 'Local & Auto'}>
                <option value="local_ollama">Lokal via Ollama</option>
                <option value="hybrid_auto">Automatisch (Hybrid)</option>
              </optgroup>
            </select>
          </label>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <span style={{ fontSize: 11.4, fontWeight: 600 }}>
              {lang === 'de' ? 'Modell' : 'Model'}
            </span>
            <ModelCombobox
              id={`${idPrefix}-input`}
              value={effectiveModel}
              options={modelOptions}
              loading={loading}
              placeholder={
                lang === 'de' ? 'Modell wählen oder suchen…' : 'Search or pick a model…'
              }
              emptyLabel={lang === 'de' ? 'Kein passendes Modell' : 'No matching model'}
              refreshLabel={lang === 'de' ? 'Aktualisieren' : 'Refresh'}
              onChange={(next) => {
                void handleModelChange(next);
              }}
              onRefresh={async () => {
                setLoading(true);
                try {
                  const list = await onFetchProviderModels(effectiveProvider);
                  setFetchedModels(list);
                  setFetchedForProvider(effectiveProvider);
                } finally {
                  setLoading(false);
                }
              }}
            />
          </div>
        </div>
      )}
    </div>
  );
};
