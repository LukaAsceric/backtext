import React, { useEffect, useState } from 'react';
import { Mic, Save, Plus, Trash2, Sparkles, BookOpen, CheckCircle2, Volume2 } from 'lucide-react';
import type {
  Language,
  LearnedPreference,
  UserProfile,
  VocabularyEntry,
} from '../types';
import { t } from '../lib/i18n';

interface PersonalizationViewProps {
  lang: Language;
  profile: UserProfile;
  vocabulary: VocabularyEntry[];
  learnedPreferences: LearnedPreference[];
  onSaveProfile: (profile: UserProfile) => Promise<void>;
  onEnrollSelfVoiceprint: () => Promise<void>;
  onAddVocabulary: (term: string, hint: string, category: string, projectTag: string) => Promise<void>;
  onDeleteVocabulary: (id: string) => Promise<void>;
  onToggleLearnedPref: (id: string, isActive: boolean) => Promise<void>;
  onAddLearnedPref: (category: string, factText: string) => Promise<void>;
  onDeleteLearnedPref: (id: string) => Promise<void>;
}

const PREF_CATEGORIES = [
  { id: 'Stil & Format', labelDe: 'Stil & Format', labelEn: 'Style & Format' },
  { id: 'Arbeitsweise', labelDe: 'Arbeitsweise', labelEn: 'Workflow' },
  { id: 'Prioritäten', labelDe: 'Prioritäten', labelEn: 'Priorities' },
  { id: 'Tech-Stack', labelDe: 'Tech-Stack', labelEn: 'Tech Stack' },
  { id: 'Kommunikation', labelDe: 'Kommunikation', labelEn: 'Communication' },
] as const;

export const PersonalizationView: React.FC<PersonalizationViewProps> = ({
  lang,
  profile,
  vocabulary,
  learnedPreferences,
  onSaveProfile,
  onEnrollSelfVoiceprint,
  onAddVocabulary,
  onDeleteVocabulary,
  onToggleLearnedPref,
  onAddLearnedPref,
  onDeleteLearnedPref,
}) => {
  const [form, setForm] = useState<UserProfile>(profile);
  const [projectsInput, setProjectsInput] = useState(profile.active_projects.join(', '));
  const [vocTerm, setVocTerm] = useState('');
  const [vocHint, setVocHint] = useState('');
  const [vocProj, setVocProj] = useState('backtext');
  const [savedBanner, setSavedBanner] = useState(false);

  // Guided 5-second Voiceprint Calibration state
  const [calibrating, setCalibrating] = useState(false);
  const [calibrationSecsLeft, setCalibrationSecsLeft] = useState(5);
  const [calibrationDone, setCalibrationDone] = useState(false);

  // Manageable AI Work Rules & Preferences state
  const [newPrefCategory, setNewPrefCategory] = useState<string>('Stil & Format');
  const [newPrefText, setNewPrefText] = useState('');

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
      </header>

      <div className="two-col-grid" style={{ alignItems: 'start' }}>
        {/* Left: Personal Profile, Language & Tone (Reading Width lives solely in Settings -> Meetings) */}
        <section className="surface-sheet">
          <h2 className="section-heading">
            <span>{lang === 'de' ? 'Persönliches Profil & Sprache' : 'Identity, Language & Tone'}</span>
            {savedBanner && <span className="pill pill-sage">{lang === 'de' ? 'Gespeichert' : 'Saved'}</span>}
          </h2>
          <form onSubmit={handleProfileSubmit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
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

            <label style={{ fontSize: 12.5, fontWeight: 600 }}>
              {lang === 'de' ? 'Rolle & Fokus' : 'Role & Focus'}
              <input
                className="input-field"
                style={{ marginTop: 4 }}
                value={form.role}
                onChange={(e) => setForm({ ...form, role: e.target.value })}
              />
            </label>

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

            <label style={{ fontSize: 12.5, fontWeight: 600 }}>
              {lang === 'de' ? 'Bevorzugter Schreibstil' : 'Preferred Writing Style'}
              <input
                className="input-field"
                style={{ marginTop: 4 }}
                value={form.writing_style}
                onChange={(e) => setForm({ ...form, writing_style: e.target.value })}
              />
            </label>

            <label style={{ fontSize: 12.5, fontWeight: 600 }}>
              {lang === 'de'
                ? 'Tonfall-Anweisungen für KI & MCP'
                : 'Tone Instructions for AI & MCP'}
              <textarea
                className="textarea-field"
                rows={3}
                style={{ marginTop: 4 }}
                value={form.tone_instructions}
                onChange={(e) => setForm({ ...form, tone_instructions: e.target.value })}
              />
            </label>

            <button
              type="submit"
              id="save-profile-btn"
              className="btn btn-primary"
              style={{ alignSelf: 'flex-start' }}
            >
              <Save size={14} />
              {t(lang, 'saveProfile')}
            </button>
          </form>
        </section>

        {/* Right: Guided Voiceprint Calibration + Manageable AI Work Rules */}
        <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
          <section className="surface-sheet" id="voiceprint-calibration-card" style={{ display: 'flex', flexDirection: 'column', gap: 11 }}>
            <h2 className="section-heading" style={{ marginBottom: 0 }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Mic size={15} />
                {lang === 'de' ? 'Eigenes Stimmprofil' : 'Acoustic Self-Voiceprint'}
              </span>
              <span className={`pill ${profile.has_self_voiceprint ? 'pill-sage' : 'pill-ochre'}`}>
                {profile.has_self_voiceprint
                  ? lang === 'de'
                    ? 'Kalibriert'
                    : 'Calibrated'
                  : lang === 'de'
                    ? 'Nicht kalibriert'
                    : 'Not calibrated'}
              </span>
            </h2>

            <div className={`voiceprint-guide-box ${calibrating ? 'recording' : ''}`}>
              <div className="voiceprint-guide-step">
                <Volume2 size={13} style={{ color: calibrating ? 'var(--accent-terracotta)' : 'var(--accent-sage)', flexShrink: 0 }} />
                <span>
                  {calibrating
                    ? lang === 'de'
                      ? `Aufnahme läuft — bitte jetzt laut vorlesen (${calibrationSecsLeft}s)`
                      : `Recording — please read aloud now (${calibrationSecsLeft}s)`
                    : lang === 'de'
                      ? 'Starte die 5-Sekunden-Aufnahme und lies diesen Satz in normaler Lautstärke vor:'
                      : 'Start the 5-second recording and read this sentence aloud at normal volume:'}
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

            <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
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
                      ? 'Stimmprofil neu kalibrieren (5s)'
                      : 'Recalibrate Voiceprint (5s)'
                    : lang === 'de'
                      ? '5s Kalibrierung starten'
                      : 'Start 5s Calibration'}
              </button>

              {calibrationDone && (
                <span className="pill pill-sage" id="voiceprint-calibrated-toast">
                  <CheckCircle2 size={11} />
                  {lang === 'de' ? 'Stimmprofil gespeichert' : 'Voiceprint saved'}
                </span>
              )}
            </div>
          </section>

          <section className="surface-sheet" id="ai-work-rules-card" style={{ display: 'flex', flexDirection: 'column', gap: 11 }}>
            <h2 className="section-heading" style={{ marginBottom: 0 }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Sparkles size={15} />
                {lang === 'de' ? 'KI-Arbeitsregeln & Präferenzen' : 'AI Work Rules & Preferences'}
              </span>
              <span className="mono-ts">
                {learnedPreferences.filter((p) => p.is_active).length} aktiv
              </span>
            </h2>
            <p style={{ margin: 0, fontSize: 12.2, color: 'var(--text-secondary)', lineHeight: 1.5 }}>
              {lang === 'de'
                ? 'Aktive Regeln werden automatisch an Meeting-Zusammenfassungen, KI-Chat und MCP-Agenten mitgegeben. Deaktivierte Regeln bleiben gespeichert, werden aber ignoriert.'
                : 'Active rules are injected automatically into meeting summaries, AI chat, and MCP agents. Inactive rules are kept without taking effect.'}
            </p>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }} id="ai-work-rules-list">
              {learnedPreferences.length === 0 ? (
                <div
                  className="transcript-row"
                  style={{ fontSize: 12.4, color: 'var(--text-tertiary)', background: 'var(--bg-surface-subtle)' }}
                >
                  {lang === 'de'
                    ? 'Noch keine eigenen Regeln angelegt — z. B. „Risiken immer zuerst nennen“ oder „Englische Fachbegriffe nicht übersetzen“.'
                    : 'No custom rules yet — e.g. "Always highlight risks first" or "Keep technical terms in English".'}
                </div>
              ) : (
                learnedPreferences.map((pref) => (
                  <div
                    key={pref.id}
                    className="transcript-row"
                    style={{ opacity: pref.is_active ? 1 : 0.52, gap: 6 }}
                  >
                    <div className="transcript-meta">
                      <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                        <span className="pill pill-neutral">{pref.category}</span>
                        {pref.source_ref && (
                          <span className="mono-ts">{pref.source_ref}</span>
                        )}
                      </div>
                      <div style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
                        <label
                          style={{
                            display: 'inline-flex',
                            alignItems: 'center',
                            gap: 5,
                            fontSize: 11.5,
                            color: 'var(--text-secondary)',
                            cursor: 'pointer',
                          }}
                        >
                          <input
                            type="checkbox"
                            checked={pref.is_active}
                            onChange={(e) => onToggleLearnedPref(pref.id, e.target.checked)}
                          />
                          {pref.is_active ? (lang === 'de' ? 'Aktiv' : 'Active') : (lang === 'de' ? 'Aus' : 'Off')}
                        </label>
                        <button
                          type="button"
                          className="mini-btn"
                          title={lang === 'de' ? 'Regel löschen' : 'Delete rule'}
                          onClick={() => onDeleteLearnedPref(pref.id)}
                        >
                          <Trash2 size={11} />
                        </button>
                      </div>
                    </div>
                    <div style={{ fontSize: 13 }}>{pref.fact_text}</div>
                  </div>
                ))
              )}
            </div>

            <form
              id="add-ai-rule-form"
              onSubmit={async (e) => {
                e.preventDefault();
                if (!newPrefText.trim()) return;
                await onAddLearnedPref(newPrefCategory, newPrefText.trim());
                setNewPrefText('');
              }}
              style={{ display: 'flex', gap: 7, flexWrap: 'wrap', marginTop: 2 }}
            >
              <select
                id="new-rule-category-select"
                className="select-field"
                style={{ width: 145 }}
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
                style={{ flex: 1, minWidth: 190 }}
                value={newPrefText}
                onChange={(e) => setNewPrefText(e.target.value)}
                placeholder={
                  lang === 'de'
                    ? 'Neue KI-Regel (z. B. Action Items immer mit Frist)…'
                    : 'New AI rule (e.g. Always include due dates)…'
                }
              />
              <button
                type="submit"
                id="add-rule-submit-btn"
                className="btn"
                disabled={!newPrefText.trim()}
              >
                <Plus size={13} />
                {lang === 'de' ? 'Hinzufügen' : 'Add'}
              </button>
            </form>
          </section>
        </div>
      </div>

      {/* Custom Vocabulary Glossary */}
      <section className="surface-sheet">
        <h2 className="section-heading">
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
            <BookOpen size={15} />
            {lang === 'de' ? 'Fachglossar (STT & Kontext)' : 'Custom Vocabulary (STT & Context)'}
          </span>
          <span className="mono-ts">{vocabulary.length} Einträge</span>
        </h2>

        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fill, minmax(260px, 1fr))',
            gap: 8,
            marginBottom: 14,
          }}
        >
          {vocabulary.map((v) => (
            <div
              key={v.id}
              className="transcript-row"
              style={{ flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center' }}
            >
              <div>
                <strong>{v.term}</strong>
                {v.phonetic_hint && <span className="mono-ts"> · „{v.phonetic_hint}“</span>}
                {v.project_tag && (
                  <span className="pill pill-neutral" style={{ marginLeft: 8 }}>
                    {v.project_tag}
                  </span>
                )}
              </div>
              <button type="button" className="mini-btn" onClick={() => onDeleteVocabulary(v.id)}>
                <Trash2 size={12} />
              </button>
            </div>
          ))}
        </div>

        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (!vocTerm.trim()) return;
            await onAddVocabulary(vocTerm, vocHint, 'Produkt / Fachbegriff', vocProj);
            setVocTerm('');
            setVocHint('');
          }}
          style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}
        >
          <input
            className="input-field"
            style={{ flex: 1, minWidth: 160 }}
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
            style={{ width: 130 }}
            value={vocProj}
            onChange={(e) => setVocProj(e.target.value)}
            placeholder={lang === 'de' ? 'Projekt' : 'Project'}
          />
          <button type="submit" className="btn">
            <Plus size={14} />
            {lang === 'de' ? 'Hinzufügen' : 'Add'}
          </button>
        </form>
      </section>
    </div>
  );
};
