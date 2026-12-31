import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AiProviderSettings, VocabularyEntry, VocabularyUpsert } from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

import { DictationStylesSection, VocabularyLabel } from '../components/DictationStylesSection';
import { parseMisspellings, vocabularyTermError } from '../lib/vocabulary';

const entry = (over: Partial<VocabularyEntry> = {}): VocabularyEntry => ({
  id: 'voc_1',
  term: 'Siobhan',
  phonetic_hint: null,
  category: 'Fachbegriff',
  project_tag: null,
  misspellings: ['Schiwon'],
  source: 'auto_dictation',
  created_at: '2026-12-30T10:00:00Z',
  ...over,
});

let container: HTMLDivElement;
let root: Root;
const onSaveAiPatch = vi.fn<(p: Partial<AiProviderSettings>) => Promise<void>>(async () => {});
const onUpsertVocabulary = vi.fn<(e: VocabularyUpsert) => Promise<void>>(async () => {});
const onDeleteVocabulary = vi.fn<(id: string) => Promise<void>>(async () => {});

function render(settings: Partial<AiProviderSettings> = {}, vocabulary = [entry()]): void {
  act(() => {
    root.render(
      <DictationStylesSection
        lang="de"
        aiSettings={settings as AiProviderSettings}
        vocabulary={vocabulary}
        onSaveAiPatch={onSaveAiPatch}
        onUpsertVocabulary={onUpsertVocabulary}
        onDeleteVocabulary={onDeleteVocabulary}
      />,
    );
  });
}

const get = <T extends HTMLElement = HTMLElement>(id: string): T => {
  const el = container.querySelector<T>(`#${id}`);
  if (!el) throw new Error(`#${id} not found`);
  return el;
};
const click = (id: string) => act(async () => get(id).click());
const type = (id: string, value: string) =>
  act(() => {
    const el = get<HTMLInputElement | HTMLTextAreaElement>(id);
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value')?.set?.call(el, value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
  });
const submit = (id: string) =>
  act(async () => {
    get(id).dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
  });

beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe('DictationStylesSection', () => {
  it('defaults both toggles to on and shows four style rows', () => {
    render();
    expect(get<HTMLInputElement>('vt-smart-context-toggle').checked).toBe(true);
    expect(get<HTMLInputElement>('vt-auto-add-words-toggle').checked).toBe(true);
    expect(container.querySelectorAll('[role="radiogroup"]')).toHaveLength(4);
    expect(get('vt-dict-count').textContent).toBe('1 / 300');
    expect(get('vt-dict-list').textContent).toContain('Schiwon');
    expect(get('vt-dict-list').textContent).toContain('Auto');
  });

  it('locks styles without Smart Context and re-enables it inline', async () => {
    render({ voice_typing_smart_context: false });
    expect(get<HTMLButtonElement>('vt-style-email-formal').disabled).toBe(true);
    await click('vt-enable-smart-context-inline');
    expect(onSaveAiPatch).toHaveBeenCalledWith({ voice_typing_smart_context: true });
  });

  it('previews a style on hover and saves it on click without touching the others', async () => {
    render({
      voice_typing_app_styles: {
        email: 'formal',
        work_chat: 'auto',
        personal_chat: 'auto',
        other: 'auto',
      },
    });
    act(() => {
      get('vt-style-personal_chat-very_casual').dispatchEvent(
        new MouseEvent('mouseover', { bubbles: true }),
      );
    });
    const preview = get('vt-style-preview-personal_chat').textContent ?? '';
    expect(preview).toBe(preview.toLowerCase());
    await click('vt-style-personal_chat-very_casual');
    expect(onSaveAiPatch).toHaveBeenCalledWith({
      voice_typing_app_styles: {
        email: 'formal',
        work_chat: 'auto',
        personal_chat: 'very_casual',
        other: 'auto',
      },
    });
  });

  it('adds terms and misspellings and rejects invalid terms', async () => {
    render();
    type('vt-dict-term-input', 'Tekto');
    await submit('vt-dict-form');
    expect(onUpsertVocabulary).toHaveBeenLastCalledWith({ term: 'Tekto' });

    await click('vt-dict-misspelling-mode-btn');
    type('vt-dict-wrong-input', 'tech toe');
    type('vt-dict-term-input', 'Tekto');
    await submit('vt-dict-form');
    expect(onUpsertVocabulary).toHaveBeenLastCalledWith({
      term: 'Tekto',
      misspellings: ['tech toe'],
    });

    onUpsertVocabulary.mockClear();
    await click('vt-dict-misspelling-mode-btn');
    for (const bad of ['x', 'a b c d e f g']) {
      type('vt-dict-term-input', bad);
      await submit('vt-dict-form');
      expect(container.querySelector('#vt-dict-error')).not.toBeNull();
    }
    expect(onUpsertVocabulary).not.toHaveBeenCalled();
  });

  it('edits by id, can clear misspellings and shows backend errors', async () => {
    render();
    await click('vt-dict-edit-voc_1');
    type('vt-dict-wrong-input', '');
    onUpsertVocabulary.mockRejectedValueOnce(new Error('existiert bereits'));
    await submit('vt-dict-form');
    expect(onUpsertVocabulary).toHaveBeenCalledWith({
      id: 'voc_1',
      term: 'Siobhan',
      misspellings: [],
    });
    expect(get('vt-dict-error').textContent).toContain('existiert bereits');
    await click('vt-dict-delete-voc_1');
    expect(onDeleteVocabulary).toHaveBeenCalledWith('voc_1');
  });

  it('blocks only new terms when the dictionary is full', async () => {
    const full = Array.from({ length: 300 }, (_, i) => entry({ id: `v${i}`, term: `Term${i}` }));
    render({}, full);
    type('vt-dict-term-input', 'Neu');
    await submit('vt-dict-form');
    expect(onUpsertVocabulary).not.toHaveBeenCalled();
    type('vt-dict-term-input', 'term5');
    await submit('vt-dict-form');
    expect(onUpsertVocabulary).toHaveBeenCalledWith({ term: 'term5' });
  });

  it('adds, edits and deletes replacements', async () => {
    render({
      voice_typing_replacements: [{ id: 'r1', trigger: 'meine Mail', replacement: 'a@b.de' }],
    });
    type('vt-replacement-trigger-input', 'Gruß');
    type('vt-replacement-text-input', 'Viele Grüße\nLuka');
    await submit('vt-replacement-form');
    expect(onSaveAiPatch.mock.calls[0][0].voice_typing_replacements).toMatchObject([
      { id: 'r1' },
      { trigger: 'Gruß', replacement: 'Viele Grüße\nLuka' },
    ]);

    await click('vt-replacement-edit-r1');
    type('vt-replacement-text-input', 'c@d.de');
    await submit('vt-replacement-form');
    expect(onSaveAiPatch).toHaveBeenLastCalledWith({
      voice_typing_replacements: [{ id: 'r1', trigger: 'meine Mail', replacement: 'c@d.de' }],
    });

    await click('vt-replacement-delete-r1');
    expect(onSaveAiPatch).toHaveBeenLastCalledWith({ voice_typing_replacements: [] });
  });
});

describe('vocabulary helpers', () => {
  it('mirrors the backend limits', () => {
    expect(vocabularyTermError('ab', 'de')).toBeNull();
    expect(vocabularyTermError('a'.repeat(51), 'de')).not.toBeNull();
    expect(parseMisspellings(' tech toe, ,Tecto ')).toEqual(['tech toe', 'Tecto']);
  });

  it('shows no Auto badge for manual entries', () => {
    act(() => root.render(<VocabularyLabel entry={entry({ source: 'manual' })} lang="de" />));
    expect(container.textContent).not.toContain('Auto');
  });
});
