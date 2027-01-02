import React, { useEffect, useMemo, useState } from 'react';
import {
  Mic,
  Save,
  Plus,
  Trash2,
  Sparkles,
  BookOpen,
  CheckCircle2,
  Volume2,
  User,
  Search,
} from 'lucide-react';
import type {
  DaemonTelemetry,
  Language,
  LearnedPreference,
  UserProfile,
  VocabularyEntry,
  VocabularyUpsert,
} from '../types';
import { t } from '../lib/i18n';
import { parseMisspellings, vocabularyTermError } from '../lib/vocabulary';
import { VocabularyLabel } from '../components/DictationStylesSection';

interface PersonalizationViewProps {
  lang: Language;
  profile: UserProfile;
  telemetry?: DaemonTelemetry;
  vocabulary: VocabularyEntry[];
  learnedPreferences: LearnedPreference[];
  onSaveProfile: (profile: UserProfile) => Promise<void>;
  onEnrollSelfVoiceprint: () => Promise<void>;
  onUpsertVocabulary: (entry: VocabularyUpsert) => Promise<void>;
  onDeleteVocabulary: (id: string) => Promise<void>;
  onToggleLearnedPref: (id: string, isActive: boolean) => Promise<void>;
  onAddLearnedPref: (category: string, factText: string) => Promise<void>;
  onDeleteLearnedPref: (id: string) => Promise<void>;
}

type PersonalizationTab = 'profile' | 'rules' | 'glossary';

const PREF_CATEGORIES = [
  { id: 'Stil & Format', labelDe: 'Stil & Format', labelEn: 'Style & Format' },
  { id: 'Arbeitsweise', labelDe: 'Arbeitsweise', labelEn: 'Workflow' },
  { id: 'Prioritäten', labelDe: 'Prioritäten', labelEn: 'Priorities' },
  { id: 'Tech-Stack', labelDe: 'Tech-Stack', labelEn: 'Tech Stack' },
  { id: 'Kommunikation', labelDe: 'Kommunikation', labelEn: 'Communication' },
] as const;

const TONE_PRESETS = [
  {
    labelDe: 'Präzise & strukturiert',
    labelEn: 'Concise & structured',
    textDe: 'Präzise Bulletpoints, Entscheidungen zuerst, keine Füllwörter.',
    textEn: 'Concise bullets, decisions first, no filler words.',
  },
  {
    labelDe: 'Executive Summary',
    labelEn: 'Executive summary',
    textDe: 'Kurzfassung auf Management-Niveau mit Risiken, Kennzahlen und klaren Verantwortlichen.',
    textEn: 'Executive-level briefs highlighting risks, metrics, and clear owners.',
  },
  {
    labelDe: 'Technisch & konkret',
    labelEn: 'Technical & concrete',
    textDe: 'Fachbegriffe exakt beibehalten, Architektur-Entscheidungen und Abhängigkeiten klar benennen.',
    textEn: 'Preserve exact technical terms and call out architecture decisions and dependencies.',
  },
] as const;

export const PersonalizationView: React.FC<PersonalizationViewProps> = ({
  lang,
  profile,
  telemetry,
  vocabulary,
  learnedPreferences,
  onSaveProfile,
  onEnrollSelfVoiceprint,
  onUpsertVocabulary,
  onDeleteVocabulary,
  onToggleLearnedPref,
  onAddLearnedPref,
  onDeleteLearnedPref,
}) => {
  const [activeTab, setActiveTab] = useState<PersonalizationTab>('profile');
  const [form, setForm] = useState<UserProfile>(profile);
  const [projectsInput, setProjectsInput] = useState(profile.active_projects.join(', '));
  const [vocTerm, setVocTerm] = useState('');
  const [vocHint, setVocHint] = useState('');
  const [vocWrong, setVocWrong] = useState('');
  const [vocError, setVocError] = useState<string | null>(null);
  const [vocProj, setVocProj] = useState('backtext');
  const [vocSearch, setVocSearch] = useState('');
  const [savedBanner, setSavedBanner] = useState(false);

  // Guided 5-second Voiceprint Calibration state
  const [calibrating, setCalibrating] = useState(false);
  const [calibrationSecsLeft, setCalibrationSecsLeft] = useState(5);
  const [calibrationDone, setCalibrationDone] = useState(false);

  // Manageable AI Work Rules & Preferences state
  const [newPrefCategory, setNewPrefCategory] = useState<string>('Stil & Format');
  const [newPrefText, setNewPrefText] = useState('');
  const [ruleFilter, setRuleFilter] = useState<string>('all');

  useEffect(() => {
    setForm(profile);
    setProjectsInput(profile.active_projects.join(', '));
  }, [profile]);

  useEffect(() => {
    if (!calibrating) {
      setCalibrationSecsLeft(5);
      return;
    }
    setCalibrationSecsLeft(5);
    const timer = window.setInterval(() => {
      setCalibrationSecsLeft((prev) => (prev > 1 ? prev - 1 : 0));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [calibrating]);

  const handleProfileSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const projects = projectsInput
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    await onSaveProfile({ ...form, active_projects: projects });
    setSavedBanner(true);
    setTimeout(() => setSavedBanner(false), 1800);
  };

  const samplePhrase =
    lang === 'de'
      ? `„Hallo, ich bin ${form.display_name || 'Luka'}. Ich spreche jetzt in normaler Gesprächslautstärke, damit backtext meine Stimme im Meeting klar von anderen Teilnehmern trennen kann.“`
      : `"Hi, I'm ${form.display_name || 'Luka'}. I'm speaking at my normal conversation volume so backtext can reliably distinguish my voice from other speakers during meetings."`;

  const calibrationProgressPct = calibrating ? Math.min(100, ((5 - calibrationSecsLeft) / 5) * 100) : 0;

  const activeRuleCount = useMemo(
    () => learnedPreferences.filter((p) => p.is_active).length,
    [learnedPreferences],
  );

  const filteredRules = useMemo(() => {
    if (ruleFilter === 'all') return learnedPreferences;
    return learnedPreferences.filter((p) => p.category === ruleFilter);
  }, [learnedPreferences, ruleFilter]);

  const filteredVocabulary = useMemo(() => {
    const q = vocSearch.trim().toLowerCase();
    if (!q) return vocabulary;
    return vocabulary.filter(
      (v) =>
        v.term.toLowerCase().includes(q) ||
        (v.phonetic_hint ?? '').toLowerCase().includes(q) ||
        (v.project_tag ?? '').toLowerCase().includes(q) ||
        (v.misspellings ?? []).some((m) => m.toLowerCase().includes(q)),
    );
  }, [vocabulary, vocSearch]);

  return (
    <div className="page-container">
      <header className="page-header">
        <div>
          <h1 className="page-title">
            {lang === 'de' ? 'Personalisierung' : 'Personalization'}
          </h1>
          <p className="page-subtitle">
            {lang === 'de'
              ? 'Profil, Schreibstil, Stimmprofil, KI-Arbeitsregeln und Fachglossar.'
              : 'Profile, writing style, voiceprint, AI work rules, and glossary.'}
          </p>
        </div>
        <div className="tab-strip">
          <button
            type="button"
            id="pers-tab-profile"
            className={`tab-btn ${activeTab === 'profile' ? 'active' : ''}`}
            onClick={() => setActiveTab('profile')}
          >
            {lang === 'de' ? 'Profil & Stimme' : 'Profile & Voice'}
          </button>
          <button
            type="button"
            id="pers-tab-rules"
            className={`tab-btn ${activeTab === 'rules' ? 'active' : ''}`}
            onClick={() => setActiveTab('rules')}
          >
            {lang === 'de' ? 'KI-Arbeitsregeln' : 'AI Work Rules'}
            <span className="tab-count-chip">{activeRuleCount}</span>
          </button>
          <button
            type="button"
            id="pers-tab-glossary"
            className={`tab-btn ${activeTab === 'glossary' ? 'active' : ''}`}
            onClick={() => setActiveTab('glossary')}
          >
            {lang === 'de' ? 'Fachglossar' : 'Glossary'}
            <span className="tab-count-chip">{vocabulary.length}</span>
          </button>
        </div>
      </header>

      {/* TAB 1: Balanced 2-column Profile + Writing Style, plus Full-Width Voiceprint Calibration */}
      {activeTab === 'profile' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
          <form onSubmit={handleProfileSubmit} className="two-col-grid" style={{ alignItems: 'stretch' }}>
            {/* Left Card: Identity, Language & Active Projects */}
            <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 13 }}>
              <h2 className="section-heading" style={{ marginBottom: 0 }}>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <User size={15} />
                  {lang === 'de' ? 'Identität & Sprache' : 'Identity & Language'}
                </span>
              </h2>

              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Name
                  <input
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={form.display_name}
                    onChange={(e) => setForm({ ...form, display_name: e.target.value })}
                  />
                </label>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  Organisation
                  <input
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={form.organization}
                    onChange={(e) => setForm({ ...form, organization: e.target.value })}
                  />
                </label>
              </div>

              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  {lang === 'de' ? 'E-Mail (optional)' : 'Email (optional)'}
                  <input
                    id="profile-email-input"
                    type="email"
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={form.email ?? ''}
                    placeholder={lang === 'de' ? 'name@firma.de' : 'name@company.com'}
                    onChange={(e) => setForm({ ...form, email: e.target.value })}
                  />
                </label>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  {lang === 'de' ? 'Rolle & Fokus' : 'Role & Focus'}
                  <input
                    className="input-field"
                    style={{ marginTop: 4 }}
                    value={form.role}
                    onChange={(e) => setForm({ ...form, role: e.target.value })}
                  />
                </label>
              </div>

              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  {t(lang, 'languageLabel')}
                  <select
                    id="ui-language-select"
                    className="select-field"
                    style={{ marginTop: 4 }}
                    value={form.ui_language}
                    onChange={(e) => setForm({ ...form, ui_language: e.target.value as Language })}
                  >
                    <option value="de">Deutsch (Standard)</option>
                    <option value="en">English</option>
                  </select>
                </label>
                <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                  {t(lang, 'outputLangLabel')}
                  <select
                    className="select-field"
                    style={{ marginTop: 4 }}
                    value={form.preferred_output_language}
                    onChange={(e) =>
                      setForm({ ...form, preferred_output_language: e.target.value as Language })
                    }
                  >
                    <option value="de">Deutsch</option>
                    <option value="en">English</option>
                  </select>
                </label>
              </div>

              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                {lang === 'de' ? 'Aktive Projekte (kommagetrennt)' : 'Active Projects (comma-separated)'}
                <input
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={projectsInput}
                  onChange={(e) => setProjectsInput(e.target.value)}
                />
              </label>
            </section>

            {/* Right Card: Writing Style, Tone Presets & Save CTA */}
            <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 13 }}>
              <h2 className="section-heading" style={{ marginBottom: 0 }}>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <Sparkles size={15} />
                  {lang === 'de' ? 'Schreibstil & Tonfall' : 'Writing Style & Tone'}
                </span>
                {savedBanner && (
                  <span className="pill pill-sage">{lang === 'de' ? 'Gespeichert' : 'Saved'}</span>
                )}
              </h2>

              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                {lang === 'de' ? 'Bevorzugter Schreibstil' : 'Preferred Writing Style'}
                <input
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={form.writing_style}
                  onChange={(e) => setForm({ ...form, writing_style: e.target.value })}
                />
              </label>

              <label style={{ fontSize: 12.5, fontWeight: 600, display: 'flex', flexDirection: 'column', flex: 1 }}>
                {lang === 'de'
                  ? 'Tonfall-Anweisungen für KI & MCP'
                  : 'Tone Instructions for AI & MCP'}
                <textarea
                  className="textarea-field"
                  rows={4}
                  style={{ marginTop: 4, flex: 1, minHeight: 92 }}
                  value={form.tone_instructions}
                  onChange={(e) => setForm({ ...form, tone_instructions: e.target.value })}
                />
              </label>

              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                {TONE_PRESETS.map((preset) => (
                  <button
                    key={preset.labelDe}
                    type="button"
                    className="mini-btn"
                    onClick={() =>
                      setForm((prev) => ({
                        ...prev,
                        tone_instructions: lang === 'de' ? preset.textDe : preset.textEn,
                      }))
                    }
                  >
                    + {lang === 'de' ? preset.labelDe : preset.labelEn}
                  </button>
                ))}
              </div>

              <div style={{ display: 'flex', justifyContent: 'flex-end', alignItems: 'center', gap: 10, marginTop: 'auto', paddingTop: 4 }}>
                <button
                  type="submit"
                  id="save-profile-btn"
                  className="btn btn-primary"
                >
                  <Save size={14} />
                  {t(lang, 'saveProfile')}
                </button>
              </div>
            </section>
          </form>

          {/* Full-width Balanced Self-Voiceprint Calibration Strip */}
          <section className="surface-sheet" id="voiceprint-calibration-card" style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div className="section-heading" style={{ marginBottom: 0 }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Mic size={15} />
                {lang === 'de' ? 'Eigenes Stimmprofil (Sprechererkennung)' : 'Neural Self-Voiceprint'}
              </span>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                {profile.has_self_voiceprint && (
                  <span
                    id="self-voiceprint-model-pill"
                    className={`pill ${
                      profile.self_voiceprint_model === 'wespeaker_v2' ? 'pill-sage' : 'pill-ochre'
                    }`}
                  >
                    {profile.self_voiceprint_model === 'wespeaker_v2'
                      ? 'Neural (WeSpeaker)'
                      : lang === 'de'
                        ? 'Akustisch (Legacy)'
                        : 'Acoustic (Legacy)'}
                  </span>
                )}
                <span className={`pill ${profile.has_self_voiceprint ? 'pill-sage' : 'pill-ochre'}`}>
                  {profile.has_self_voiceprint
                    ? lang === 'de'
                      ? 'Kalibriert'
                      : 'Calibrated'
                    : lang === 'de'
                      ? 'Nicht kalibriert'
                      : 'Not calibrated'}
                </span>
              </span>
            </div>

            <div className="voiceprint-horizontal-grid">
              <div className={`voiceprint-guide-box ${calibrating ? 'recording' : ''}`}>
                <div className="voiceprint-guide-step">
                  <Volume2
                    size={13}
                    style={{
                      color: calibrating ? 'var(--accent-terracotta)' : 'var(--accent-sage)',
                      flexShrink: 0,
                    }}
                  />
                  <span>
                    {calibrating
                      ? lang === 'de'
                        ? `Aufnahme läuft — bitte jetzt laut vorlesen (${calibrationSecsLeft}s)`
                        : `Recording — please read aloud now (${calibrationSecsLeft}s)`
                      : profile.has_self_voiceprint && profile.self_voiceprint_model !== 'wespeaker_v2'
                        ? lang === 'de'
                          ? 'Einmal kurz neu kalibrieren (5s), um auf das neuronale WeSpeaker-Profil umzustellen:'
                          : 'Recalibrate once (5s) to upgrade to a neural WeSpeaker voiceprint:'
                        : lang === 'de'
                          ? 'Eine einzige 5-Sekunden-Aufnahme genügt für ein neuronales WeSpeaker-Stimmprofil:'
                          : 'A single 5-second recording builds your neural WeSpeaker voiceprint:'}
                  </span>
                </div>
                <blockquote className="voiceprint-sample-quote" id="voiceprint-sample-quote">
                  {samplePhrase}
                </blockquote>

                {calibrating && (
                  <div className="voiceprint-progress-track">
                    <div
                      className="voiceprint-progress-fill"
                      style={{ width: `${Math.max(12, calibrationProgressPct)}%` }}
                    />
                  </div>
                )}
              </div>

              <div className="voiceprint-action-col">
                <button
                  type="button"
                  id="enroll-voiceprint-btn"
                  className={calibrating ? 'btn btn-recording' : 'btn btn-sage'}
                  disabled={calibrating}
                  onClick={async () => {
                    setCalibrationDone(false);
                    setCalibrating(true);
                    try {
                      await onEnrollSelfVoiceprint();
                      setCalibrationDone(true);
                      window.setTimeout(() => setCalibrationDone(false), 3500);
                    } finally {
                      setCalibrating(false);
                    }
                  }}
                >
                  <Mic size={14} />
                  {calibrating
                    ? lang === 'de'
                      ? `Aufnahme läuft (${calibrationSecsLeft}s)…`
                      : `Recording (${calibrationSecsLeft}s)…`
                    : profile.has_self_voiceprint
                      ? lang === 'de'
                        ? 'Neu kalibrieren (5s)'
                        : 'Recalibrate (5s)'
                      : lang === 'de'
                        ? '5s Kalibrierung starten'
                        : 'Start 5s Calibration'}
                </button>

                {telemetry && !telemetry.neural_voiceprints_ready && !calibrating && (
                  <span className="mono-ts" style={{ color: 'var(--text-muted)', fontSize: 11.5, textAlign: 'center' }}>
                    {lang === 'de'
                      ? 'Lädt WeSpeaker-Modell automatisch'
                      : 'Auto-downloads WeSpeaker model'}
                  </span>
                )}

                {calibrationDone && (
                  <span className="pill pill-sage" id="voiceprint-calibrated-toast">
                    <CheckCircle2 size={11} />
                    {lang === 'de' ? 'Stimmprofil gespeichert' : 'Voiceprint saved'}
                  </span>
                )}
              </div>
            </div>
          </section>
        </div>
      )}

      {/* TAB 2: Full-Width Structured AI Work Rules (Zero Cramped Wrapping!) */}
      {activeTab === 'rules' && (
        <section className="surface-sheet" id="ai-work-rules-card" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div className="section-heading" style={{ marginBottom: 0 }}>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
              <Sparkles size={15} />
              {lang === 'de' ? 'KI-Arbeitsregeln & Präferenzen' : 'AI Work Rules & Preferences'}
            </span>
            <span className="mono-ts">
              {activeRuleCount} / {learnedPreferences.length} {lang === 'de' ? 'aktiv' : 'active'}
            </span>
          </div>

          <p style={{ margin: 0, fontSize: 12.6, color: 'var(--text-secondary)', lineHeight: 1.5 }}>
            {lang === 'de'
              ? 'Aktive Regeln fließen automatisch in Meeting-Zusammenfassungen, KI-Chat und MCP-Agenten ein. Deaktivierte Regeln bleiben gespeichert, werden aber ignoriert.'
              : 'Active rules are injected automatically into meeting summaries, AI chat, and MCP agents. Inactive rules stay saved without taking effect.'}
          </p>

          {/* Clean top inline Add Rule bar */}
          <form
            id="add-ai-rule-form"
            onSubmit={async (e) => {
              e.preventDefault();
              if (!newPrefText.trim()) return;
              await onAddLearnedPref(newPrefCategory, newPrefText.trim());
              setNewPrefText('');
            }}
            className="pers-inline-form"
          >
            <select
              id="new-rule-category-select"
              className="select-field"
              style={{ width: 170, flexShrink: 0 }}
              value={newPrefCategory}
              onChange={(e) => setNewPrefCategory(e.target.value)}
            >
              {PREF_CATEGORIES.map((c) => (
                <option key={c.id} value={c.id}>
                  {lang === 'de' ? c.labelDe : c.labelEn}
                </option>
              ))}
            </select>
            <input
              id="new-rule-text-input"
              className="input-field"
              style={{ flex: 1, minWidth: 220 }}
              value={newPrefText}
              onChange={(e) => setNewPrefText(e.target.value)}
              placeholder={
                lang === 'de'
                  ? 'Neue KI-Regel (z. B. Risiken immer zuerst nennen, Action Items mit Frist)…'
                  : 'New AI rule (e.g. Always highlight risks first, include due dates)…'
              }
            />
            <button
              type="submit"
              id="add-rule-submit-btn"
              className="btn btn-primary"
              disabled={!newPrefText.trim()}
            >
              <Plus size={14} />
              {lang === 'de' ? 'Regel hinzufügen' : 'Add Rule'}
            </button>
          </form>

          {/* Category filter pills */}
          {learnedPreferences.length > 0 && (
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
              <button
                type="button"
                className={`mini-btn ${ruleFilter === 'all' ? 'active-choice' : ''}`}
                onClick={() => setRuleFilter('all')}
              >
                {lang === 'de' ? 'Alle' : 'All'} ({learnedPreferences.length})
              </button>
              {Array.from(new Set(learnedPreferences.map((p) => p.category))).map((cat) => (
                <button
                  key={cat}
                  type="button"
                  className={`mini-btn ${ruleFilter === cat ? 'active-choice' : ''}`}
                  onClick={() => setRuleFilter(cat)}
                >
                  {cat} ({learnedPreferences.filter((p) => p.category === cat).length})
                </button>
              ))}
            </div>
          )}

          {/* Clean single-line aligned rule rows */}
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }} id="ai-work-rules-list">
            {filteredRules.length === 0 ? (
              <div
                className="transcript-row"
                style={{ fontSize: 12.8, color: 'var(--text-tertiary)', background: 'var(--bg-surface-subtle)' }}
              >
                {lang === 'de'
                  ? 'Keine Regeln in dieser Kategorie — lege oben direkt eine eigene KI-Arbeitsregel an.'
                  : 'No rules in this category — add a custom AI work rule above.'}
              </div>
            ) : (
              filteredRules.map((pref) => (
                <div
                  key={pref.id}
                  className={`work-rule-row ${pref.is_active ? '' : 'inactive'}`}
                >
                  <div className="work-rule-content">
                    <div className="work-rule-text">{pref.fact_text}</div>
                    <div className="work-rule-meta">
                      <span className="pill pill-neutral">{pref.category}</span>
                      {pref.source_ref && <span className="mono-ts">{pref.source_ref}</span>}
                    </div>
                  </div>
                  <div className="work-rule-controls">
                    <label className={`rule-active-toggle ${pref.is_active ? 'on' : ''}`}>
                      <input
                        type="checkbox"
                        checked={pref.is_active}
                        onChange={(e) => onToggleLearnedPref(pref.id, e.target.checked)}
                      />
                      <span>
                        {pref.is_active
                          ? lang === 'de'
                            ? 'Aktiv'
                            : 'Active'
                          : lang === 'de'
                            ? 'Aus'
                            : 'Off'}
                      </span>
                    </label>
                    <button
                      type="button"
                      className="mini-btn"
                      title={lang === 'de' ? 'Regel löschen' : 'Delete rule'}
                      onClick={() => onDeleteLearnedPref(pref.id)}
                    >
                      <Trash2 size={12} />
                    </button>
                  </div>
                </div>
              ))
            )}
          </div>
        </section>
      )}

      {/* TAB 3: Full-Width Searchable Custom Glossary */}
      {activeTab === 'glossary' && (
        <section className="surface-sheet" id="personalization-glossary-card" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div className="section-heading" style={{ marginBottom: 0 }}>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
              <BookOpen size={15} />
              {lang === 'de' ? 'Fachglossar (STT & Kontext)' : 'Custom Vocabulary (STT & Context)'}
            </span>
            <span className="mono-ts">
              {vocabulary.length} {lang === 'de' ? 'Einträge' : 'entries'}
            </span>
          </div>

          <p style={{ margin: 0, fontSize: 12.6, color: 'var(--text-secondary)', lineHeight: 1.5 }}>
            {lang === 'de'
              ? 'Produktnamen, Kürzel und Fachbegriffe verbessern Transkription (Whisper) und Projekt-Zuordnung.'
              : 'Product names, acronyms, and domain terms improve transcription accuracy and project attribution.'}
          </p>

          <form
            onSubmit={async (e) => {
              e.preventDefault();
              if (!vocTerm.trim()) return;
              const misspellings = parseMisspellings(vocWrong);
              const error = [vocTerm, ...misspellings]
                .map((s) => vocabularyTermError(s, lang))
                .find(Boolean);
              if (error) {
                setVocError(error);
                return;
              }
              try {
                await onUpsertVocabulary({
                  term: vocTerm.trim(),
                  phoneticHint: vocHint.trim(),
                  category: 'Produkt / Fachbegriff',
                  projectTag: vocProj.trim(),
                  misspellings,
                });
                setVocTerm('');
                setVocHint('');
                setVocWrong('');
                setVocError(null);
              } catch (err) {
                setVocError(err instanceof Error ? err.message : String(err));
              }
            }}
            className="pers-inline-form"
          >
            <input
              className="input-field"
              style={{ flex: 1.2, minWidth: 160 }}
              value={vocTerm}
              onChange={(e) => setVocTerm(e.target.value)}
              placeholder={lang === 'de' ? 'Begriff / Produktname' : 'Term / Product name'}
            />
            <input
              className="input-field"
              style={{ flex: 1, minWidth: 150 }}
              value={vocHint}
              onChange={(e) => setVocHint(e.target.value)}
              placeholder={lang === 'de' ? 'Aussprache-Hinweis (optional)' : 'Phonetic hint (optional)'}
            />
            <input
              className="input-field"
              id="glossary-misspellings-input"
              style={{ flex: 1, minWidth: 150 }}
              value={vocWrong}
              onChange={(e) => setVocWrong(e.target.value)}
              placeholder={lang === 'de' ? 'Falsch erkannt als (optional)' : 'Misheard as (optional)'}
            />
            <input
              className="input-field"
              style={{ width: 135, flexShrink: 0 }}
              value={vocProj}
              onChange={(e) => setVocProj(e.target.value)}
              placeholder={lang === 'de' ? 'Projekt' : 'Project'}
            />
            <button type="submit" className="btn btn-primary" disabled={!vocTerm.trim()}>
              <Plus size={14} />
              {lang === 'de' ? 'Hinzufügen' : 'Add'}
            </button>
          </form>

          {vocError && (
            <p className="vt-form-error" role="alert">
              {vocError}
            </p>
          )}

          {vocabulary.length > 4 && (
            <div style={{ position: 'relative', maxWidth: 340 }}>
              <Search
                size={13}
                style={{
                  position: 'absolute',
                  left: 10,
                  top: '50%',
                  transform: 'translateY(-50%)',
                  color: 'var(--text-tertiary)',
                }}
              />
              <input
                className="input-field"
                style={{ paddingLeft: 30 }}
                value={vocSearch}
                onChange={(e) => setVocSearch(e.target.value)}
                placeholder={lang === 'de' ? 'Glossar filtern…' : 'Filter glossary…'}
              />
            </div>
          )}

          <div className="glossary-grid">
            {filteredVocabulary.length === 0 ? (
              <div
                className="transcript-row"
                style={{ fontSize: 12.8, color: 'var(--text-tertiary)', background: 'var(--bg-surface-subtle)' }}
              >
                {lang === 'de' ? 'Keine Glossar-Einträge gefunden.' : 'No glossary entries found.'}
              </div>
            ) : (
              filteredVocabulary.map((v) => (
                <div key={v.id} className="glossary-item-row">
                  <VocabularyLabel entry={v} lang={lang} />
                  <button
                    type="button"
                    className="mini-btn"
                    title={lang === 'de' ? 'Entfernen' : 'Delete'}
                    onClick={() => onDeleteVocabulary(v.id)}
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              ))
            )}
          </div>
        </section>
      )}
    </div>
  );
};
