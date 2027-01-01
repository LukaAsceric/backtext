import React from 'react';
import { COMPAT_LLM_PROVIDERS, hasProviderKey } from '../lib/llmProviders';
import type { AiProviderSettings, Language } from '../types';

interface ApiProviderOptionsProps {
  lang: Language;
  aiSettings: AiProviderSettings;
  /** Currently selected provider, which always stays visible. */
  selected: string;
  /** Hides further providers without a key, so that quick pickers stay short. */
  onlyConnected?: boolean;
}

/** `<optgroup>` with all LLM API providers, shared by every provider `<select>`. */
export const ApiProviderOptions: React.FC<ApiProviderOptionsProps> = ({
  lang,
  aiSettings,
  selected,
  onlyConnected = false,
}) => (
  <optgroup label={lang === 'de' ? 'API-Provider' : 'API Providers'}>
    <option value="openrouter">OpenRouter</option>
    <option value="primalabs">PrimaLabs (Zero Data Retention)</option>
    <option value="anthropic">Anthropic Claude (API)</option>
    <option value="openai">OpenAI (API)</option>
    <option value="gemini">Google Gemini (API)</option>
    {COMPAT_LLM_PROVIDERS.filter(
      (p) => !onlyConnected || p.id === selected || hasProviderKey(p.id, aiSettings),
    ).map((p) => (
      <option key={p.id} value={p.id}>
        {p.label}
      </option>
    ))}
  </optgroup>
);
