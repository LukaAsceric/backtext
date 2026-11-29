import React, { useEffect, useMemo, useState } from 'react';
import {
  Star,
  Plus,
  Trash2,
  Play,
  LayoutTemplate,
  RotateCcw,
  CheckCircle2,
  Sparkles,
  Search,
  Save,
} from 'lucide-react';
import type { Language, MeetingTemplate, Recipe } from '../types';
import type { MeetingTemplateDraft } from './MeetingWorkspace';

interface RecipesStudioViewProps {
  lang: Language;
  initialTab?: 'recipes' | 'templates';
  recipes: Recipe[];
  templates: MeetingTemplate[];
  defaultTemplateId: string;
  onSaveRecipe: (recipe: Recipe) => Promise<void>;
  onDeleteRecipe: (id: string) => Promise<void>;
  onRunRecipeInToday: (slug: string) => Promise<void>;
  onSaveTemplate: (tpl: MeetingTemplateDraft) => Promise<void>;
  onDeleteTemplate: (id: string) => Promise<void>;
  onResetTemplate: (id: string) => Promise<void>;
  onSetDefaultTemplate: (id: string) => Promise<void>;
}

const TEMPLATE_VARS = [
  '{{transcript}}',
  '{{user_notes}}',
  '{{screenshare_ocr}}',
  '{{participants}}',
  '{{active_context}}',
  '{{user_profile}}',
];

const EMPTY_RECIPE_DRAFT: Omit<Recipe, 'id'> & { id?: string } = {
  slug: '/mein-recipe',
  name_de: '',
  name_en: '',
  description_de: '',
  description_en: '',
  icon_key: 'sparkles',
  scope: 'single_meeting',
  prompt_template:
    'Analysiere {{transcript}} und {{user_notes}} im Hinblick auf konkrete Entscheidungen und nächste Schritte.',
  preferred_model: null,
  is_builtin: false,
  is_favorite: true,
  usage_count: 0,
};

const EMPTY_TPL_DRAFT: MeetingTemplateDraft = {
  name_de: '',
  description_de: '',
  sections_prompt:
    'Erstelle eine kompakte Zusammenfassung (max. 200 Wörter):\n\n### Kurzüberblick\nMax. 2 Sätze zum Kernziel.\n\n### Kernpunkte\n- 3 bis 5 knappe Stichpunkte mit [MM:SS]-Belegen.\n\n### Entscheidungen & Nächste Schritte\nNur konkrete Beschlüsse und Aufgaben.',
};

const SCOPE_LABELS: Record<'all' | Recipe['scope'], { de: string; en: string }> = {
  all: { de: 'Alle', en: 'All' },
  single_meeting: { de: 'Meeting', en: 'Meeting' },
  multi_meeting: { de: 'Übergreifend', en: 'Multi-Meeting' },
  ambient_workspace: { de: 'Kontext', en: 'Workspace' },
};

export const RecipesStudioView: React.FC<RecipesStudioViewProps> = ({
  lang,
  initialTab = 'recipes',
  recipes,
  templates,
  defaultTemplateId,
  onSaveRecipe,
  onDeleteRecipe,
  onRunRecipeInToday,
  onSaveTemplate,
  onDeleteTemplate,
  onResetTemplate,
  onSetDefaultTemplate,
}) => {
  const [studioTab, setStudioTab] = useState<'recipes' | 'templates'>(initialTab);
  const [recipeSearch, setRecipeSearch] = useState('');
  const [templateSearch, setTemplateSearch] = useState('');
  const [scopeFilter, setScopeFilter] = useState<'all' | Recipe['scope']>('all');

  const [selectedRecipeId, setSelectedRecipeId] = useState<string | 'new'>('new');
  const [recipeDraft, setRecipeDraft] = useState<Omit<Recipe, 'id'> & { id?: string }>(
    EMPTY_RECIPE_DRAFT,
  );
  const [recipeSavedBanner, setRecipeSavedBanner] = useState<string | null>(null);

  const [selectedTplId, setSelectedTplId] = useState<string | 'new'>(defaultTemplateId || 'general');
  const [editingTpl, setEditingTpl] = useState<MeetingTemplateDraft>(EMPTY_TPL_DRAFT);
  const [editingBuiltin, setEditingBuiltin] = useState(false);
  const [tplSavedBanner, setTplSavedBanner] = useState<string | null>(null);

  useEffect(() => {
    setStudioTab(initialTab);
  }, [initialTab]);

  // Auto-select first recipe when entering recipes tab if nothing selected yet
  useEffect(() => {
    if (selectedRecipeId !== 'new') {
      const found = recipes.find((r) => r.id === selectedRecipeId);
      if (found) {
        setRecipeDraft(found);
      } else if (recipes.length > 0) {
        setSelectedRecipeId(recipes[0].id);
        setRecipeDraft(recipes[0]);
      }
    }
  }, [recipes, selectedRecipeId]);

  // Auto-select default template initially when templates load
  useEffect(() => {
    if (selectedTplId !== 'new' && templates.length > 0) {
      const found =
        templates.find((t) => t.id === selectedTplId) ??
        templates.find((t) => t.id === defaultTemplateId) ??
        templates[0];
      if (found) {
        setSelectedTplId(found.id);
        setEditingTpl({
          id: found.id,
          name_de: found.name_de,
          name_en: found.name_en,
          description_de: found.description_de,
          description_en: found.description_en,
          icon_key: found.icon_key,
          sections_prompt: found.sections_prompt,
        });
        setEditingBuiltin(found.is_builtin);
      }
    }
  }, [templates, selectedTplId, defaultTemplateId]);

  const visibleRecipes = useMemo(() => {
    const q = recipeSearch.trim().toLowerCase();
    return recipes.filter((r) => {
      if (scopeFilter !== 'all' && r.scope !== scopeFilter) return false;
      if (!q) return true;
      return (
        r.slug.toLowerCase().includes(q) ||
        r.name_de.toLowerCase().includes(q) ||
        r.name_en.toLowerCase().includes(q) ||
        r.description_de.toLowerCase().includes(q)
      );
    });
  }, [recipes, scopeFilter, recipeSearch]);

  const visibleTemplates = useMemo(() => {
    const q = templateSearch.trim().toLowerCase();
    if (!q) return templates;
    return templates.filter(
      (t) =>
        t.name_de.toLowerCase().includes(q) ||
        t.name_en.toLowerCase().includes(q) ||
        t.description_de.toLowerCase().includes(q),
    );
  }, [templates, templateSearch]);

  const handleSelectRecipe = (rec: Recipe) => {
    setSelectedRecipeId(rec.id);
    setRecipeDraft({ ...rec });
    setRecipeSavedBanner(null);
  };

  const handleNewRecipe = () => {
    setSelectedRecipeId('new');
    setRecipeDraft({ ...EMPTY_RECIPE_DRAFT });
    setRecipeSavedBanner(null);
  };

  const handleSaveRecipeForm = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!recipeDraft.slug.trim() || !recipeDraft.name_de.trim() || !recipeDraft.prompt_template.trim()) {
      return;
    }
    const normalizedSlug = recipeDraft.slug.trim().startsWith('/')
      ? recipeDraft.slug.trim()
      : `/${recipeDraft.slug.trim()}`;
    const id = recipeDraft.id || `rec_${Date.now()}`;
    const saved: Recipe = {
      id,
      slug: normalizedSlug,
      name_de: recipeDraft.name_de.trim(),
      name_en: (recipeDraft.name_en || recipeDraft.name_de).trim(),
      description_de: (recipeDraft.description_de || recipeDraft.name_de).trim(),
      description_en: (recipeDraft.description_en || recipeDraft.description_de || recipeDraft.name_de).trim(),
      icon_key: recipeDraft.icon_key || 'sparkles',
      scope: recipeDraft.scope,
      prompt_template: recipeDraft.prompt_template,
      preferred_model: recipeDraft.preferred_model ?? null,
      is_builtin: recipeDraft.is_builtin,
      is_favorite: recipeDraft.is_favorite,
      usage_count: recipeDraft.usage_count ?? 0,
    };
    await onSaveRecipe(saved);
    setSelectedRecipeId(id);
    setRecipeDraft(saved);
    setRecipeSavedBanner(lang === 'de' ? 'Gespeichert' : 'Saved');
    window.setTimeout(() => setRecipeSavedBanner(null), 2000);
  };

  const handleSelectTemplateForEdit = (tpl: MeetingTemplate) => {
    setSelectedTplId(tpl.id);
    setEditingTpl({
      id: tpl.id,
      name_de: tpl.name_de,
      name_en: tpl.name_en,
      description_de: tpl.description_de,
      description_en: tpl.description_en,
      icon_key: tpl.icon_key,
      sections_prompt: tpl.sections_prompt,
    });
    setEditingBuiltin(tpl.is_builtin);
    setTplSavedBanner(null);
  };

  const handleNewTemplate = () => {
    setSelectedTplId('new');
    setEditingTpl({ ...EMPTY_TPL_DRAFT });
    setEditingBuiltin(false);
    setTplSavedBanner(null);
  };

  const handleSaveTemplateForm = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!editingTpl.name_de.trim() || !editingTpl.sections_prompt.trim()) return;
    await onSaveTemplate(editingTpl);
    setTplSavedBanner(lang === 'de' ? 'Gespeichert' : 'Saved');
    if (!editingTpl.id) {
      setSelectedTplId('new');
      setEditingTpl({ ...EMPTY_TPL_DRAFT });
      setEditingBuiltin(false);
    }
    window.setTimeout(() => setTplSavedBanner(null), 2200);
  };

  const selectedTemplateObj =
    selectedTplId !== 'new' ? templates.find((t) => t.id === selectedTplId) : undefined;

  return (
    <div className="page-container">
      <header className="page-header">
        <div>
          <h1 className="page-title">
            {lang === 'de' ? 'Recipes & Templates' : 'Recipes & Templates'}
          </h1>
        </div>

        <div className="tab-strip">
          <button
            type="button"
            id="studio-tab-recipes"
            className={`tab-btn ${studioTab === 'recipes' ? 'active' : ''}`}
            onClick={() => setStudioTab('recipes')}
          >
            <Sparkles size={13} style={{ marginRight: 5, verticalAlign: 'middle' }} />
            {lang === 'de' ? `Recipes (${recipes.length})` : `Recipes (${recipes.length})`}
          </button>
          <button
            type="button"
            id="studio-tab-templates"
            className={`tab-btn ${studioTab === 'templates' ? 'active' : ''}`}
            onClick={() => setStudioTab('templates')}
          >
            <LayoutTemplate size={13} style={{ marginRight: 5, verticalAlign: 'middle' }} />
            {lang === 'de' ? `Templates (${templates.length})` : `Templates (${templates.length})`}
          </button>
        </div>
      </header>

      {/* TAB 1: Master-Detail Slash Recipes */}
      {studioTab === 'recipes' && (
        <div className="studio-master-detail" id="recipes-master-detail">
          <aside className="surface-sheet studio-list-pane">
            <div className="studio-list-toolbar">
              <div className="studio-search-box">
                <Search size={13} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
                <input
                  id="recipes-search-input"
                  value={recipeSearch}
                  onChange={(e) => setRecipeSearch(e.target.value)}
                  placeholder={lang === 'de' ? 'Recipe suchen…' : 'Search recipes…'}
                />
              </div>
              <button
                type="button"
                id="new-recipe-btn"
                className="btn btn-primary"
                style={{ padding: '6px 10px', fontSize: 12, flexShrink: 0 }}
                onClick={handleNewRecipe}
              >
                <Plus size={13} />
                {lang === 'de' ? 'Neu' : 'New'}
              </button>
            </div>

            <div className="studio-scope-pills">
              {(['all', 'single_meeting', 'multi_meeting', 'ambient_workspace'] as const).map((sc) => (
                <button
                  key={sc}
                  type="button"
                  className={`mini-btn ${scopeFilter === sc ? 'active-choice' : ''}`}
                  onClick={() => setScopeFilter(sc)}
                >
                  {lang === 'de' ? SCOPE_LABELS[sc].de : SCOPE_LABELS[sc].en}
                </button>
              ))}
            </div>

            <div className="studio-item-list">
              {visibleRecipes.map((rec) => {
                const active = selectedRecipeId === rec.id;
                return (
                  <div
                    key={rec.id}
                    id={`recipe-list-item-${rec.id}`}
                    className={`studio-list-item ${active ? 'active' : ''}`}
                    onClick={() => handleSelectRecipe(rec)}
                    role="button"
                    tabIndex={0}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        handleSelectRecipe(rec);
                      }
                    }}
                  >
                    <div className="studio-list-item-top">
                      <span className="recipe-slug">{rec.slug}</span>
                      <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                        <button
                          type="button"
                          className="icon-ghost-btn"
                          style={{ opacity: rec.is_favorite ? 1 : undefined }}
                          title={lang === 'de' ? 'Favorit' : 'Favorite'}
                          onClick={(e) => {
                            e.stopPropagation();
                            void onSaveRecipe({ ...rec, is_favorite: !rec.is_favorite });
                          }}
                        >
                          <Star
                            size={12}
                            fill={rec.is_favorite ? 'currentColor' : 'none'}
                            style={{ color: rec.is_favorite ? 'var(--accent-ochre)' : undefined }}
                          />
                        </button>
                        <button
                          type="button"
                          className="icon-ghost-btn"
                          title={lang === 'de' ? 'Jetzt ausführen' : 'Run now'}
                          onClick={(e) => {
                            e.stopPropagation();
                            void onRunRecipeInToday(rec.slug);
                          }}
                        >
                          <Play size={11} />
                        </button>
                      </div>
                    </div>
                    <div className="studio-list-item-title">
                      {lang === 'de' ? rec.name_de : rec.name_en}
                    </div>
                    <div className="studio-list-item-desc">
                      {lang === 'de' ? rec.description_de : rec.description_en}
                    </div>
                  </div>
                );
              })}
              {visibleRecipes.length === 0 && (
                <div style={{ padding: 14, fontSize: 12.5, color: 'var(--text-tertiary)' }}>
                  {lang === 'de' ? 'Keine passenden Recipes.' : 'No matching recipes.'}
                </div>
              )}
            </div>
          </aside>

          <section className="surface-sheet studio-editor-pane" id="recipe-editor-pane">
            <div className="section-heading" style={{ marginBottom: 12 }}>
              <span>
                {selectedRecipeId === 'new'
                  ? lang === 'de'
                    ? 'Neues Recipe erstellen'
                    : 'Create Recipe'
                  : lang === 'de'
                    ? `Recipe bearbeiten`
                    : 'Edit Recipe'}
              </span>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                {recipeSavedBanner && <span className="pill pill-sage">{recipeSavedBanner}</span>}
                {selectedRecipeId !== 'new' && (
                  <button
                    type="button"
                    className="mini-btn"
                    onClick={() => onRunRecipeInToday(recipeDraft.slug)}
                  >
                    <Play size={11} style={{ verticalAlign: 'middle', marginRight: 3 }} />
                    {lang === 'de' ? 'Ausführen' : 'Run'}
                  </button>
                )}
              </div>
            </div>

            <form onSubmit={handleSaveRecipeForm} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1.6fr', gap: 10 }}>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Slash-Befehl
                  <input
                    id="recipe-slug-input"
                    className="input-field"
                    style={{ marginTop: 4, fontFamily: 'var(--font-mono)' }}
                    value={recipeDraft.slug}
                    onChange={(e) => setRecipeDraft({ ...recipeDraft, slug: e.target.value })}
                    placeholder="/mein-recipe"
                    required
                  />
                </label>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Name
                  <input
                    id="recipe-name-input"
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={recipeDraft.name_de}
                    onChange={(e) => setRecipeDraft({ ...recipeDraft, name_de: e.target.value })}
                    placeholder="z. B. Architektur-Entscheidungsprotokoll"
                    required
                  />
                </label>
              </div>

              <div style={{ display: 'grid', gridTemplateColumns: '1.5fr 1fr', gap: 10 }}>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Kurzbeschreibung
                  <input
                    id="recipe-desc-input"
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={recipeDraft.description_de}
                    onChange={(e) => setRecipeDraft({ ...recipeDraft, description_de: e.target.value })}
                    placeholder="Wofür wird dieses Recipe genutzt?"
                  />
                </label>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Bereich
                  <select
                    className="select-field"
                    style={{ marginTop: 4 }}
                    value={recipeDraft.scope}
                    onChange={(e) =>
                      setRecipeDraft({ ...recipeDraft, scope: e.target.value as Recipe['scope'] })
                    }
                  >
                    <option value="single_meeting">Einzelnes Meeting</option>
                    <option value="multi_meeting">Mehrere Meetings</option>
                    <option value="ambient_workspace">Arbeitskontext & Meetings</option>
                  </select>
                </label>
              </div>

              <div>
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    gap: 8,
                    flexWrap: 'wrap',
                    marginBottom: 6,
                  }}
                >
                  <span style={{ fontSize: 12.5, fontWeight: 600 }}>Prompt-Vorlage</span>
                  <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                    {TEMPLATE_VARS.map((v) => (
                      <button
                        key={v}
                        type="button"
                        className="mini-btn"
                        style={{ fontFamily: 'var(--font-mono)', fontSize: 11 }}
                        onClick={() =>
                          setRecipeDraft((prev) => ({
                            ...prev,
                            prompt_template: `${prev.prompt_template} ${v}`,
                          }))
                        }
                      >
                        {v}
                      </button>
                    ))}
                  </div>
                </div>
                <textarea
                  id="recipe-prompt-input"
                  className="textarea-field"
                  rows={8}
                  style={{ fontFamily: 'var(--font-mono)', fontSize: 12.2, lineHeight: 1.55 }}
                  value={recipeDraft.prompt_template}
                  onChange={(e) =>
                    setRecipeDraft({ ...recipeDraft, prompt_template: e.target.value })
                  }
                  required
                />
              </div>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
                <button type="submit" id="create-recipe-submit" className="btn btn-primary">
                  <Save size={14} />
                  {selectedRecipeId === 'new'
                    ? lang === 'de'
                      ? 'Recipe erstellen'
                      : 'Create Recipe'
                    : lang === 'de'
                      ? 'Änderungen speichern'
                      : 'Save Changes'}
                </button>

                {selectedRecipeId !== 'new' && !recipeDraft.is_builtin && (
                  <button
                    type="button"
                    className="btn"
                    style={{ color: 'var(--accent-terracotta)' }}
                    onClick={async () => {
                      await onDeleteRecipe(selectedRecipeId);
                      handleNewRecipe();
                    }}
                  >
                    <Trash2 size={13} />
                    {lang === 'de' ? 'Löschen' : 'Delete'}
                  </button>
                )}
              </div>
            </form>
          </section>
        </div>
      )}

      {/* TAB 2: Master-Detail Meeting Summary Templates */}
      {studioTab === 'templates' && (
        <div className="studio-master-detail" id="templates-master-detail">
          <aside className="surface-sheet studio-list-pane" id="meeting-templates-list">
            <div className="studio-list-toolbar">
              <div className="studio-search-box">
                <Search size={13} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
                <input
                  id="templates-search-input"
                  value={templateSearch}
                  onChange={(e) => setTemplateSearch(e.target.value)}
                  placeholder={lang === 'de' ? 'Template suchen…' : 'Search templates…'}
                />
              </div>
              <button
                type="button"
                id="new-template-reset-form-btn"
                className="btn btn-primary"
                style={{ padding: '6px 10px', fontSize: 12, flexShrink: 0 }}
                onClick={handleNewTemplate}
              >
                <Plus size={13} />
                {lang === 'de' ? 'Neu' : 'New'}
              </button>
            </div>

            <div className="studio-item-list">
              {visibleTemplates.map((tpl) => {
                const isDefault = defaultTemplateId === tpl.id;
                const active = selectedTplId === tpl.id;
                return (
                  <div
                    key={tpl.id}
                    id={`template-card-${tpl.id}`}
                    className={`studio-list-item ${active ? 'active' : ''}`}
                    onClick={() => handleSelectTemplateForEdit(tpl)}
                    role="button"
                    tabIndex={0}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        handleSelectTemplateForEdit(tpl);
                      }
                    }}
                  >
                    <div className="studio-list-item-top">
                      <span className="studio-list-item-title">
                        {lang === 'de' ? tpl.name_de : tpl.name_en}
                      </span>
                      <div style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                        {isDefault && (
                          <span className="pill pill-sage" style={{ fontSize: 10.5, padding: '1px 6px' }}>
                            <CheckCircle2 size={10} />
                            {lang === 'de' ? 'Standard' : 'Default'}
                          </span>
                        )}
                      </div>
                    </div>
                    <div className="studio-list-item-desc">
                      {lang === 'de' ? tpl.description_de : tpl.description_en}
                    </div>
                  </div>
                );
              })}
            </div>
          </aside>

          <section className="surface-sheet studio-editor-pane" id="meeting-template-editor">
            <div className="section-heading" style={{ marginBottom: 12 }}>
              <span>
                {editingTpl.id
                  ? editingTpl.name_de || (lang === 'de' ? 'Template bearbeiten' : 'Edit Template')
                  : lang === 'de'
                    ? 'Neues Template erstellen'
                    : 'Create Template'}
              </span>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                {tplSavedBanner && <span className="pill pill-sage">{tplSavedBanner}</span>}
                {selectedTemplateObj && defaultTemplateId !== selectedTemplateObj.id && (
                  <button
                    type="button"
                    id={`set-default-template-btn-${selectedTemplateObj.id}`}
                    className="mini-btn"
                    onClick={() => onSetDefaultTemplate(selectedTemplateObj.id)}
                  >
                    {lang === 'de' ? 'Als Standard setzen' : 'Set as Default'}
                  </button>
                )}
                {selectedTemplateObj && defaultTemplateId === selectedTemplateObj.id && (
                  <span className="pill pill-sage">
                    <CheckCircle2 size={11} />
                    {lang === 'de' ? 'Standard-Template' : 'Default Template'}
                  </span>
                )}
              </div>
            </div>

            <form
              onSubmit={handleSaveTemplateForm}
              style={{ display: 'flex', flexDirection: 'column', gap: 12 }}
            >
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1.3fr', gap: 10 }}>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Name
                  <input
                    id="studio-template-name-input"
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={editingTpl.name_de}
                    onChange={(e) => setEditingTpl({ ...editingTpl, name_de: e.target.value })}
                    placeholder={lang === 'de' ? 'z. B. Kompaktes Status-Update' : 'e.g. Compact Status Sync'}
                    required
                  />
                </label>

                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  {lang === 'de' ? 'Kurzbeschreibung' : 'Short Description'}
                  <input
                    id="studio-template-desc-input"
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={editingTpl.description_de}
                    onChange={(e) =>
                      setEditingTpl({ ...editingTpl, description_de: e.target.value })
                    }
                    placeholder={
                      lang === 'de'
                        ? 'Wofür soll dieses Template genutzt werden?'
                        : 'When should this template be used?'
                    }
                  />
                </label>
              </div>

              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                {lang === 'de' ? 'Gliederung & KI-Anweisungen' : 'Sections & AI Instructions'}
                <textarea
                  id="studio-template-prompt-input"
                  className="textarea-field"
                  style={{
                    marginTop: 5,
                    minHeight: 230,
                    fontFamily: 'var(--font-mono)',
                    fontSize: 12.2,
                    lineHeight: 1.55,
                  }}
                  value={editingTpl.sections_prompt}
                  onChange={(e) =>
                    setEditingTpl({ ...editingTpl, sections_prompt: e.target.value })
                  }
                  required
                />
              </label>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                <button type="submit" id="studio-save-template-btn" className="btn btn-primary">
                  <Save size={14} />
                  {editingTpl.id
                    ? lang === 'de'
                      ? 'Änderungen speichern'
                      : 'Save Changes'
                    : lang === 'de'
                      ? 'Template erstellen'
                      : 'Create Template'}
                </button>

                <div style={{ display: 'flex', gap: 8 }}>
                  {editingTpl.id && editingBuiltin && (
                    <button
                      type="button"
                      id={`reset-template-btn-${editingTpl.id}`}
                      className="btn"
                      onClick={async () => {
                        await onResetTemplate(editingTpl.id!);
                        setTplSavedBanner(lang === 'de' ? 'Zurückgesetzt' : 'Reset');
                        window.setTimeout(() => setTplSavedBanner(null), 2000);
                      }}
                    >
                      <RotateCcw size={13} />
                      {lang === 'de' ? 'Standard wiederherstellen' : 'Reset Built-in'}
                    </button>
                  )}

                  {editingTpl.id && !editingBuiltin && (
                    <button
                      type="button"
                      id={`delete-template-btn-${editingTpl.id}`}
                      className="btn"
                      style={{ color: 'var(--accent-terracotta)' }}
                      onClick={async () => {
                        await onDeleteTemplate(editingTpl.id!);
                        handleNewTemplate();
                      }}
                    >
                      <Trash2 size={13} />
                      {lang === 'de' ? 'Löschen' : 'Delete'}
                    </button>
                  )}
                </div>
              </div>
            </form>
          </section>
        </div>
      )}
    </div>
  );
};
