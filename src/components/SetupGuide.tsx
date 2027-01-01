import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Compass,
  ExternalLink,
  FileText,
  Keyboard,
  KeyRound,
  Mic,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Upload,
  UserCheck,
  X,
} from 'lucide-react';
import type { BootstrapPayload, Language, UsageStatsInfo } from '../types';
import { UsageStatsToggle } from './UsageStatsNotice';
import type { SettingsTab } from '../views/SettingsView';

export type GuideNavKey =
  | 'today'
  | 'tasks'
  | 'meetings'
  | 'context'
  | 'people'
  | 'recipes'
  | 'personalization'
  | 'settings';

export type SetupStepId =
  | 'welcome'
  | 'permissions'
  | 'ai'
  | 'stt'
  | 'voice_typing'
  | 'profile'
  | 'meetings';

export interface SetupReadinessSummary {
  permissionsDone: boolean;
  missingPermissions: Array<'microphone' | 'screen' | 'accessibility' | 'calendar'>;
  aiDone: boolean;
  sttDone: boolean;
  voiceTypingDone: boolean;
  profileDone: boolean;
  meetingsReady: boolean;
  completedCoreCount: number;
  totalCoreCount: number;
  openCoreCount: number;
}

export const SETUP_GUIDE_DISMISSED_KEY = 'backtext-setup-guide-v1-dismissed';

export function computeSetupReadiness(data: BootstrapPayload): SetupReadinessSummary {
  const perms = data.permissions;
  const missingPermissions: Array<'microphone' | 'screen' | 'accessibility' | 'calendar'> = [];
  if (!perms.microphone_granted) missingPermissions.push('microphone');
  if (!perms.screen_capture_granted) missingPermissions.push('screen');
  if (!perms.accessibility_granted) missingPermissions.push('accessibility');
  if (!perms.calendar_granted) missingPermissions.push('calendar');

  // Core macOS permissions required for recordings + Voice Typing (calendar is optional)
  const permissionsDone =
    perms.microphone_granted && perms.screen_capture_granted && perms.accessibility_granted;

  const ai = data.ai_settings;
  const hasAnyLlmKey = Boolean(
    ai.openrouter_api_key_set ||
      ai.anthropic_api_key_set ||
      ai.openai_api_key_set ||
      ai.gemini_api_key_set ||
      ai.primalabs_api_key_set,
  );
  const hasCliSubscription = Boolean(
    data.telemetry.claude_cli_detected ||
      data.telemetry.codex_cli_detected ||
      data.telemetry.antigravity_cli_detected,
  );
  const hasOllama = data.ollama_models.length > 0;
  const aiDone = hasAnyLlmKey || hasCliSubscription || hasOllama;

  const hasLocalSttModel = (data.nemotron_models ?? []).some((m) => m.installed);
  const hasCloudSttKey = Boolean(
    ai.deepgram_api_key_set ||
      ai.groq_api_key_set ||
      ai.openai_api_key_set ||
      ai.openrouter_api_key_set,
  );
  const sttDone = hasLocalSttModel || hasCloudSttKey;

  const voiceTypingDone =
    ai.voice_typing_enabled &&
    (data.dictations.length > 0 || (perms.microphone_granted && perms.accessibility_granted));

  const profileDone = Boolean(data.profile.has_self_voiceprint);

  const nonDemoMeetings = data.meetings.filter(
    (m) => !['mtg_arch_sync', 'mtg_design_review', 'mtg_upcoming_board'].includes(m.id),
  );
  const meetingsReady = nonDemoMeetings.length > 0 || !data.telemetry.demo_data_present;

  const coreFlags = [permissionsDone, aiDone, sttDone, voiceTypingDone, profileDone];
  const completedCoreCount = coreFlags.filter(Boolean).length;
  const totalCoreCount = coreFlags.length;

  return {
    permissionsDone,
    missingPermissions,
    aiDone,
    sttDone,
    voiceTypingDone,
    profileDone,
    meetingsReady,
    completedCoreCount,
    totalCoreCount,
    openCoreCount: totalCoreCount - completedCoreCount,
  };
}

export type SetupGuideCloseMode = 'later' | 'dismiss' | 'session';

interface SetupGuideStepDef {
  id: SetupStepId;
  nav: GuideNavKey;
  settingsTab?: SettingsTab;
  targetSelectors: string[];
  titleDe: string;
  titleEn: string;
  subtitleDe: string;
  subtitleEn: string;
  bodyDe: string;
  bodyEn: string;
  actionPromptDe: string;
  actionPromptEn: string;
}

const SETUP_STEPS: SetupGuideStepDef[] = [
  {
    id: 'welcome',
    nav: 'today',
    targetSelectors: ['#nav-today'],
    titleDe: 'Willkommen bei backtext',
    titleEn: 'Welcome to backtext',
    subtitleDe: 'Dein lokales Gedächtnis für Meetings, Voice Typing & Kontext',
    subtitleEn: 'Your local memory for meetings, voice typing & context',
    bodyDe:
      'Dieser kurze interaktive Guide führt dich direkt zu den wichtigen Stellen in der App und zeigt dir live, welche Einrichtungsschritte noch offen sind.',
    bodyEn:
      'This interactive guide takes you directly to each key area of the app and shows live which setup steps are still open.',
    actionPromptDe:
      'Wähle einen offenen Schritt aus der Checkliste oder klicke auf „Starten“, um Schritt für Schritt vorzugehen.',
    actionPromptEn:
      'Pick any open step from the checklist or click “Start” to walk through step by step.',
  },
  {
    id: 'permissions',
    nav: 'settings',
    settingsTab: 'system',
    targetSelectors: ['#refresh-permissions-btn'],
    titleDe: 'macOS-Berechtigungen prüfen',
    titleEn: 'Check macOS Permissions',
    subtitleDe: 'Mikrofon, Bildschirmaufnahme & Bedienungshilfen',
    subtitleEn: 'Microphone, Screen Recording & Accessibility',
    bodyDe:
      'Damit backtext bot-frei Meeting-Audio (System + Mikrofon) mitschneiden und Voice Typing automatisch am Cursor einfügen kann, braucht macOS diese Freigaben.',
    bodyEn:
      'To record meetings bot-free (system + microphone) and insert Voice Typing text at your cursor, macOS requires these permissions.',
    actionPromptDe:
      'Klicke unten bei offenen Berechtigungen auf „Freigeben“ und prüfe danach den Status neu.',
    actionPromptEn:
      'Click “Grant” for any pending permission below, then refresh the permission status.',
  },
  {
    id: 'ai',
    nav: 'settings',
    settingsTab: 'ai',
    targetSelectors: ['#add-apikey-input', '#configured-apikeys-list'],
    titleDe: 'KI-Anbieter verbinden',
    titleEn: 'Connect an AI Provider',
    subtitleDe: 'API-Key, lokales Ollama oder bestehendes CLI-Abo',
    subtitleEn: 'API key, local Ollama, or existing CLI subscription',
    bodyDe:
      'Für KI-Meeting-Notizen, Chat über deine Meetings und Rezepte verbindest du einen API-Key (z. B. OpenRouter, Anthropic, OpenAI, Gemini, PrimaLabs) oder nutzt dein lokales Claude/Codex/Antigravity-CLI bzw. Ollama.',
    bodyEn:
      'For AI meeting notes, chat across meetings, and recipes, add an API key (OpenRouter, Anthropic, OpenAI, Gemini, PrimaLabs) or use a local Claude/Codex/Antigravity CLI or Ollama.',
    actionPromptDe:
      'Trage links im markierten Bereich einen API-Key ein — oder wechsle zu „Abo-CLIs“ bzw. „KI-Router“.',
    actionPromptEn:
      'Enter an API key in the highlighted panel — or switch to “Subscription CLIs” or “AI Router”.',
  },
  {
    id: 'stt',
    nav: 'settings',
    settingsTab: 'local',
    targetSelectors: ['#stt-provider-select', '#settings-nemotron-local-card'],
    titleDe: 'Spracherkennung (Speech-to-Text)',
    titleEn: 'Speech-to-Text Engine',
    subtitleDe: '100 % lokal auf dem Mac oder via Cloud-STT',
    subtitleEn: '100% local on your Mac or via Cloud STT',
    bodyDe:
      'backtext transkribiert Meetings und Voice Typing entweder komplett lokal über High-Accuracy Metal (Fluid / Parakeet / Cohere / Nemotron) oder extrem schnell über Cloud-STT (Deepgram, Groq, OpenAI).',
    bodyEn:
      'backtext transcribes meetings and Voice Typing either 100% locally via High-Accuracy Metal (Fluid / Parakeet / Cohere / Nemotron) or via fast Cloud STT (Deepgram, Groq, OpenAI).',
    actionPromptDe:
      'Wähle im markierten Menü deinen STT-Provider und lade bei Bedarf ein lokales High-Accuracy-Modell herunter.',
    actionPromptEn:
      'Select your preferred STT provider in the highlighted selector and download a local High-Accuracy model if desired.',
  },
  {
    id: 'voice_typing',
    nav: 'settings',
    settingsTab: 'shortcuts',
    targetSelectors: ['#voice-typing-trigger-card'],
    titleDe: 'Voice Typing & Shortcuts',
    titleEn: 'Voice Typing & Shortcuts',
    subtitleDe: 'Überall diktieren — ohne deine Zwischenablage zu überschreiben',
    subtitleEn: 'Dictate anywhere — without overwriting your clipboard',
    bodyDe:
      'Halte deinen Voice-Typing-Shortcut gedrückt (Push-to-Talk) oder nutze den Toggle-Modus. backtext transkribiert in Echtzeit, fügt sauber am Cursor ein und stellt deine Zwischenablage exakt wieder her.',
    bodyEn:
      'Hold your Voice Typing shortcut (Push-to-Talk) or use Toggle mode. backtext transcribes rapidly, inserts at your cursor, and preserves your clipboard intact.',
    actionPromptDe:
      'Passe im markierten Bereich deinen Auslöser an (z. B. rechte ⌘-Taste oder Fn) und starte direkt einen kurzen Test.',
    actionPromptEn:
      'Customize your trigger in the highlighted card (e.g. Right ⌘ or Fn) and run a quick live test.',
  },
  {
    id: 'profile',
    nav: 'personalization',
    targetSelectors: ['#voiceprint-calibration-card', '#save-profile-btn'],
    titleDe: 'Profil & Stimmprofil kalibrieren',
    titleEn: 'Profile & Voiceprint Calibration',
    subtitleDe: 'Bessere Sprechererkennung & persönlicher Schreibstil',
    subtitleEn: 'Better speaker attribution & tailored writing style',
    bodyDe:
      'Hinterlege deinen Namen, deine Sprache und dein 5-Sekunden-Stimmprofil. So erkennt backtext dich in Meetings zuverlässig und unterscheidet dich sauber von anderen Sprechern.',
    bodyEn:
      'Set your name, preferred language, and a 5-second self-voiceprint so backtext reliably separates your voice from remote speakers in meetings.',
    actionPromptDe:
      'Klicke in der markierten Karte auf „Stimmprofil aufnehmen“ (5 Sek.) oder speichere dein Profil.',
    actionPromptEn:
      'Click “Enroll Voiceprint” (5s) in the highlighted card or save your profile settings.',
  },
  {
    id: 'meetings',
    nav: 'meetings',
    targetSelectors: ['#start-or-resume-recording-btn', '#meeting-template-select', '#nav-meetings'],
    titleDe: 'Meetings, Vorlagen & Granola-Import',
    titleEn: 'Meetings, Templates & Granola Import',
    subtitleDe: 'Bot-freie Aufnahmen, kompakte & ausführliche Vorlagen',
    subtitleEn: 'Bot-free recordings, compact & detailed templates',
    bodyDe:
      'Hier landen alle Aufnahmen und Kalender-Termine. Wähle zwischen kompakten („Allgemeines Meeting“) und ausführlichen Vorlagen („Ausführliches Meeting“), nutze den Versions-Verlauf oder importiere bestehende Granola-Notizen.',
    bodyEn:
      'All recordings and calendar events live here. Switch between compact (“General Meeting”) and comprehensive (“Detailed Meeting”) templates, inspect version history, or import existing Granola notes.',
    actionPromptDe:
      'Starte dein erstes Meeting oder importiere direkt deinen Granola-Export.',
    actionPromptEn:
      'Start your first meeting or import your existing Granola export right away.',
  },
];

interface SetupGuideProps {
  lang: Language;
  open: boolean;
  data: BootstrapPayload;
  voiceTypingActive: boolean;
  usageStats?: UsageStatsInfo | null;
  onSetUsageStatsEnabled?: (enabled: boolean) => void;
  onClose: (mode: SetupGuideCloseMode) => void;
  onNavigate: (nav: GuideNavKey, settingsTab?: SettingsTab, settingSelector?: string) => void;
  onRequestPermission: (kind: string) => Promise<void>;
  onRefreshPermissions: () => Promise<void>;
  onToggleVoiceTyping: () => Promise<void>;
  onOpenGranolaImport: () => void;
  onStartAdhocMeeting: () => Promise<void>;
}

export const SetupGuide: React.FC<SetupGuideProps> = ({
  lang,
  open,
  data,
  voiceTypingActive,
  usageStats,
  onSetUsageStatsEnabled,
  onClose,
  onNavigate,
  onRequestPermission,
  onRefreshPermissions,
  onToggleVoiceTyping,
  onOpenGranolaImport,
  onStartAdhocMeeting,
}) => {
  const [stepIndex, setStepIndex] = useState(0);
  const [minimized, setMinimized] = useState(false);
  const [refreshingPerms, setRefreshingPerms] = useState(false);

  const readiness = useMemo(() => computeSetupReadiness(data), [data]);
  const step = SETUP_STEPS[stepIndex] ?? SETUP_STEPS[0];

  const isStepDone = (id: SetupStepId): boolean => {
    switch (id) {
      case 'welcome':
        return readiness.openCoreCount === 0;
      case 'permissions':
        return readiness.permissionsDone;
      case 'ai':
        return readiness.aiDone;
      case 'stt':
        return readiness.sttDone;
      case 'voice_typing':
        return readiness.voiceTypingDone;
      case 'profile':
        return readiness.profileDone;
      case 'meetings':
        return readiness.meetingsReady;
    }
  };

  const onNavigateRef = useRef(onNavigate);
  useEffect(() => {
    onNavigateRef.current = onNavigate;
  }, [onNavigate]);

  // The welcome step informs about the user count. Moving on from it confirms the notice.
  const usageNoticeSeen = useRef(false);
  const usageNoticeVisible = Boolean(
    open && !minimized && step.id === 'welcome' && usageStats?.available,
  );
  useEffect(() => {
    if (!usageStats || usageStats.notice_shown) return;
    if (usageNoticeVisible) {
      usageNoticeSeen.current = true;
    } else if (usageNoticeSeen.current) {
      usageNoticeSeen.current = false;
      onSetUsageStatsEnabled?.(usageStats.enabled);
    }
  }, [usageNoticeVisible, usageStats, onSetUsageStatsEnabled]);

  // Navigate the app whenever the guide opens or step changes
  useEffect(() => {
    if (!open) return;
    onNavigateRef.current(step.nav, step.settingsTab);
  }, [open, stepIndex, step.nav, step.settingsTab]);

  // Apply non-blocking spotlight highlight ring + smooth scroll to target control
  useEffect(() => {
    if (!open || minimized) return;
    let highlightedEl: HTMLElement | null = null;

    const applyHighlight = () => {
      if (highlightedEl) {
        highlightedEl.classList.remove('setup-guide-spotlight-target');
        highlightedEl = null;
      }
      for (const selector of step.targetSelectors) {
        const el = document.querySelector<HTMLElement>(selector);
        if (el) {
          highlightedEl = el;
          el.classList.add('setup-guide-spotlight-target');
          if (typeof el.scrollIntoView === 'function') {
            el.scrollIntoView({ behavior: 'smooth', block: 'center' });
          }
          break;
        }
      }
    };

    const t1 = window.setTimeout(applyHighlight, 90);
    const t2 = window.setTimeout(applyHighlight, 280);

    return () => {
      window.clearTimeout(t1);
      window.clearTimeout(t2);
      if (highlightedEl) {
        highlightedEl.classList.remove('setup-guide-spotlight-target');
      }
    };
  }, [open, minimized, stepIndex, step]);

  const onRefreshPermissionsRef = useRef(onRefreshPermissions);
  useEffect(() => {
    onRefreshPermissionsRef.current = onRefreshPermissions;
  }, [onRefreshPermissions]);

  useEffect(() => {
    if (!open || step.id !== 'permissions' || data.permissions.accessibility_granted) {
      return;
    }
    const platform = data.permissions.platform.toLowerCase();
    if (!platform.includes('mac') && !platform.includes('darwin')) {
      return;
    }
    const timer = window.setInterval(() => {
      void onRefreshPermissionsRef.current();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [open, step.id, data.permissions.accessibility_granted, data.permissions.platform]);

  if (!open) return null;

  const firstOpenStepIdx = SETUP_STEPS.findIndex(
    (s, idx) => idx > 0 && idx < SETUP_STEPS.length - 1 && !isStepDone(s.id),
  );

  const stepIcon = (id: SetupStepId) => {
    switch (id) {
      case 'welcome':
        return <Compass size={15} />;
      case 'permissions':
        return <ShieldCheck size={15} />;
      case 'ai':
        return <KeyRound size={15} />;
      case 'stt':
        return <Mic size={15} />;
      case 'voice_typing':
        return <Keyboard size={15} />;
      case 'profile':
        return <UserCheck size={15} />;
      case 'meetings':
        return <FileText size={15} />;
    }
  };

  if (minimized) {
    return (
      <div className="setup-guide-pill" id="setup-guide-minimized-pill">
        <button
          type="button"
          className="setup-guide-pill-main"
          onClick={() => setMinimized(false)}
        >
          <Compass size={14} style={{ color: 'var(--accent-sage)' }} />
          <span>
            {lang === 'de' ? 'Setup-Guide' : 'Setup Guide'} · {stepIndex + 1}/{SETUP_STEPS.length}
          </span>
          {readiness.openCoreCount > 0 ? (
            <span className="pill pill-ochre" style={{ fontSize: 10.5, padding: '1px 6px' }}>
              {readiness.openCoreCount} {lang === 'de' ? 'offen' : 'open'}
            </span>
          ) : (
            <span className="pill pill-sage" style={{ fontSize: 10.5, padding: '1px 6px' }}>
              {lang === 'de' ? 'Bereit' : 'Ready'}
            </span>
          )}
          <ChevronUp size={13} />
        </button>
        <button
          type="button"
          className="icon-ghost-btn"
          style={{ opacity: 1 }}
          onClick={() => onClose('session')}
          aria-label={lang === 'de' ? 'Setup-Guide schließen' : 'Close setup guide'}
        >
          <X size={13} />
        </button>
      </div>
    );
  }

  const currentDone = isStepDone(step.id);

  return (
    <aside
      className="setup-guide-card"
      id="interactive-setup-guide"
      role="region"
      aria-label={lang === 'de' ? 'Interaktiver Setup-Guide' : 'Interactive Setup Guide'}
    >
      {/* Header */}
      <div className="setup-guide-header">
        <div style={{ display: 'flex', alignItems: 'center', gap: 9, minWidth: 0 }}>
          <span className="setup-guide-icon-badge">{stepIcon(step.id)}</span>
          <div style={{ minWidth: 0 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <span className="setup-guide-kicker">
                {lang === 'de'
                  ? `Setup-Guide · Schritt ${stepIndex + 1} von ${SETUP_STEPS.length}`
                  : `Setup Guide · Step ${stepIndex + 1} of ${SETUP_STEPS.length}`}
              </span>
              {step.id !== 'welcome' && (
                <span
                  className={`pill ${currentDone ? 'pill-sage' : 'pill-ochre'}`}
                  style={{ fontSize: 10, padding: '1px 6px' }}
                >
                  {currentDone
                    ? lang === 'de'
                      ? 'Erledigt'
                      : 'Done'
                    : lang === 'de'
                      ? 'Offen'
                      : 'Action'}
                </span>
              )}
            </div>
            <h3 className="setup-guide-title">
              {lang === 'de' ? step.titleDe : step.titleEn}
            </h3>
          </div>
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 2, flexShrink: 0 }}>
          <button
            type="button"
            className="icon-ghost-btn"
            style={{ opacity: 1 }}
            title={lang === 'de' ? 'Minimieren' : 'Minimize'}
            onClick={() => setMinimized(true)}
          >
            <ChevronDown size={15} />
          </button>
          <button
            type="button"
            id="setup-guide-close-btn"
            className="icon-ghost-btn"
            style={{ opacity: 1 }}
            title={lang === 'de' ? 'Schließen' : 'Close'}
            onClick={() => onClose('session')}
          >
            <X size={15} />
          </button>
        </div>
      </div>

      {/* Clickable Step Progress Bar */}
      <div className="setup-guide-step-dots" role="tablist" aria-label="Setup-Schritte">
        {SETUP_STEPS.map((s, idx) => {
          const done = idx > 0 && isStepDone(s.id);
          const active = idx === stepIndex;
          return (
            <button
              key={s.id}
              type="button"
              role="tab"
              aria-selected={active}
              className={`setup-guide-dot ${active ? 'active' : ''} ${done ? 'done' : ''}`}
              title={lang === 'de' ? s.titleDe : s.titleEn}
              onClick={() => setStepIndex(idx)}
            />
          );
        })}
      </div>

      {/* Body */}
      <div className="setup-guide-body">
        <p className="setup-guide-subtitle">
          {lang === 'de' ? step.subtitleDe : step.subtitleEn}
        </p>
        <p className="setup-guide-desc">
          {lang === 'de' ? step.bodyDe : step.bodyEn}
        </p>

        {/* Step-Specific Live Status & Direct Action Controls */}
        {step.id === 'welcome' && (
          <div className="setup-guide-checklist">
            {(
              [
                {
                  idx: 1,
                  label: lang === 'de' ? 'macOS-Berechtigungen' : 'macOS Permissions',
                  done: readiness.permissionsDone,
                  meta: readiness.permissionsDone
                    ? lang === 'de'
                      ? 'Erteilt'
                      : 'Granted'
                    : `${readiness.missingPermissions.filter((p) => p !== 'calendar').length} ${lang === 'de' ? 'offen' : 'open'}`,
                },
                {
                  idx: 2,
                  label: lang === 'de' ? 'KI-Modell / API-Key' : 'AI Model / API Key',
                  done: readiness.aiDone,
                  meta: readiness.aiDone
                    ? lang === 'de'
                      ? 'Verbunden'
                      : 'Connected'
                    : lang === 'de'
                      ? 'Einrichten'
                      : 'Configure',
                },
                {
                  idx: 3,
                  label: lang === 'de' ? 'Speech-to-Text (STT)' : 'Speech-to-Text (STT)',
                  done: readiness.sttDone,
                  meta: readiness.sttDone
                    ? lang === 'de'
                      ? 'Bereit'
                      : 'Ready'
                    : lang === 'de'
                      ? 'Modell wählen'
                      : 'Pick model',
                },
                {
                  idx: 4,
                  label: lang === 'de' ? 'Voice Typing & Shortcuts' : 'Voice Typing & Shortcuts',
                  done: readiness.voiceTypingDone,
                  meta: data.telemetry.voice_typing_shortcut || 'Right ⌘',
                },
                {
                  idx: 5,
                  label: lang === 'de' ? 'Stimmprofil (5 Sek.)' : 'Self Voiceprint (5s)',
                  done: readiness.profileDone,
                  meta: readiness.profileDone
                    ? lang === 'de'
                      ? 'Kalibriert'
                      : 'Enrolled'
                    : lang === 'de'
                      ? 'Empfohlen'
                      : 'Recommended',
                },
              ] as const
            ).map((item) => (
              <button
                key={item.idx}
                type="button"
                className="setup-guide-check-row"
                onClick={() => setStepIndex(item.idx)}
              >
                <span className={`setup-guide-check-circle ${item.done ? 'done' : ''}`}>
                  {item.done ? <Check size={11} /> : item.idx}
                </span>
                <span className="setup-guide-check-label">{item.label}</span>
                <span className={`pill ${item.done ? 'pill-sage' : 'pill-neutral'}`} style={{ fontSize: 10.5, padding: '1px 7px' }}>
                  {item.meta}
                </span>
              </button>
            ))}
          </div>
        )}

        {usageNoticeVisible && usageStats && (
          <UsageStatsToggle
            id="setup-usage-stats-toggle"
            lang={lang}
            stats={usageStats}
            onChange={(enabled) => onSetUsageStatsEnabled?.(enabled)}
          />
        )}

        {step.id === 'permissions' && (
          <div className="setup-guide-checklist">
            {(
              [
                ['microphone', lang === 'de' ? 'Mikrofon' : 'Microphone', data.permissions.microphone_granted],
                ['screen', lang === 'de' ? 'Bildschirmaufnahme (System-Audio)' : 'Screen Recording (System Audio)', data.permissions.screen_capture_granted],
                ['accessibility', lang === 'de' ? 'Bedienungshilfen (Shortcuts & Einfügen)' : 'Accessibility (Shortcuts & Paste)', data.permissions.accessibility_granted],
                ['calendar', lang === 'de' ? 'Kalender (optional)' : 'Calendar (optional)', data.permissions.calendar_granted],
              ] as const
            ).map(([kind, label, ok]) => (
              <div key={kind} className="setup-guide-perm-row">
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, minWidth: 0 }}>
                  {ok ? (
                    <CheckCircle2 size={13} style={{ color: 'var(--accent-sage)', flexShrink: 0 }} />
                  ) : (
                    <span className="setup-guide-perm-dot" />
                  )}
                  <span style={{ fontSize: 12, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                    {label}
                  </span>
                </span>
                {ok ? (
                  <span className="pill pill-sage" style={{ fontSize: 10.2, padding: '1px 6px' }}>
                    {lang === 'de' ? 'OK' : 'OK'}
                  </span>
                ) : (
                  <button
                    type="button"
                    className="mini-btn active-choice"
                    onClick={() => void onRequestPermission(kind)}
                  >
                    {lang === 'de' ? 'Freigeben' : 'Grant'}
                  </button>
                )}
              </div>
            ))}
            {!data.permissions.accessibility_granted &&
              (data.permissions.platform.toLowerCase().includes('mac') ||
                data.permissions.platform.toLowerCase().includes('darwin')) && (
                <div
                  style={{
                    marginTop: 8,
                    padding: '8px 10px',
                    borderRadius: 7,
                    border: '1px solid var(--border-subtle)',
                    background: 'var(--bg-surface-subtle)',
                    fontSize: 11.5,
                    lineHeight: 1.4,
                    color: 'var(--text-secondary)',
                  }}
                >
                  <strong style={{ color: 'var(--text-primary)' }}>
                    {lang === 'de' ? 'macOS Beta / 27.3:' : 'macOS Beta / 27.3:'}
                  </strong>{' '}
                  {lang === 'de'
                    ? 'Unter „Gerätesteuerung & Datenzugriff“ / „System- & App-Schutz aufheben“ bzw. „Bedienungshilfen“ Backtext aktivieren. Falls macOS Beta den Schalter cached, kurz aus-/einschalten oder App neu starten.'
                    : 'Enable Backtext under Device Control & Data Access / System & App Protection Override or Accessibility. If cached by macOS Beta, toggle it off & on or restart.'}
                </div>
              )}
            <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 2 }}>
              <button
                type="button"
                className="mini-btn"
                disabled={refreshingPerms}
                onClick={async () => {
                  setRefreshingPerms(true);
                  try {
                    await onRefreshPermissions();
                  } finally {
                    setRefreshingPerms(false);
                  }
                }}
              >
                <RefreshCw size={11} className={refreshingPerms ? 'spin-icon' : ''} />
                {lang === 'de' ? 'Status neu prüfen' : 'Recheck status'}
              </button>
            </div>
          </div>
        )}

        {step.id === 'ai' && (
          <div className="setup-guide-quick-actions">
            <button
              type="button"
              className="mini-btn active-choice"
              onClick={() => onNavigate('settings', 'ai', '#configured-apikeys-list')}
            >
              <KeyRound size={11} />
              {lang === 'de' ? 'API-Key hinzufügen' : 'Add API Key'}
            </button>
            <button
              type="button"
              className="mini-btn"
              onClick={() => onNavigate('settings', 'ai', '#subscription-cli-card')}
            >
              <Sparkles size={11} />
              {lang === 'de' ? 'Abo-CLIs (Claude / Codex)' : 'Subscription CLIs'}
            </button>
            <button
              type="button"
              className="mini-btn"
              onClick={() => onNavigate('settings', 'ai', '#llm-provider-select')}
            >
              {lang === 'de' ? 'KI-Router / Ollama' : 'AI Router / Ollama'}
            </button>
          </div>
        )}

        {step.id === 'stt' && (
          <div className="setup-guide-quick-actions">
            <button
              type="button"
              className="mini-btn active-choice"
              onClick={() => onNavigate('settings', 'local')}
            >
              <Mic size={11} />
              {lang === 'de' ? 'High-Accuracy (Metal)' : 'High-Accuracy (Metal)'}
            </button>
            <button
              type="button"
              className="mini-btn"
              onClick={() => onNavigate('settings', 'ai', '#configured-apikeys-list')}
            >
              {lang === 'de' ? 'Cloud-STT Key' : 'Cloud STT Key'}
            </button>
          </div>
        )}

        {step.id === 'voice_typing' && (
          <div className="setup-guide-quick-actions">
            <button
              type="button"
              id="setup-guide-test-voice-typing-btn"
              className="btn btn-primary"
              style={{ fontSize: 12, padding: '6px 11px' }}
              onClick={() => void onToggleVoiceTyping()}
            >
              <Mic size={13} />
              {voiceTypingActive
                ? lang === 'de'
                  ? 'Aufnahme stoppen & testen'
                  : 'Stop & transcribe'
                : lang === 'de'
                  ? 'Voice Typing jetzt testen'
                  : 'Test Voice Typing now'}
            </button>
            <button
              type="button"
              className="mini-btn"
              onClick={() => onNavigate('settings', 'shortcuts', '#voice-typing-settings-card')}
            >
              {lang === 'de' ? 'KI-Nachbearbeitung' : 'AI Polish'}
            </button>
          </div>
        )}

        {step.id === 'profile' && (
          <div className="setup-guide-quick-actions">
            <button
              type="button"
              className="mini-btn active-choice"
              onClick={() => {
                onNavigate('personalization');
                window.setTimeout(() => {
                  document
                    .getElementById('voiceprint-calibration-card')
                    ?.scrollIntoView({ behavior: 'smooth', block: 'center' });
                }, 120);
              }}
            >
              <UserCheck size={11} />
              {lang === 'de' ? 'Zum Stimmprofil springen' : 'Jump to Voiceprint'}
            </button>
            <button
              type="button"
              className="mini-btn"
              onClick={() => {
                onNavigate('personalization');
                window.setTimeout(() => {
                  document.getElementById('pers-tab-rules')?.click();
                }, 120);
              }}
            >
              {lang === 'de' ? 'KI-Regeln ansehen' : 'View AI Rules'}
            </button>
          </div>
        )}

        {step.id === 'meetings' && (
          <div className="setup-guide-quick-actions">
            <button
              type="button"
              id="setup-guide-open-granola-btn"
              className="btn"
              style={{ fontSize: 12, padding: '6px 10px' }}
              onClick={() => onOpenGranolaImport()}
            >
              <Upload size={13} />
              {lang === 'de' ? 'Granola importieren' : 'Import from Granola'}
            </button>
            <button
              type="button"
              id="setup-guide-start-meeting-btn"
              className="btn btn-primary"
              style={{ fontSize: 12, padding: '6px 10px' }}
              onClick={() => {
                void onStartAdhocMeeting();
                onClose('dismiss');
              }}
            >
              <ExternalLink size={13} />
              {lang === 'de' ? 'Neues Meeting starten' : 'Start New Meeting'}
            </button>
          </div>
        )}

        {/* Action Prompt Callout */}
        <div className="setup-guide-action-callout">
          <strong>{lang === 'de' ? 'Nächster Schritt:' : 'Try this:'}</strong>{' '}
          {lang === 'de' ? step.actionPromptDe : step.actionPromptEn}
        </div>
      </div>

      {/* Footer Navigation */}
      <div className="setup-guide-footer">
        <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
          <button
            type="button"
            id="setup-guide-later-btn"
            className="mini-btn"
            title={
              lang === 'de'
                ? 'Jetzt schließen — öffnet sich beim nächsten App-Start erneut'
                : 'Close for now — re-opens on next app launch'
            }
            onClick={() => onClose('later')}
          >
            {lang === 'de' ? 'Später' : 'Later'}
          </button>
          <button
            type="button"
            id="setup-guide-dismiss-btn"
            className="mini-btn"
            style={{ opacity: 0.72 }}
            title={
              lang === 'de'
                ? 'Nicht mehr automatisch anzeigen (jederzeit unter Einstellungen → System erreichbar)'
                : 'Do not show automatically again (always available under Settings → System)'
            }
            onClick={() => onClose('dismiss')}
          >
            {lang === 'de' ? 'Nicht mehr zeigen' : "Don't show again"}
          </button>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          {stepIndex > 0 && (
            <button
              type="button"
              id="setup-guide-prev-btn"
              className="btn"
              style={{ fontSize: 12, padding: '6px 10px' }}
              onClick={() => setStepIndex((i) => Math.max(0, i - 1))}
            >
              <ArrowLeft size={13} />
              {lang === 'de' ? 'Zurück' : 'Back'}
            </button>
          )}

          {stepIndex === 0 && firstOpenStepIdx > 0 ? (
            <button
              type="button"
              id="setup-guide-next-btn"
              className="btn btn-primary"
              style={{ fontSize: 12, padding: '6px 12px' }}
              onClick={() => setStepIndex(firstOpenStepIdx)}
            >
              {lang === 'de' ? 'Einrichtung starten' : 'Start Setup'}
              <ArrowRight size={13} />
            </button>
          ) : stepIndex < SETUP_STEPS.length - 1 ? (
            <button
              type="button"
              id="setup-guide-next-btn"
              className="btn btn-primary"
              style={{ fontSize: 12, padding: '6px 12px' }}
              onClick={() => setStepIndex((i) => Math.min(SETUP_STEPS.length - 1, i + 1))}
            >
              {lang === 'de' ? 'Weiter' : 'Next'}
              <ArrowRight size={13} />
            </button>
          ) : (
            <button
              type="button"
              id="setup-guide-finish-btn"
              className="btn btn-primary"
              style={{ fontSize: 12, padding: '6px 12px' }}
              onClick={() => onClose('dismiss')}
            >
              <Check size={13} />
              {lang === 'de' ? 'Fertig' : 'Finish'}
            </button>
          )}
        </div>
      </div>
    </aside>
  );
};
