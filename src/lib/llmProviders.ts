import type { AiProviderSettings } from '../types';

export interface CompatLlmProvider {
  id: string;
  label: string;
  /** Documented models. The first one is the default. */
  models: readonly string[];
  keyPlaceholder: string;
}

/**
 * Mirrors `COMPAT_LLM_PROVIDERS` in `crates/backtext-core/src/llm_providers.rs`.
 * `llm_providers.test.tsx` checks that both match.
 */
export const COMPAT_LLM_PROVIDERS: readonly CompatLlmProvider[] = [
  {
    id: 'deepseek',
    label: 'DeepSeek',
    models: ['deepseek-flash', 'deepseek-v4-pro'],
    keyPlaceholder: 'sk-…',
  },
  {
    id: 'mistral',
    label: 'Mistral AI',
    models: ['mistral-large-latest', 'mistral-5-flash'],
    keyPlaceholder: 'API-Key',
  },
  {
    id: 'xai',
    label: 'xAI Grok',
    models: ['grok-4.7', 'grok-4.6'],
    keyPlaceholder: 'xai-…',
  },
  {
    id: 'groq',
    label: 'Groq',
    models: ['openai/gpt-oss-120b', 'openai/gpt-oss-20b', 'llama-3.3-70b-versatile'],
    keyPlaceholder: 'gsk_…',
  },
  {
    id: 'cohere',
    label: 'Cohere',
    models: ['command-a-plus-05-2026'],
    keyPlaceholder: 'API-Key',
  },
  {
    id: 'moonshot',
    label: 'Moonshot Kimi',
    models: ['kimi-k3.2-flash', 'kimi-k3.1-pro', 'kimi-k3'],
    keyPlaceholder: 'sk-…',
  },
  {
    id: 'qwen',
    label: 'Alibaba Qwen',
    models: ['qwen3.7-plus', 'qwen3.8-flash'],
    keyPlaceholder: 'sk-…',
  },
  {
    id: 'zai',
    label: 'Z.ai GLM',
    models: ['glm-5.4', 'glm-5.3-flash', 'glm-5.3'],
    keyPlaceholder: 'API-Key',
  },
  {
    id: 'minimax',
    label: 'MiniMax',
    models: ['MiniMax-M3.1-Flash', 'MiniMax-M3'],
    keyPlaceholder: 'API-Key',
  },
  {
    id: 'together',
    label: 'Together AI',
    models: [
      'deepseek-ai/DeepSeek-V4.1-Flash-1214',
      'zai-org/GLM-5.3-Flash',
      'moonshotai/Kimi-K3',
    ],
    keyPlaceholder: 'API-Key',
  },
  {
    id: 'fireworks',
    label: 'Fireworks AI',
    models: ['accounts/fireworks/models/glm-5p3-flash'],
    keyPlaceholder: 'fw_…',
  },
  {
    id: 'cerebras',
    label: 'Cerebras',
    models: ['gpt-oss-120b', 'qwen-3.8-27b'],
    keyPlaceholder: 'csk-…',
  },
];

const compatEntries = <T>(pick: (p: CompatLlmProvider) => T): Record<string, T> =>
  Object.fromEntries(COMPAT_LLM_PROVIDERS.map((p) => [p.id, pick(p)]));

export const LLM_PROVIDER_LABELS: Record<string, string> = {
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
  ...compatEntries((p) => p.label),
};

export const LLM_PROVIDER_DEFAULT_MODELS: Record<string, string> = {
  hybrid_auto: 'claude-sonnet-5-6',
  claude_cli: 'sonnet',
  codex_cli: 'default',
  antigravity_cli: 'default',
  openrouter: 'anthropic/claude-sonnet-5.6',
  primalabs: 'primalabs-ai/DeepSeek-V4.1-Flash-1017',
  anthropic: 'claude-sonnet-5-6',
  openai: 'gpt-6-luna',
  gemini: 'gemini-3.8-flash',
  local_ollama: 'qwen3:8b',
  ...compatEntries((p) => p.models[0]),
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
    'anthropic/claude-sonnet-5.6',
    'openai/gpt-6-luna',
    'google/gemini-3.8-flash',
    'openrouter/auto',
  ],
  anthropic: ['claude-sonnet-5-6', 'claude-opus-5-6', 'claude-haiku-5-5'],
  openai: ['gpt-6-luna'],
  gemini: ['gemini-3.8-flash', 'gemini-3.5-flash-lite', 'gemini-3.1-pro-preview'],
  ...compatEntries((p) => [...p.models]),
};

/** Whether an API key for this provider is stored. CLIs, Ollama and custom endpoints need none. */
export function hasProviderKey(provider: string, settings: AiProviderSettings): boolean {
  switch (provider) {
    case 'openrouter':
      return Boolean(settings.openrouter_api_key_set);
    case 'primalabs':
      return Boolean(settings.primalabs_api_key_set);
    case 'anthropic':
      return Boolean(settings.anthropic_api_key_set);
    case 'openai':
      return Boolean(settings.openai_api_key_set);
    case 'gemini':
      return Boolean(settings.gemini_api_key_set);
    case 'deepgram':
      return Boolean(settings.deepgram_api_key_set);
    case 'groq':
      return Boolean(settings.groq_api_key_set);
    default:
      return (settings.connected_llm_providers ?? []).includes(provider);
  }
}

/**
 * Whether the automatic mode has a key to work with. A Groq key alone does not count: it was
 * stored for speech-to-text, so the automatic mode never sends text to Groq.
 */
export function hasKeyForAutoMode(settings: AiProviderSettings): boolean {
  return (
    ['openrouter', 'primalabs', 'anthropic', 'openai', 'gemini'].some((id) =>
      hasProviderKey(id, settings),
    ) || COMPAT_LLM_PROVIDERS.some((p) => p.id !== 'groq' && hasProviderKey(p.id, settings))
  );
}
