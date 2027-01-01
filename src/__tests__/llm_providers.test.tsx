import fs from 'node:fs';
import path from 'node:path';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { ApiProviderOptions } from '../components/ApiProviderOptions';
import {
  COMPAT_LLM_PROVIDERS,
  LLM_PROVIDER_DEFAULT_MODELS,
  hasKeyForAutoMode,
  hasProviderKey,
} from '../lib/llmProviders';
import type { AiProviderSettings } from '../types';

const REPO_ROOT = path.resolve(__dirname, '../..');
const read = (file: string) => fs.readFileSync(path.join(REPO_ROOT, file), 'utf8');

const settings = (patch: Partial<AiProviderSettings>) => patch as AiProviderSettings;

describe('LLM API providers', () => {
  it('matches the Rust catalog (ids, labels, models)', () => {
    const rust = read('crates/backtext-core/src/llm_providers.rs');
    const catalog = rust.slice(
      rust.indexOf('pub const COMPAT_LLM_PROVIDERS'),
      rust.indexOf('pub fn compat_llm_provider'),
    );
    const entries = catalog
      .split('CompatLlmProvider {')
      .slice(1)
      .map((block) => ({
        id: block.match(/\bid: "([^"]+)"/)?.[1],
        label: block.match(/label: "([^"]+)"/)?.[1],
        models: [...(block.match(/models: &\[([^\]]*)\]/)?.[1] ?? '').matchAll(/"([^"]+)"/g)].map(
          (m) => m[1],
        ),
      }));
    expect(entries.length).toBeGreaterThan(0);
    expect(COMPAT_LLM_PROVIDERS.map(({ id, label, models }) => ({ id, label, models }))).toEqual(
      entries,
    );
  });

  it('uses the same default models as the backend', () => {
    const rust = read('crates/backtext-ai/src/providers.rs');
    const body = rust.slice(rust.indexOf('pub fn default_model_for_provider'));
    for (const id of ['anthropic', 'openai', 'gemini', 'openrouter', 'primalabs']) {
      expect(body.match(new RegExp(`"${id}" => "([^"]+)"`))?.[1]).toBe(
        LLM_PROVIDER_DEFAULT_MODELS[id],
      );
    }
  });

  it('never counts a Groq speech-to-text key as a key for the automatic mode', () => {
    const groqOnly = settings({ groq_api_key_set: true, connected_llm_providers: ['groq'] });
    expect(hasProviderKey('groq', groqOnly)).toBe(true);
    expect(hasKeyForAutoMode(groqOnly)).toBe(false);
    expect(hasKeyForAutoMode(settings({ connected_llm_providers: ['deepseek'] }))).toBe(true);
  });

  it('lists every provider in settings but only connected ones in quick pickers', () => {
    const values = (onlyConnected: boolean) => {
      const html = renderToStaticMarkup(
        <ApiProviderOptions
          lang="de"
          aiSettings={settings({ connected_llm_providers: ['deepseek'] })}
          selected="mistral"
          onlyConnected={onlyConnected}
        />,
      );
      return [...html.matchAll(/value="([^"]+)"/g)].map((m) => m[1]);
    };
    const base = ['openrouter', 'primalabs', 'anthropic', 'openai', 'gemini'];
    expect(values(false)).toEqual([...base, ...COMPAT_LLM_PROVIDERS.map((p) => p.id)]);
    expect(values(true)).toEqual([...base, 'deepseek', 'mistral']);
  });
});
