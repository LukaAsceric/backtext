import React, { useMemo, useState } from 'react';
import { AppWindow, BookOpen, Pencil, Plus, Replace, Search, Trash2, X } from 'lucide-react';
import type {
  AiProviderSettings,
  DictationAppStyles,
  DictationReplacement,
  DictationStyle,
  Language,
  VocabularyEntry,
  VocabularyUpsert,
} from '../types';
import {
  MAX_VOCABULARY_ENTRIES,
  parseMisspellings,
  vocabularyTermError,
} from '../lib/vocabulary';

type StyleCategory = keyof DictationAppStyles;
type Bilingual = Record<Language, string>;

const STYLES: Array<{ id: DictationStyle; label: Bilingual }> = [
  { id: 'auto', label: { de: 'Auto', en: 'Auto' } },
  { id: 'formal', label: { de: 'Formell', en: 'Formal' } },
  { id: 'casual', label: { de: 'Locker', en: 'Casual' } },
  { id: 'very_casual', label: { de: 'Sehr locker', en: 'Very casual' } },
  { id: 'excited', label: { de: 'Begeistert', en: 'Excited' } },
];

const CATEGORIES: Array<{
  id: StyleCategory;
  label: Bilingual;
  apps: string;
  previews: Record<DictationStyle, Bilingual>;
}> = [
  {
    id: 'email',
    label: { de: 'E-Mail', en: 'Email' },
    apps: 'Mail, Outlook, Gmail',
    previews: {
      auto: {
        de: 'Danke für die Unterlagen. Ich melde mich morgen.',
        en: 'Thanks for the documents. I will get back to you tomorrow.',
      },
      formal: {
        de: 'Danke für die Unterlagen. Ich melde mich morgen.',
        en: 'Thanks for the documents. I will get back to you tomorrow.',
      },
      casual: {
        de: 'Danke für die Unterlagen. Ich melde mich morgen',
        en: 'Thanks for the documents. I will get back to you tomorrow',
      },
      very_casual: {
        de: 'danke für die unterlagen ich melde mich morgen',
        en: 'thanks for the documents i will get back to you tomorrow',
      },
      excited: {
        de: 'Danke für die Unterlagen. Ich melde mich morgen!',
        en: 'Thanks for the documents. I will get back to you tomorrow!',
      },
    },
  },
  {
    id: 'work_chat',
    label: { de: 'Work-Chat', en: 'Work chat' },
    apps: 'Slack, Teams, Google Chat',
    previews: {
      auto: { de: 'Das Deployment ist durch.', en: 'The deployment is done.' },
      formal: { de: 'Das Deployment ist durch.', en: 'The deployment is done.' },
      casual: { de: 'Das Deployment ist durch', en: 'The deployment is done' },
      very_casual: { de: 'das deployment ist durch', en: 'the deployment is done' },
      excited: { de: 'Das Deployment ist durch!', en: 'The deployment is done!' },
    },
  },
  {
    id: 'personal_chat',
    label: { de: 'Privater Chat', en: 'Personal chat' },
    apps: 'WhatsApp, Signal, Messages',
    previews: {
      auto: { de: 'Brauchst du noch was? Bin gleich da.', en: 'Need anything? Almost there.' },
      formal: { de: 'Brauchst du noch was? Bin gleich da.', en: 'Need anything? Almost there.' },
      casual: { de: 'Brauchst du noch was? Bin gleich da', en: 'Need anything? Almost there' },
      very_casual: {
        de: 'brauchst du noch was? bin gleich da',
        en: 'need anything? almost there',
      },
      excited: { de: 'Brauchst du noch was? Bin gleich da!', en: 'Need anything? Almost there!' },
    },
  },
  {
    id: 'other',
    label: { de: 'Alles andere', en: 'Everything else' },
    apps: 'Notion, Notes, ChatGPT',
    previews: {
      auto: { de: 'Idee für das nächste Release.', en: 'Idea for the next release.' },
      formal: { de: 'Idee für das nächste Release.', en: 'Idea for the next release.' },
      casual: { de: 'Idee für das nächste Release', en: 'Idea for the next release' },
      very_casual: { de: 'idee für das nächste release', en: 'idea for the next release' },
      excited: { de: 'Idee für das nächste Release!', en: 'Idea for the next release!' },
    },
  },
];

const DEFAULT_STYLES: DictationAppStyles = {
  email: 'auto',
  work_chat: 'auto',
  personal_chat: 'auto',
  other: 'auto',
};

interface DictationStylesSectionProps {
  lang: Language;
  aiSettings: AiProviderSettings;
  vocabulary: VocabularyEntry[];
  onSaveAiPatch: (patch: Partial<AiProviderSettings>) => Promise<void>;
  onUpsertVocabulary?: (entry: VocabularyUpsert) => Promise<void>;
  onDeleteVocabulary?: (id: string) => Promise<void>;
}

/** Voice Typing "Stile & Wörterbuch": app styles, shared dictionary and spoken replacements. */
export const DictationStylesSection: React.FC<DictationStylesSectionProps> = ({
  lang,
  aiSettings,
  vocabulary,
  onSaveAiPatch,
  onUpsertVocabulary,
  onDeleteVocabulary,
}) => {
  const t = (de: string, en: string) => (lang === 'de' ? de : en);
  const smartContext = aiSettings.voice_typing_smart_context ?? true;
  const autoAdd = aiSettings.voice_typing_auto_add_words ?? true;
  const styles = { ...DEFAULT_STYLES, ...aiSettings.voice_typing_app_styles };
  const replacements = aiSettings.voice_typing_replacements ?? [];

  const [hovered, setHovered] = useState<{ cat: StyleCategory; style: DictationStyle } | null>(
    null,
  );

  const [search, setSearch] = useState('');
  const [term, setTerm] = useState('');
  const [wrong, setWrong] = useState('');
  const [misspellingMode, setMisspellingMode] = useState(false);
  const [editingEntry, setEditingEntry] = useState<VocabularyEntry | null>(null);
  const [dictError, setDictError] = useState<string | null>(null);

  const [trigger, setTrigger] = useState('');
  const [replacementText, setReplacementText] = useState('');
  const [editingReplacementId, setEditingReplacementId] = useState<string | null>(null);

  const visibleEntries = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return vocabulary;
    return vocabulary.filter((v) =>
      [v.term, ...(v.misspellings ?? [])].some((s) => s.toLowerCase().includes(q)),
    );
  }, [vocabulary, search]);

  const resetDictForm = () => {
    setTerm('');
    setWrong('');
    setEditingEntry(null);
    setDictError(null);
  };

  const submitTerm = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!onUpsertVocabulary) return;
    const misspellings = misspellingMode ? parseMisspellings(wrong) : [];
    const cleanTerm = term.trim();
    const isNew =
      !editingEntry &&
      !vocabulary.some((v) => v.term.toLowerCase() === cleanTerm.toLowerCase());
    const error =
      vocabularyTermError(cleanTerm, lang) ??
      misspellings.map((m) => vocabularyTermError(m, lang)).find(Boolean) ??
      (misspellingMode && !editingEntry && misspellings.length === 0
        ? t('Bitte die falsch erkannte Schreibweise angeben.', 'Enter the misheard spelling.')
        : null) ??
      (isNew && vocabulary.length >= MAX_VOCABULARY_ENTRIES
        ? t(
            `Das Wörterbuch ist voll (${MAX_VOCABULARY_ENTRIES} Einträge).`,
            `The dictionary is full (${MAX_VOCABULARY_ENTRIES} entries).`,
          )
        : null);
    if (error) {
      setDictError(error);
      return;
    }
    try {
      await onUpsertVocabulary({
        ...(editingEntry ? { id: editingEntry.id } : {}),
        term: cleanTerm,
        ...(misspellingMode ? { misspellings } : {}),
      });
      resetDictForm();
    } catch (err) {
      setDictError(err instanceof Error ? err.message : String(err));
    }
  };

  const startEditEntry = (entry: VocabularyEntry) => {
    setEditingEntry(entry);
    setMisspellingMode(true);
    setTerm(entry.term);
    setWrong((entry.misspellings ?? []).join(', '));
    setDictError(null);
  };

  const resetReplacementForm = () => {
    setTrigger('');
    setReplacementText('');
    setEditingReplacementId(null);
  };

  const submitReplacement = async (e: React.FormEvent) => {
    e.preventDefault();
    const cleanTrigger = trigger.trim();
    const cleanText = replacementText.trim();
    if (!cleanTrigger || !cleanText) return;
    const next: DictationReplacement = {
      id: editingReplacementId ?? `repl_${crypto.randomUUID()}`,
      trigger: cleanTrigger,
      replacement: cleanText,
    };
    // A phrase can only expand to one text, so re-adding it replaces the previous entry.
    const others = replacements.filter(
      (r) => r.id !== next.id && r.trigger.toLowerCase() !== cleanTrigger.toLowerCase(),
    );
    await onSaveAiPatch({ voice_typing_replacements: [...others, next] });
    resetReplacementForm();
  };

  return (
    <div className="settings-stack" id="vt-styles-section">
      <section className="surface-sheet settings-card" id="vt-smart-context-card">
        <label className="settings-row-split">
          <span>
            <strong className="vt-row-title">Smart Context</strong>
            <span className="mono-ts vt-row-hint">
              {t(
                'Passt Diktate an App und Textfeld an. Der Privacy Shield gilt immer.',
                'Adapts dictation to the app and text field. Privacy Shield always applies.',
              )}
            </span>
          </span>
          <input
            type="checkbox"
            id="vt-smart-context-toggle"
            checked={smartContext}
            onChange={(e) => void onSaveAiPatch({ voice_typing_smart_context: e.target.checked })}
          />
        </label>
        <label className="settings-row-split">
          <span>
            <strong className="vt-row-title">
              {t('Wörter automatisch lernen', 'Auto-add words')}
            </strong>
            <span className="mono-ts vt-row-hint">
              {t(
                'Merkt sich Namen, die du direkt nach dem Einfügen korrigierst.',
                'Remembers names you correct right after pasting.',
              )}
            </span>
          </span>
          <input
            type="checkbox"
            id="vt-auto-add-words-toggle"
            checked={autoAdd}
            onChange={(e) => void onSaveAiPatch({ voice_typing_auto_add_words: e.target.checked })}
          />
        </label>
      </section>

      <section className="surface-sheet settings-card" id="vt-app-styles-card">
        <h2 className="section-heading">
          <span className="vt-heading">
            <AppWindow size={15} />
            {t('Stile nach App', 'Styles by app')}
          </span>
        </h2>
        {!smartContext && (
          <div className="vt-inline-banner">
            <span>
              {t('Stile brauchen Smart Context.', 'Styles need Smart Context.')}
            </span>
            <button
              type="button"
              id="vt-enable-smart-context-inline"
              className="mini-btn"
              onClick={() => void onSaveAiPatch({ voice_typing_smart_context: true })}
            >
              {t('Aktivieren', 'Enable')}
            </button>
          </div>
        )}
        {CATEGORIES.map((cat) => {
          const selected = styles[cat.id];
          const shown = hovered?.cat === cat.id ? hovered.style : selected;
          return (
            <div
              key={cat.id}
              className={`vt-style-row ${smartContext ? '' : 'is-disabled'}`}
              id={`vt-style-row-${cat.id}`}
            >
              <div className="vt-style-row-head">
                <span>
                  <strong className="vt-row-title">{cat.label[lang]}</strong>
                  <span className="mono-ts vt-row-hint">{cat.apps}</span>
                </span>
                <div className="vt-style-options" role="radiogroup" aria-label={cat.label[lang]}>
                  {STYLES.map((style) => (
                    <button
                      key={style.id}
                      type="button"
                      role="radio"
                      id={`vt-style-${cat.id}-${style.id}`}
                      aria-checked={selected === style.id}
                      disabled={!smartContext}
                      className={`vt-style-option ${selected === style.id ? 'active' : ''}`}
                      onMouseEnter={() => setHovered({ cat: cat.id, style: style.id })}
                      onMouseLeave={() => setHovered(null)}
                      onFocus={() => setHovered({ cat: cat.id, style: style.id })}
                      onBlur={() => setHovered(null)}
                      onClick={() =>
                        void onSaveAiPatch({
                          voice_typing_app_styles: { ...styles, [cat.id]: style.id },
                        })
                      }
                    >
                      {style.label[lang]}
                    </button>
                  ))}
                </div>
              </div>
              <p className="vt-style-preview" id={`vt-style-preview-${cat.id}`} aria-live="polite">
                {cat.previews[shown][lang]}
              </p>
            </div>
          );
        })}
        <p className="mono-ts vt-note">
          {t(
            'Code-Editoren und Terminals behalten ihre technische Schreibweise.',
            'Code editors and terminals keep their technical formatting.',
          )}
        </p>
      </section>

      <section className="surface-sheet settings-card" id="vt-dictionary-card">
        <h2 className="section-heading">
          <span className="vt-heading">
            <BookOpen size={15} />
            {t('Wörterbuch', 'Dictionary')}
          </span>
          <span className="mono-ts" id="vt-dict-count">
            {vocabulary.length} / {MAX_VOCABULARY_ENTRIES}
          </span>
        </h2>
        <p className="mono-ts vt-note">
          {t(
            'Gilt auch für Meetings und das Fachglossar.',
            'Also used for meetings and the glossary.',
          )}
        </p>
        <form className="pers-inline-form" id="vt-dict-form" onSubmit={(e) => void submitTerm(e)}>
          {misspellingMode && (
            <input
              className="input-field vt-grow"
              id="vt-dict-wrong-input"
              value={wrong}
              onChange={(e) => setWrong(e.target.value)}
              aria-label={t('Falsch erkannt', 'Misheard as')}
              placeholder={t('Falsch erkannt, z. B. tech toe', 'Misheard as, e.g. tech toe')}
            />
          )}
          <input
            className="input-field vt-grow"
            id="vt-dict-term-input"
            value={term}
            onChange={(e) => {
              setTerm(e.target.value);
              setDictError(null);
            }}
            aria-label={t('Begriff', 'Term')}
            placeholder={
              misspellingMode
                ? t('Richtige Schreibweise', 'Correct spelling')
                : t('Begriff hinzufügen', 'Add a term')
            }
          />
          <button type="submit" className="btn btn-primary" disabled={!term.trim()}>
            <Plus size={14} />
            {editingEntry ? t('Speichern', 'Save') : t('Hinzufügen', 'Add')}
          </button>
          {editingEntry ? (
            <button type="button" className="mini-btn" onClick={resetDictForm}>
              <X size={12} />
              {t('Abbrechen', 'Cancel')}
            </button>
          ) : (
            <button
              type="button"
              id="vt-dict-misspelling-mode-btn"
              className="mini-btn"
              aria-pressed={misspellingMode}
              onClick={() => {
                setMisspellingMode((on) => !on);
                setDictError(null);
              }}
            >
              {misspellingMode
                ? t('Nur Begriff', 'Term only')
                : t('Fehlkorrektur ergänzen', 'Correct a misspelling')}
            </button>
          )}
        </form>
        {dictError && (
          <p className="vt-form-error" id="vt-dict-error" role="alert">
            {dictError}
          </p>
        )}
        {vocabulary.length > 4 && (
          <div className="vt-search">
            <Search size={13} aria-hidden="true" />
            <input
              className="input-field"
              id="vt-dict-search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              aria-label={t('Wörterbuch filtern', 'Filter dictionary')}
              placeholder={t('Filtern…', 'Filter…')}
            />
          </div>
        )}
        <div className="glossary-grid" id="vt-dict-list">
          {visibleEntries.length === 0 ? (
            <span className="mono-ts">
              {t('Keine Einträge gefunden.', 'No entries found.')}
            </span>
          ) : (
            visibleEntries.map((entry) => (
              <div key={entry.id} className="glossary-item-row">
                <VocabularyLabel entry={entry} lang={lang} />
                <span className="vt-row-actions">
                  <button
                    type="button"
                    className="mini-btn"
                    id={`vt-dict-edit-${entry.id}`}
                    title={t('Bearbeiten', 'Edit')}
                    aria-label={`${entry.term}: ${t('Bearbeiten', 'Edit')}`}
                    onClick={() => startEditEntry(entry)}
                  >
                    <Pencil size={12} />
                  </button>
                  <button
                    type="button"
                    className="mini-btn"
                    id={`vt-dict-delete-${entry.id}`}
                    title={t('Entfernen', 'Delete')}
                    aria-label={`${entry.term}: ${t('Entfernen', 'Delete')}`}
                    onClick={() => {
                      if (editingEntry?.id === entry.id) resetDictForm();
                      void onDeleteVocabulary?.(entry.id);
                    }}
                  >
                    <Trash2 size={12} />
                  </button>
                </span>
              </div>
            ))
          )}
        </div>
      </section>

      <section className="surface-sheet settings-card" id="vt-replacements-card">
        <h2 className="section-heading">
          <span className="vt-heading">
            <Replace size={15} />
            {t('Textbausteine', 'Replacements')}
          </span>
        </h2>
        <form
          className="vt-replacement-form"
          id="vt-replacement-form"
          onSubmit={(e) => void submitReplacement(e)}
        >
          <input
            className="input-field"
            id="vt-replacement-trigger-input"
            value={trigger}
            onChange={(e) => setTrigger(e.target.value)}
            aria-label={t('Gesprochene Phrase', 'Spoken phrase')}
            placeholder={t('Du sagst: meine Mail', 'You say: my email')}
          />
          <textarea
            className="input-field"
            id="vt-replacement-text-input"
            rows={2}
            value={replacementText}
            onChange={(e) => setReplacementText(e.target.value)}
            aria-label={t('Eingefügter Text', 'Inserted text')}
            placeholder={t('Eingefügt wird: name@firma.de', 'Inserted: name@company.com')}
          />
          <span className="vt-row-actions">
            <button
              type="submit"
              className="btn btn-primary"
              disabled={!trigger.trim() || !replacementText.trim()}
            >
              <Plus size={14} />
              {editingReplacementId ? t('Speichern', 'Save') : t('Hinzufügen', 'Add')}
            </button>
            {editingReplacementId && (
              <button type="button" className="mini-btn" onClick={resetReplacementForm}>
                <X size={12} />
                {t('Abbrechen', 'Cancel')}
              </button>
            )}
          </span>
        </form>
        {replacements.map((r) => (
          <div key={r.id} className="glossary-item-row">
            <span className="vt-replacement-label">
              <strong>{r.trigger}</strong>
              <span className="vt-replacement-text">{r.replacement}</span>
            </span>
            <span className="vt-row-actions">
              <button
                type="button"
                className="mini-btn"
                id={`vt-replacement-edit-${r.id}`}
                title={t('Bearbeiten', 'Edit')}
                aria-label={`${r.trigger}: ${t('Bearbeiten', 'Edit')}`}
                onClick={() => {
                  setEditingReplacementId(r.id);
                  setTrigger(r.trigger);
                  setReplacementText(r.replacement);
                }}
              >
                <Pencil size={12} />
              </button>
              <button
                type="button"
                className="mini-btn"
                id={`vt-replacement-delete-${r.id}`}
                title={t('Entfernen', 'Delete')}
                aria-label={`${r.trigger}: ${t('Entfernen', 'Delete')}`}
                onClick={() => {
                  if (editingReplacementId === r.id) resetReplacementForm();
                  void onSaveAiPatch({
                    voice_typing_replacements: replacements.filter((x) => x.id !== r.id),
                  });
                }}
              >
                <Trash2 size={12} />
              </button>
            </span>
          </div>
        ))}
      </section>
    </div>
  );
};

/** Term with project tag, `Auto` badge, phonetic hint and misspelling chips. */
export const VocabularyLabel: React.FC<{ entry: VocabularyEntry; lang: Language }> = ({
  entry,
  lang,
}) => (
  <div className="vocab-label">
    <div className="vocab-label-row">
      <strong className="vocab-label-term">{entry.term}</strong>
      {entry.source === 'auto_dictation' && (
        <span
          className="pill pill-neutral"
          title={lang === 'de' ? 'Automatisch gelernt' : 'Learned automatically'}
        >
          Auto
        </span>
      )}
      {entry.project_tag && <span className="pill pill-neutral">{entry.project_tag}</span>}
      {(entry.misspellings ?? []).map((m) => (
        <span
          key={m}
          className="vocab-misspelling"
          title={lang === 'de' ? 'Wird automatisch korrigiert' : 'Corrected automatically'}
        >
          {m}
        </span>
      ))}
    </div>
    {entry.phonetic_hint && <span className="mono-ts">„{entry.phonetic_hint}“</span>}
  </div>
);
