import React, { useEffect, useMemo, useState } from 'react';
import {
  Cpu,
  KeyRound,
  Download,
  Calendar,
  RefreshCw,
  CheckCircle2,
  Sparkles,
  Trash2,
  Plus,
  Command,
  ShieldCheck,
  Mic,
  Square,
  Pencil,
  ChevronDown,
  ChevronRight,
  SlidersHorizontal,
  Terminal,
  Bell,
  Upload,
} from 'lucide-react';
import type {
  AiProviderSettings,
  CalendarFeedConfig,
  DaemonTelemetry,
  DictationEntry,
  Language,
  McpAuditEntry,
  McpClientConfigSnippets,
  McpGovernancePolicy,
  NeuralVoiceprintModelStatus,
  PermissionStatus,
  PrivacyShieldState,
  ProviderTestResult,
  UpdateCheckResult,
  UpdateInstallProgressPayload,
  UserProfile,
  WhisperModelInfo,
} from '../types';
import { McpAndPrivacyView } from './McpAndPrivacyView';
import { PrivacyShieldView } from './PrivacyShieldView';
import { ModelCombobox } from '../components/ModelCombobox';
import { FormattedMarkdown } from '../components/FormattedMarkdown';

export type SettingsTab = 'ai' | 'local' | 'shortcuts' | 'meetings' | 'privacy' | 'mcp' | 'system';

interface SettingsViewProps {
  lang: Language;
  initialTab?: SettingsTab;
  profile: UserProfile;
  permissions: PermissionStatus;
  telemetry: DaemonTelemetry;
  aiSettings: AiProviderSettings;
  whisperModels: WhisperModelInfo[];
  nemotronModels: WhisperModelInfo[];
  ollamaModels: string[];
  calendarFeeds: CalendarFeedConfig[];
  dictations: DictationEntry[];
  voiceTypingActive: boolean;
  updateInfo: UpdateCheckResult | null;
  updateProgress: UpdateInstallProgressPayload | null;
  mcpPolicy: McpGovernancePolicy;
  mcpSnippets: McpClientConfigSnippets;
  mcpAuditLogs: McpAuditEntry[];
  privacyShield: PrivacyShieldState;
  onSaveProfile: (profile: UserProfile) => Promise<void>;
  onSaveAiSettings: (settings: AiProviderSettings) => Promise<void>;
  onSetApiKey: (provider: string, apiKey: string) => Promise<void>;
  onDeleteApiKey: (provider: string) => Promise<void>;
  onTestProvider: (provider: string) => Promise<ProviderTestResult>;
  onFetchProviderModels: (provider: string) => Promise<string[]>;
  onDownloadWhisperModel: (modelId: string) => Promise<void>;
  onDownloadNemotronModel: (modelId: string) => Promise<void>;
  onDownloadNeuralVoiceprintModels: () => Promise<NeuralVoiceprintModelStatus>;
  onSetGlobalShortcut: (shortcut: string) => Promise<string>;
  onSetVoiceTypingShortcut: (shortcut: string) => Promise<string>;
  onToggleVoiceTyping: () => Promise<void>;
  onAddCalendarFeed: (name: string, icsUrl: string) => Promise<void>;
  onDeleteCalendarFeed: (id: string) => Promise<void>;
  onSyncCalendars: () => Promise<void>;
  onOpenGranolaImport: () => void;
  onToggleAutostart: (enabled: boolean) => Promise<void>;
  onCheckUpdates: () => Promise<UpdateCheckResult>;
  onInstallUpdate: (downloadUrl: string, assetName?: string | null) => Promise<void>;
  onSetupPersistentSigning: () => Promise<{ ok: boolean; ready: boolean; message: string }>;
  onRequestPermission: (kind: string) => Promise<void>;
  onRefreshPermissions: () => Promise<void>;
  onClearDemoData: () => Promise<void>;
  onSaveMcpPolicy: (policy: McpGovernancePolicy) => Promise<void>;
  onUpdatePrivacyShieldSettings: (patch: {
    captureMode?: 'all_except_excluded' | 'only_included';
    scrubSecretsEnabled?: boolean;
  }) => Promise<void>;
  onTogglePrivacyApp: (name: string, bundleId: string, included: boolean) => Promise<void>;
  onTogglePrivacyWebsite: (domain: string, included: boolean) => Promise<void>;
  onAddPrivacyApp: (name: string, bundleId: string, included: boolean) => Promise<void>;
  onAddPrivacyWebsite: (domain: string, included: boolean) => Promise<void>;
  onRemovePrivacyCustomItem: (
    kind: 'app' | 'website',
    ruleId: string | null,
    identifier: string,
  ) => Promise<void>;
  onTogglePrivacyRule: (id: string, isEnabled: boolean) => Promise<void>;
  onAddPrivacyRule: (kind: string, pattern: string, description: string) => Promise<void>;
  onDeletePrivacyRule: (id: string) => Promise<void>;
}

const KEY_PROVIDERS = [
  {
    id: 'openrouter',
    label: 'OpenRouter (Multi-Model)',
    field: 'openrouter_api_key_set',
    placeholder: 'sk-or-v1-…',
  },
  {
    id: 'primalabs',
    label: 'PrimaLabs (Zero Data Retention)',
    field: 'primalabs_api_key_set',
    placeholder: 'pl_…',
  },
  {
    id: 'anthropic',
    label: 'Anthropic Claude',
    field: 'anthropic_api_key_set',
    placeholder: 'sk-ant-api03-…',
  },
  {
    id: 'openai',
    label: 'OpenAI (GPT & Whisper)',
    field: 'openai_api_key_set',
    placeholder: 'sk-proj-…',
  },
  {
    id: 'gemini',
    label: 'Google Gemini',
    field: 'gemini_api_key_set',
    placeholder: 'AIza…',
  },
  {
    id: 'deepgram',
    label: 'Deepgram Nova-3 (STT)',
    field: 'deepgram_api_key_set',
    placeholder: 'dg_…',
  },
  {
    id: 'groq',
    label: 'Groq Whisper (STT)',
    field: 'groq_api_key_set',
    placeholder: 'gsk_…',
  },
] as const;

const SUBSCRIPTION_CLIS = [
  {
    id: 'claude_cli',
    label: 'Claude Abo',
    cli: 'claude',
    loginCmd: 'claude login',
    defaultModel: 'sonnet',
    telemetryField: 'claude_cli_detected' as const,
  },
  {
    id: 'codex_cli',
    label: 'ChatGPT / Codex Abo',
    cli: 'codex',
    loginCmd: 'codex login',
    defaultModel: 'gpt-5.3-codex',
    telemetryField: 'codex_cli_detected' as const,
  },
  {
    id: 'antigravity_cli',
    label: 'Antigravity Abo',
    cli: 'agy',
    loginCmd: 'agy',
    installHint: 'curl -fsSL https://antigravity.google/cli/install.sh | bash',
    defaultModel: 'default',
    telemetryField: 'antigravity_cli_detected' as const,
  },
] as const;

type KeyProviderId = (typeof KEY_PROVIDERS)[number]['id'];

const PROVIDER_DEFAULT_MODELS: Record<string, string> = {
  hybrid_auto: 'claude-sonnet-4-20250514',
  claude_cli: 'sonnet',
  codex_cli: 'gpt-5.3-codex',
  antigravity_cli: 'default',
  openrouter: 'anthropic/claude-sonnet-4',
  primalabs: 'primalabs-ai/DeepSeek-V4.1-Flash-1017',
  anthropic: 'claude-sonnet-4-20250514',
  openai: 'gpt-4o-mini',
  gemini: 'gemini-2.5-flash',
  local_ollama: 'qwen3:8b',
};

const PROVIDER_PRESET_MODELS: Record<string, string[]> = {
  claude_cli: ['sonnet', 'opus', 'haiku', 'claude-sonnet-4-5', 'claude-opus-4-1'],
  codex_cli: ['gpt-5.3-codex', 'gpt-5.2-codex', 'gpt-5.1-codex-mini', 'gpt-5', 'o4-mini'],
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

const SHORTCUT_PRESETS = [
  { value: 'Alt+Space', label: '⌥ Space (Standard)' },
  { value: 'CommandOrControl+Shift+Space', label: '⌘⇧ Space' },
  { value: 'Alt+Shift+Space', label: '⌥⇧ Space' },
  { value: 'CommandOrControl+Shift+B', label: '⌘⇧ B' },
  { value: 'CommandOrControl+Shift+K', label: '⌘⇧ K' },
  { value: 'Control+Space', label: '⌃ Space' },
] as const;

const VOICE_TYPING_PRESETS = [
  { value: 'Alt+Shift+D', label: '⌥⇧ D (Standard)' },
  { value: 'CommandOrControl+Shift+D', label: '⌘⇧ D' },
  { value: 'Alt+V', label: '⌥ V' },
] as const;

export const SettingsView: React.FC<SettingsViewProps> = ({
  lang,
  initialTab,
  profile,
  permissions,
  telemetry,
  aiSettings,
  whisperModels,
  nemotronModels,
  ollamaModels,
  calendarFeeds,
  dictations,
  voiceTypingActive,
  updateInfo: externalUpdateInfo,
  updateProgress,
  mcpPolicy,
  mcpSnippets,
  mcpAuditLogs,
  privacyShield,
  onSaveProfile,
  onSaveAiSettings,
  onSetApiKey,
  onDeleteApiKey,
  onTestProvider,
  onFetchProviderModels,
  onDownloadWhisperModel,
  onDownloadNemotronModel,
  onDownloadNeuralVoiceprintModels,
  onSetGlobalShortcut,
  onSetVoiceTypingShortcut,
  onToggleVoiceTyping,
  onAddCalendarFeed,
  onDeleteCalendarFeed,
  onSyncCalendars,
  onOpenGranolaImport,
  onToggleAutostart,
  onCheckUpdates,
  onInstallUpdate,
  onSetupPersistentSigning,
  onRequestPermission,
  onRefreshPermissions,
  onClearDemoData,
  onSaveMcpPolicy,
  onUpdatePrivacyShieldSettings,
  onTogglePrivacyApp,
  onTogglePrivacyWebsite,
  onAddPrivacyApp,
  onAddPrivacyWebsite,
  onRemovePrivacyCustomItem,
  onTogglePrivacyRule,
  onAddPrivacyRule,
  onDeletePrivacyRule,
}) => {
  const normalizeAiSettings = (src: AiProviderSettings): AiProviderSettings =>
    src.llm_provider === 'gemini_cli'
      ? {
          ...src,
          llm_provider: 'antigravity_cli',
          llm_model: src.llm_model === 'gemini-2.5-pro' ? 'default' : src.llm_model,
        }
      : src;

  const [activeTab, setActiveTab] = useState<SettingsTab>(initialTab ?? 'ai');
  const [aiForm, setAiForm] = useState<AiProviderSettings>(() => normalizeAiSettings(aiSettings));
  const [aiSaved, setAiSaved] = useState(false);

  const [selectedAddProvider, setSelectedAddProvider] = useState<KeyProviderId>('openrouter');
  const [newApiKeyDraft, setNewApiKeyDraft] = useState('');
  const [editingKeyProvider, setEditingKeyProvider] = useState<string | null>(null);
  const [editKeyDraft, setEditKeyDraft] = useState('');
  const [savingKey, setSavingKey] = useState(false);
  const [testingProvider, setTestingProvider] = useState<string | null>(null);
  const [testResults, setTestResults] = useState<Record<string, ProviderTestResult>>({});

  const [fetchedModels, setFetchedModels] = useState<string[]>([]);
  const [fetchedForProvider, setFetchedForProvider] = useState<string | null>(null);
  const [fetchingModels, setFetchingModels] = useState(false);

  const [downloadingModelId, setDownloadingModelId] = useState<string | null>(null);
  const [downloadingNeuralVp, setDownloadingNeuralVp] = useState(false);
  const [neuralVpFeedback, setNeuralVpFeedback] = useState<{ ok: boolean; msg: string } | null>(
    null,
  );
  const [shortcutDraft, setShortcutDraft] = useState(aiSettings.hover_shortcut || 'Alt+Space');
  const [shortcutFeedback, setShortcutFeedback] = useState<{ ok: boolean; msg: string } | null>(null);
  const [vtShortcutDraft, setVtShortcutDraft] = useState(
    aiSettings.voice_typing_shortcut || 'Alt+Shift+D',
  );
  const [vtFeedback, setVtFeedback] = useState<{ ok: boolean; msg: string } | null>(null);
  const [vtCustomSaved, setVtCustomSaved] = useState(false);
  const [showDictationHistory, setShowDictationHistory] = useState(false);

  const [feedName, setFeedName] = useState('');
  const [feedUrl, setFeedUrl] = useState('');
  const [syncingCal, setSyncingCal] = useState(false);

  const [localUpdateInfo, setLocalUpdateInfo] = useState<UpdateCheckResult | null>(
    externalUpdateInfo,
  );
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [signingBusy, setSigningBusy] = useState(false);
  const [signingFeedback, setSigningFeedback] = useState<{ ok: boolean; msg: string } | null>(null);
  const [refreshingPerms, setRefreshingPerms] = useState(false);

  const updateInfo = localUpdateInfo ?? externalUpdateInfo;

  useEffect(() => {
    if (initialTab) {
      setActiveTab(initialTab);
    }
  }, [initialTab]);

  useEffect(() => {
    if (externalUpdateInfo) {
      setLocalUpdateInfo(externalUpdateInfo);
    }
  }, [externalUpdateInfo]);

  useEffect(() => {
    setAiForm(normalizeAiSettings(aiSettings));
    setShortcutDraft(aiSettings.hover_shortcut || 'Alt+Space');
    setVtShortcutDraft(aiSettings.voice_typing_shortcut || 'Alt+Shift+D');
  }, [aiSettings]);

  const configuredProviders = useMemo(
    () => KEY_PROVIDERS.filter((p) => Boolean(aiForm[p.field])),
    [aiForm],
  );

  const unconfiguredProviders = useMemo(
    () => KEY_PROVIDERS.filter((p) => !aiForm[p.field]),
    [aiForm],
  );

  useEffect(() => {
    if (
      unconfiguredProviders.length > 0 &&
      !unconfiguredProviders.some((p) => p.id === selectedAddProvider)
    ) {
      setSelectedAddProvider(unconfiguredProviders[0].id);
    }
  }, [unconfiguredProviders, selectedAddProvider]);

  const selectedAddMeta =
    unconfiguredProviders.find((p) => p.id === selectedAddProvider) ?? unconfiguredProviders[0];

  const hasKeyForSelectedProvider = useMemo(() => {
    switch (aiForm.llm_provider) {
      case 'openrouter':
      case 'local_ollama':
      case 'claude_cli':
      case 'codex_cli':
      case 'antigravity_cli':
        return true;
      case 'primalabs':
        return Boolean(aiForm.primalabs_api_key_set);
      case 'anthropic':
        return Boolean(aiForm.anthropic_api_key_set);
      case 'openai':
        return Boolean(aiForm.openai_api_key_set);
      case 'gemini':
        return Boolean(aiForm.gemini_api_key_set);
      case 'hybrid_auto':
        return (
          configuredProviders.length > 0 ||
          ollamaModels.length > 0 ||
          Boolean(
            telemetry.claude_cli_detected ||
              telemetry.codex_cli_detected ||
              telemetry.antigravity_cli_detected,
          )
        );
      default:
        return false;
    }
  }, [aiForm, configuredProviders.length, ollamaModels.length, telemetry]);

  useEffect(() => {
    if (activeTab !== 'ai') return;
    if (fetchedForProvider === aiForm.llm_provider) return;
    if (!hasKeyForSelectedProvider) return;
    let cancelled = false;
    setFetchingModels(true);
    onFetchProviderModels(aiForm.llm_provider)
      .then((list) => {
        if (!cancelled) {
          setFetchedModels(list);
          setFetchedForProvider(aiForm.llm_provider);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setFetchedModels([]);
          setFetchedForProvider(aiForm.llm_provider);
        }
      })
      .finally(() => {
        if (!cancelled) setFetchingModels(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeTab, aiForm.llm_provider, fetchedForProvider, hasKeyForSelectedProvider, onFetchProviderModels]);

  const isLiveModelList = fetchedForProvider === aiForm.llm_provider;

  const modelSuggestions = useMemo(() => {
    if (isLiveModelList) {
      return Array.from(new Set(fetchedModels));
    }
    if (aiForm.llm_provider === 'local_ollama') {
      return Array.from(new Set(ollamaModels));
    }
    if (aiForm.llm_provider === 'hybrid_auto') {
      const activePresets = configuredProviders.flatMap((p) => PROVIDER_PRESET_MODELS[p.id] ?? []);
      return Array.from(
        new Set([
          ...activePresets,
          ...ollamaModels,
          ...(aiForm.llm_model ? [aiForm.llm_model] : []),
        ]),
      );
    }
    const providerOnlyPresets =
      aiForm.llm_provider === 'primalabs'
        ? []
        : PROVIDER_PRESET_MODELS[aiForm.llm_provider] ?? [];
    return Array.from(
      new Set([...providerOnlyPresets, ...(aiForm.llm_model ? [aiForm.llm_model] : [])]),
    );
  }, [
    isLiveModelList,
    fetchedModels,
    aiForm.llm_provider,
    aiForm.llm_model,
    ollamaModels,
    configuredProviders,
  ]);

  const handleProviderChange = (nextProvider: string) => {
    const defaultModel = PROVIDER_DEFAULT_MODELS[nextProvider] ?? '';
    setAiForm({
      ...aiForm,
      llm_provider: nextProvider,
      llm_model: nextProvider === 'primalabs' ? '' : defaultModel,
    });
    setFetchedModels([]);
    setFetchedForProvider(null);
  };

  const handleSaveAi = async () => {
    await onSaveAiSettings(aiForm);
    setAiSaved(true);
    setTimeout(() => setAiSaved(false), 1800);
  };

  const handleApplyShortcut = async (nextSpec: string) => {
    setShortcutDraft(nextSpec);
    setShortcutFeedback(null);
    try {
      const display = await onSetGlobalShortcut(nextSpec);
      setShortcutFeedback({
        ok: true,
        msg: lang === 'de' ? `Aktiv: ${display}` : `Active: ${display}`,
      });
    } catch (err) {
      setShortcutFeedback({
        ok: false,
        msg: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleApplyVtShortcut = async (nextSpec: string) => {
    setVtShortcutDraft(nextSpec);
    setVtFeedback(null);
    try {
      const display = await onSetVoiceTypingShortcut(nextSpec);
      setVtFeedback({
        ok: true,
        msg: lang === 'de' ? `Aktiv: ${display}` : `Active: ${display}`,
      });
    } catch (err) {
      setVtFeedback({
        ok: false,
        msg: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleAddApiKey = async (e: React.FormEvent) => {
    e.preventDefault();
    const val = newApiKeyDraft.trim();
    if (!val || !selectedAddMeta) return;
    setSavingKey(true);
    try {
      await onSetApiKey(selectedAddMeta.id, val);
      setNewApiKeyDraft('');
      setFetchedForProvider(null);
    } finally {
      setSavingKey(false);
    }
  };

  return (
    <div className="page-container">
      <header className="page-header">
        <div>
          <h1 className="page-title">{lang === 'de' ? 'Einstellungen' : 'Settings'}</h1>
        </div>

        <div className="tab-strip">
          <button
            type="button"
            id="settings-tab-ai"
            className={`tab-btn ${activeTab === 'ai' ? 'active' : ''}`}
            onClick={() => setActiveTab('ai')}
          >
            {lang === 'de' ? 'KI & Zugänge' : 'AI & Access'}
          </button>
          <button
            type="button"
            id="settings-tab-local"
            className={`tab-btn ${activeTab === 'local' ? 'active' : ''}`}
            onClick={() => setActiveTab('local')}
          >
            {lang === 'de' ? 'Lokale Modelle' : 'Local Models'}
          </button>
          <button
            type="button"
            id="settings-tab-shortcuts"
            className={`tab-btn ${activeTab === 'shortcuts' ? 'active' : ''}`}
            onClick={() => setActiveTab('shortcuts')}
          >
            {lang === 'de' ? 'Voice & Shortcuts' : 'Voice & Shortcuts'}
          </button>
          <button
            type="button"
            id="settings-tab-meetings"
            className={`tab-btn ${activeTab === 'meetings' ? 'active' : ''}`}
            onClick={() => setActiveTab('meetings')}
          >
            {lang === 'de' ? 'Meetings & Kalender' : 'Meetings & Calendar'}
          </button>
          <button
            type="button"
            id="settings-tab-privacy"
            className={`tab-btn ${activeTab === 'privacy' ? 'active' : ''}`}
            onClick={() => setActiveTab('privacy')}
          >
            Privacy Shield
          </button>
          <button
            type="button"
            id="settings-tab-mcp"
            className={`tab-btn ${activeTab === 'mcp' ? 'active' : ''}`}
            onClick={() => setActiveTab('mcp')}
          >
            MCP Server
          </button>
          <button
            type="button"
            id="settings-tab-system"
            className={`tab-btn ${activeTab === 'system' ? 'active' : ''}`}
            onClick={() => setActiveTab('system')}
          >
            {lang === 'de' ? 'System & Updates' : 'System & Updates'}
          </button>
        </div>
      </header>

      {/* TAB 1: AI Router, Subscription CLIs & Clean API Key Vault */}
      {activeTab === 'ai' && (
        <div className="two-col-grid" style={{ alignItems: 'start' }}>
          <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <h2 className="section-heading">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Cpu size={15} />
                {lang === 'de' ? 'KI-Router & Spracherkennung' : 'AI Router & Transcription'}
              </span>
              {aiSaved && <span className="pill pill-sage">Gespeichert</span>}
            </h2>

            <label style={{ fontSize: 12.5, fontWeight: 600 }}>
              LLM-Provider
              <select
                id="llm-provider-select"
                className="select-field"
                style={{ marginTop: 4 }}
                value={aiForm.llm_provider}
                onChange={(e) => handleProviderChange(e.target.value)}
              >
                <option value="hybrid_auto">
                  Automatisch (API-Keys → Abo-CLIs → Ollama)
                </option>
                <optgroup label={lang === 'de' ? 'Abo-Modelle (CLI-Login · kein API-Key)' : 'Subscriptions (CLI Login · No API Key)'}>
                  <option value="claude_cli">Claude Abo (claude CLI · Pro/Max)</option>
                  <option value="codex_cli">ChatGPT / Codex Abo (codex CLI · Plus/Pro)</option>
                  <option value="antigravity_cli">Antigravity Abo (agy CLI)</option>
                </optgroup>
                <optgroup label={lang === 'de' ? 'API-Provider' : 'API Providers'}>
                  <option value="openrouter">OpenRouter</option>
                  <option value="primalabs">PrimaLabs (Zero Data Retention)</option>
                  <option value="anthropic">Anthropic Claude (API)</option>
                  <option value="openai">OpenAI (API)</option>
                  <option value="gemini">Google Gemini (API)</option>
                </optgroup>
                <optgroup label={lang === 'de' ? 'Lokal' : 'Local'}>
                  <option value="local_ollama">Lokal via Ollama</option>
                </optgroup>
              </select>
            </label>

            <div>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 4 }}>
                <label htmlFor="llm-model-input" style={{ fontSize: 12.5, fontWeight: 600 }}>
                  {lang === 'de' ? 'LLM-Modell' : 'LLM Model'}
                </label>
                {fetchingModels ? (
                  <span className="mono-ts">{lang === 'de' ? 'Lädt…' : 'Loading…'}</span>
                ) : isLiveModelList && fetchedModels.length > 0 ? (
                  <span className="mono-ts">{fetchedModels.length} Modelle</span>
                ) : null}
              </div>
              <ModelCombobox
                id="llm-model-input"
                value={aiForm.llm_model}
                options={modelSuggestions}
                loading={fetchingModels}
                placeholder={
                  lang === 'de'
                    ? 'Modell suchen oder wählen…'
                    : 'Search or pick a model…'
                }
                emptyLabel={
                  !hasKeyForSelectedProvider
                    ? lang === 'de'
                      ? 'Zuerst API-Key hinterlegen.'
                      : 'Add an API key first.'
                    : lang === 'de'
                      ? 'Kein passendes Modell gefunden'
                      : 'No matching model found'
                }
                refreshLabel={lang === 'de' ? 'Aktualisieren' : 'Refresh'}
                onChange={(nextModel) => setAiForm({ ...aiForm, llm_model: nextModel })}
                onRefresh={async () => {
                  setFetchingModels(true);
                  try {
                    const list = await onFetchProviderModels(aiForm.llm_provider);
                    setFetchedModels(list);
                    setFetchedForProvider(aiForm.llm_provider);
                    if (
                      list.length > 0 &&
                      (!aiForm.llm_model || !list.includes(aiForm.llm_model))
                    ) {
                      setAiForm((prev) => ({
                        ...prev,
                        llm_model: prev.llm_model || list[0],
                      }));
                    }
                  } finally {
                    setFetchingModels(false);
                  }
                }}
              />
              {isLiveModelList && fetchedModels.length === 0 && (
                <div style={{ fontSize: 11.5, color: 'var(--accent-terracotta)', marginTop: 4 }}>
                  {lang === 'de'
                    ? 'Keine Modelle geladen — Zugang prüfen.'
                    : 'No models returned — check credentials.'}
                </div>
              )}
            </div>

            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                Spracherkennung (STT)
                <select
                  id="stt-provider-select"
                  className="select-field"
                  style={{ marginTop: 4 }}
                  value={aiForm.stt_provider}
                  onChange={(e) => setAiForm({ ...aiForm, stt_provider: e.target.value })}
                >
                  <option value="local_whisper">Lokal: Whisper.cpp (Metal)</option>
                  <option value="local_nemotron">
                    Lokal: CrispASR Metal (Fluid / Parakeet / Cohere / Nemotron)
                  </option>
                  <option value="openrouter_nemotron">
                    Cloud: Nemotron 3.5 (30B · OpenRouter)
                  </option>
                  <option value="deepgram">Cloud: Deepgram Nova-3</option>
                  <option value="openai_audio">Cloud: OpenAI Whisper</option>
                  <option value="groq_whisper">Cloud: Groq Whisper</option>
                </select>
              </label>

              <label style={{ fontSize: 12.5, fontWeight: 600 }}>
                Transkriptions-Sprache
                <select
                  id="stt-language-select"
                  className="select-field"
                  style={{ marginTop: 4 }}
                  value={aiForm.stt_language || 'profile'}
                  onChange={(e) => setAiForm({ ...aiForm, stt_language: e.target.value })}
                >
                  <option value="profile">Aus Profil (DE/EN)</option>
                  <option value="de">Deutsch fest</option>
                  <option value="en">Englisch fest</option>
                  <option value="auto">Automatisch</option>
                </select>
              </label>
            </div>

            {aiForm.stt_provider === 'local_nemotron' && nemotronModels.length > 0 && (
              <div
                id="crispasr-active-model-row"
                className="transcript-row"
                style={{ background: 'var(--bg-surface-subtle)', gap: 6 }}
              >
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 8,
                    flexWrap: 'wrap',
                  }}
                >
                  <label
                    htmlFor="crispasr-model-select"
                    style={{ fontSize: 12.3, fontWeight: 600 }}
                  >
                    {lang === 'de'
                      ? 'Aktives lokales CrispASR-Modell (Apple Metal)'
                      : 'Active local CrispASR model (Apple Metal)'}
                  </label>
                  <button
                    type="button"
                    className="mini-btn"
                    onClick={() => setActiveTab('local')}
                  >
                    {lang === 'de' ? 'Modelle verwalten' : 'Manage models'}
                  </button>
                </div>
                <select
                  id="crispasr-model-select"
                  className="select-field"
                  value={aiForm.nemotron_model_id || 'nemotron-3.5-asr-streaming-0.6b-f16'}
                  onChange={(e) => setAiForm({ ...aiForm, nemotron_model_id: e.target.value })}
                >
                  {nemotronModels.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.installed ? '✓ ' : '⬇ '}
                      {m.name} (
                      {m.size_mb >= 1024
                        ? `${(m.size_mb / 1024).toFixed(2)} GB`
                        : `${m.size_mb} MB`}
                      )
                    </option>
                  ))}
                </select>
              </div>
            )}

            {aiForm.stt_provider === 'openrouter_nemotron' ? (
              <div
                id="nemotron-openrouter-hint"
                className="transcript-row"
                style={{ background: 'var(--bg-surface-subtle)', gap: 4 }}
              >
                <div className="transcript-meta" style={{ flexWrap: 'wrap', gap: 6 }}>
                  <strong style={{ fontSize: 12.4 }}>
                    {lang === 'de'
                      ? 'NVIDIA Nemotron 3.5 Transcribe (30B · OpenRouter)'
                      : 'NVIDIA Nemotron 3.5 Transcribe (30B · OpenRouter)'}
                  </strong>
                  <span
                    className={`pill ${
                      aiForm.openrouter_api_key_set ? 'pill-sage' : 'pill-ochre'
                    }`}
                  >
                    {aiForm.openrouter_api_key_set
                      ? lang === 'de'
                        ? 'OpenRouter bereit'
                        : 'OpenRouter ready'
                      : lang === 'de'
                        ? 'OpenRouter Key fehlt'
                        : 'OpenRouter key missing'}
                  </span>
                </div>
                <div className="mono-ts" style={{ color: 'var(--text-secondary)' }}>
                  {lang === 'de'
                    ? 'Nutzt deinen bestehenden OpenRouter-Schlüssel (~6 ct/Std., 40 Sprachen inkl. Deutsch & Fachglossar).'
                    : 'Uses your existing OpenRouter key (~$0.06/hr, 40 languages with custom glossary prompting).'}
                </div>
              </div>
            ) : (
              <div
                id="nemotron-post-transcribe-card"
                className="transcript-row"
                style={{ background: 'var(--bg-surface-subtle)', gap: 6 }}
              >
                <label
                  htmlFor="nemotron-post-transcribe-toggle"
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 10,
                    cursor: 'pointer',
                  }}
                >
                  <span style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
                    <input
                      id="nemotron-post-transcribe-toggle"
                      type="checkbox"
                      checked={Boolean(aiForm.nemotron_post_transcribe)}
                      onChange={(e) =>
                        setAiForm({ ...aiForm, nemotron_post_transcribe: e.target.checked })
                      }
                    />
                    <strong style={{ fontSize: 12.5 }}>
                      {lang === 'de'
                        ? 'Nemotron 3.5 Nachbearbeitung (30B · OpenRouter)'
                        : 'Nemotron 3.5 Post-Recording Pass (30B · OpenRouter)'}
                    </strong>
                  </span>
                  <span
                    className={`pill ${
                      aiForm.openrouter_api_key_set ? 'pill-sage' : 'pill-neutral'
                    }`}
                  >
                    {aiForm.openrouter_api_key_set
                      ? lang === 'de'
                        ? 'OpenRouter bereit'
                        : 'OpenRouter ready'
                      : lang === 'de'
                        ? 'OpenRouter Key nötig'
                        : 'OpenRouter key needed'}
                  </span>
                </label>
                <div className="mono-ts" style={{ color: 'var(--text-secondary)' }}>
                  {lang === 'de'
                    ? 'Live lokal & schnell transkribieren — nach Aufnahmeende veredelt NVIDIA Nemotron 3.5 (30B) das gesamte Audio inkl. Fachglossar vor der Sprechertrennung (~6 ct/Std.).'
                    : 'Record locally with zero latency, then automatically refine the full audio via NVIDIA Nemotron 3.5 (30B) + glossary before speaker diarization.'}
                </div>
              </div>
            )}

            <label style={{ fontSize: 12.5, fontWeight: 600 }}>
              Semantische Embeddings
              <select
                className="select-field"
                style={{ marginTop: 4 }}
                value={aiForm.embedding_provider}
                onChange={(e) => setAiForm({ ...aiForm, embedding_provider: e.target.value })}
              >
                <option value="local_hybrid">Offline Multilingual Hash-256</option>
                <option value="ollama">Ollama Lokal (nomic-embed-text)</option>
                <option value="openai">OpenAI text-embedding-3-small</option>
              </select>
            </label>

            <button
              type="button"
              id="save-ai-settings-btn"
              className="btn btn-primary"
              style={{ alignSelf: 'flex-start' }}
              onClick={handleSaveAi}
            >
              {lang === 'de' ? 'Speichern' : 'Save'}
            </button>
          </section>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
            {/* Subscription Models (Claude / Codex / Gemini CLIs) */}
            <section className="surface-sheet" id="subscription-cli-card" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              <h2 className="section-heading" style={{ marginBottom: 0 }}>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <Terminal size={15} />
                  {lang === 'de' ? 'Abo-Modelle (CLI-Login)' : 'Subscription Models (CLI Login)'}
                </span>
              </h2>
              <p style={{ margin: 0, fontSize: 12.2, color: 'var(--text-secondary)' }}>
                {lang === 'de'
                  ? 'Nutze bestehende Abos (Claude, ChatGPT/Codex, Antigravity) über die lokale CLI — ohne API-Key.'
                  : 'Use existing subscriptions (Claude, ChatGPT/Codex, Antigravity) through local CLIs without API keys.'}
              </p>

              <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                {SUBSCRIPTION_CLIS.map((sub) => {
                  const detected = Boolean(telemetry[sub.telemetryField]);
                  const isActive = aiForm.llm_provider === sub.id;
                  const testRes = testResults[sub.id];
                  return (
                    <div key={sub.id} className="transcript-row" style={{ gap: 6 }}>
                      <div className="transcript-meta">
                        <div style={{ display: 'flex', alignItems: 'center', gap: 7, minWidth: 0 }}>
                          <strong style={{ fontSize: 12.8, whiteSpace: 'nowrap' }}>{sub.label}</strong>
                          <span className={`pill ${detected ? 'pill-sage' : 'pill-neutral'}`}>
                            {detected ? 'Bereit' : 'Nicht installiert'}
                          </span>
                        </div>
                        <div style={{ display: 'flex', gap: 5, alignItems: 'center', flexShrink: 0 }}>
                          <button
                            type="button"
                            className="mini-btn"
                            disabled={testingProvider === sub.id}
                            onClick={async () => {
                              setTestingProvider(sub.id);
                              try {
                                const res = await onTestProvider(sub.id);
                                setTestResults((prev) => ({ ...prev, [sub.id]: res }));
                              } finally {
                                setTestingProvider(null);
                              }
                            }}
                          >
                            {testingProvider === sub.id ? 'Prüfe…' : 'Test'}
                          </button>
                          <button
                            type="button"
                            id={`activate-${sub.id}-btn`}
                            className={`mini-btn ${isActive ? 'active-choice' : ''}`}
                            onClick={async () => {
                              const next = {
                                ...aiForm,
                                llm_provider: sub.id,
                                llm_model: sub.defaultModel,
                              };
                              setAiForm(next);
                              setFetchedForProvider(null);
                              await onSaveAiSettings(next);
                            }}
                          >
                            {isActive ? 'Aktiv' : 'Nutzen'}
                          </button>
                        </div>
                      </div>
                      {!detected && (
                        <div className="mono-ts">
                          Login im Terminal: <code>{sub.loginCmd}</code>
                        </div>
                      )}
                      {testRes && (
                        <div
                          className="mono-ts"
                          style={{
                            color: testRes.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)',
                          }}
                        >
                          {testRes.ok ? '✓ ' : '✗ '}
                          {testRes.message}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </section>

            {/* Clean API Key Vault (without redundant encryption/keychain hint texts) */}
            <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 11 }}>
              <h2 className="section-heading" style={{ marginBottom: 0 }}>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <KeyRound size={15} />
                  {lang === 'de' ? 'API-Schlüssel' : 'API Keys'}
                </span>
              </h2>

              <div id="configured-apikeys-list" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                {configuredProviders.length === 0 ? (
                  <div
                    className="transcript-row"
                    style={{ fontSize: 12.2, color: 'var(--text-tertiary)', background: 'var(--bg-surface-subtle)' }}
                  >
                    {lang === 'de'
                      ? 'Keine API-Schlüssel hinterlegt.'
                      : 'No API keys configured.'}
                  </div>
                ) : (
                  configuredProviders.map((prov) => {
                    const testRes = testResults[prov.id];
                    const isEditing = editingKeyProvider === prov.id;
                    return (
                      <div key={prov.id} className="transcript-row" style={{ gap: 7 }}>
                        <div className="transcript-meta">
                          <div style={{ display: 'flex', alignItems: 'center', gap: 7, minWidth: 0 }}>
                            <strong style={{ fontSize: 12.8 }}>{prov.label}</strong>
                            <span className="pill pill-sage">Verbunden</span>
                          </div>
                          <div style={{ display: 'flex', gap: 5, alignItems: 'center', flexShrink: 0 }}>
                            <button
                              type="button"
                              className="mini-btn"
                              disabled={testingProvider === prov.id}
                              onClick={async () => {
                                setTestingProvider(prov.id);
                                try {
                                  const res = await onTestProvider(prov.id);
                                  setTestResults({ ...testResults, [prov.id]: res });
                                } finally {
                                  setTestingProvider(null);
                                }
                              }}
                            >
                              {testingProvider === prov.id ? 'Teste…' : 'Test'}
                            </button>
                            <button
                              type="button"
                              className="mini-btn"
                              title="Schlüssel aktualisieren"
                              onClick={() => {
                                if (isEditing) {
                                  setEditingKeyProvider(null);
                                  setEditKeyDraft('');
                                } else {
                                  setEditingKeyProvider(prov.id);
                                  setEditKeyDraft('');
                                }
                              }}
                            >
                              <Pencil size={11} />
                            </button>
                            <button
                              type="button"
                              className="mini-btn"
                              title="Schlüssel entfernen"
                              onClick={async () => {
                                await onDeleteApiKey(prov.id);
                                if (editingKeyProvider === prov.id) {
                                  setEditingKeyProvider(null);
                                }
                              }}
                            >
                              <Trash2 size={11} />
                            </button>
                          </div>
                        </div>

                        {isEditing && (
                          <div style={{ display: 'flex', gap: 6, marginTop: 2 }}>
                            <input
                              type="password"
                              className="input-field"
                              style={{ flex: 1, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                              placeholder={`Neuer Key (${prov.placeholder})`}
                              value={editKeyDraft}
                              onChange={(e) => setEditKeyDraft(e.target.value)}
                              autoFocus
                            />
                            <button
                              type="button"
                              className="btn btn-primary"
                              style={{ padding: '5px 10px', fontSize: 12 }}
                              disabled={!editKeyDraft.trim()}
                              onClick={async () => {
                                const val = editKeyDraft.trim();
                                if (!val) return;
                                await onSetApiKey(prov.id, val);
                                setEditingKeyProvider(null);
                                setEditKeyDraft('');
                              }}
                            >
                              Speichern
                            </button>
                          </div>
                        )}

                        {testRes && (
                          <div
                            className="mono-ts"
                            style={{
                              color: testRes.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)',
                            }}
                          >
                            {testRes.ok ? '✓ ' : '✗ '}
                            {testRes.message} ({testRes.latency_ms} ms)
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>

              {unconfiguredProviders.length > 0 && selectedAddMeta && (
                <form
                  onSubmit={handleAddApiKey}
                  className="transcript-row"
                  style={{
                    gap: 8,
                    marginTop: 2,
                    background: 'var(--bg-surface-subtle)',
                    borderStyle: 'dashed',
                  }}
                >
                  <div style={{ fontSize: 12.2, fontWeight: 600, color: 'var(--text-primary)' }}>
                    {lang === 'de' ? 'Provider hinzufügen' : 'Add Provider'}
                  </div>
                  <select
                    id="add-apikey-provider-select"
                    className="select-field"
                    value={selectedAddMeta.id}
                    onChange={(e) => {
                      setSelectedAddProvider(e.target.value as KeyProviderId);
                      setNewApiKeyDraft('');
                    }}
                  >
                    {unconfiguredProviders.map((prov) => (
                      <option key={prov.id} value={prov.id}>
                        {prov.label}
                      </option>
                    ))}
                  </select>
                  <div style={{ display: 'flex', gap: 7 }}>
                    <input
                      id="add-apikey-input"
                      type="password"
                      className="input-field"
                      style={{ flex: 1, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                      placeholder={selectedAddMeta.placeholder}
                      value={newApiKeyDraft}
                      onChange={(e) => setNewApiKeyDraft(e.target.value)}
                    />
                    <button
                      type="submit"
                      id="add-apikey-submit-btn"
                      className="btn btn-primary"
                      disabled={savingKey || !newApiKeyDraft.trim()}
                    >
                      <Plus size={13} />
                      {lang === 'de' ? 'Hinzufügen' : 'Add'}
                    </button>
                  </div>
                </form>
              )}
            </section>
          </div>
        </div>
      )}

      {/* TAB 2: Local Models (Whisper Metal & Ollama) */}
      {activeTab === 'local' && (
        <div className="two-col-grid" style={{ alignItems: 'start' }}>
          <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 11 }}>
            <h2 className="section-heading">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Sparkles size={15} />
                Lokale Whisper-Modelle
              </span>
              <span
                className={`pill ${
                  telemetry.whisper_server_detected || telemetry.whisper_cli_detected
                    ? 'pill-sage'
                    : 'pill-ochre'
                }`}
              >
                {telemetry.whisper_server_detected
                  ? 'Apple Metal bereit'
                  : telemetry.whisper_cli_detected
                    ? 'whisper-cli bereit'
                    : 'whisper-cli fehlt'}
              </span>
            </h2>
            {!telemetry.whisper_server_detected && !telemetry.whisper_cli_detected && (
              <p style={{ margin: 0, fontSize: 12.2, color: 'var(--text-secondary)' }}>
                Installiere <code>brew install whisper-cpp</code> oder wähle Cloud-STT unter KI & Zugänge.
              </p>
            )}
            {whisperModels.map((m) => {
              const isSelected =
                aiForm.stt_provider === 'local_whisper' && aiForm.whisper_model_id === m.id;
              return (
                <div key={m.id} className="transcript-row">
                  <div className="transcript-meta">
                    <div>
                      <strong style={{ fontSize: 13 }}>{m.name}</strong>
                      <div className="mono-ts">
                        {m.size_mb} MB · {m.language_support}
                      </div>
                    </div>
                    <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                      {m.installed ? (
                        isSelected ? (
                          <span className="pill pill-sage">
                            <CheckCircle2 size={11} />
                            Aktiv
                          </span>
                        ) : (
                          <button
                            type="button"
                            className="mini-btn"
                            onClick={() =>
                              onSaveAiSettings({
                                ...aiForm,
                                stt_provider: 'local_whisper',
                                whisper_model_id: m.id,
                              })
                            }
                          >
                            Aktivieren
                          </button>
                        )
                      ) : (
                        <button
                          type="button"
                          className="btn"
                          disabled={downloadingModelId !== null}
                          onClick={async () => {
                            setDownloadingModelId(m.id);
                            try {
                              await onDownloadWhisperModel(m.id);
                              await onSaveAiSettings({
                                ...aiForm,
                                stt_provider: 'local_whisper',
                                whisper_model_id: m.id,
                              });
                            } finally {
                              setDownloadingModelId(null);
                            }
                          }}
                        >
                          <Download size={13} />
                          {downloadingModelId === m.id || m.downloading
                            ? `${m.progress_pct}%…`
                            : 'Laden'}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              );
            })}

            <div
              className="transcript-row"
              style={{ marginTop: 4, gap: 8, background: 'var(--bg-surface-subtle)' }}
            >
              <div className="transcript-meta">
                <strong style={{ fontSize: 12.8 }}>
                  {lang === 'de' ? 'Segment-Fenster (Whisper)' : 'Chunk Window (Whisper)'}
                </strong>
                <span className="pill pill-sage">Max. {aiForm.stt_max_chunk_secs || 12}s</span>
              </div>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                {(
                  [
                    [8, lang === 'de' ? '8s (Schnell)' : '8s (Fast)'],
                    [12, lang === 'de' ? '12s (Empfohlen)' : '12s (Recommended)'],
                    [18, lang === 'de' ? '18s (Max. Fluss)' : '18s (Max Fluency)'],
                  ] as const
                ).map(([sec, label]) => (
                  <button
                    key={sec}
                    type="button"
                    id={`stt-chunk-btn-${sec}`}
                    className={`mini-btn ${(aiForm.stt_max_chunk_secs || 12) === sec ? 'active-choice' : ''}`}
                    onClick={() => onSaveAiSettings({ ...aiForm, stt_max_chunk_secs: sec })}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>

            <div
              id="settings-diarization-status"
              className="transcript-row"
              style={{ marginTop: 2, gap: 8, background: 'var(--bg-surface-subtle)' }}
            >
              <div className="transcript-meta" style={{ flexWrap: 'wrap', gap: 8 }}>
                <strong style={{ fontSize: 12.8 }}>
                  {lang === 'de'
                    ? 'Neuronale Stimmprofile (WeSpeaker ResNet34)'
                    : 'Neural Voiceprints (WeSpeaker ResNet34)'}
                </strong>
                <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  <span
                    id="neural-voiceprint-status-pill"
                    className={`pill ${
                      telemetry.neural_voiceprints_ready ? 'pill-sage' : 'pill-ochre'
                    }`}
                  >
                    {telemetry.neural_voiceprints_ready
                      ? telemetry.neural_voiceprint_backend ||
                        (lang === 'de' ? 'Apple CoreML bereit' : 'Apple CoreML ready')
                      : lang === 'de'
                        ? 'Nicht geladen'
                        : 'Not downloaded'}
                  </span>
                  {!telemetry.neural_voiceprints_ready && (
                    <button
                      type="button"
                      id="download-neural-voiceprint-btn"
                      className="mini-btn"
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                      disabled={downloadingNeuralVp}
                      onClick={async () => {
                        setDownloadingNeuralVp(true);
                        setNeuralVpFeedback(null);
                        try {
                          const st = await onDownloadNeuralVoiceprintModels();
                          setNeuralVpFeedback({
                            ok: st.installed,
                            msg:
                              lang === 'de'
                                ? `Bereit (${st.backend}${st.size_mb > 0 ? ` · ${st.size_mb} MB` : ''})`
                                : `Ready (${st.backend}${st.size_mb > 0 ? ` · ${st.size_mb} MB` : ''})`,
                          });
                        } catch (err) {
                          setNeuralVpFeedback({
                            ok: false,
                            msg:
                              err instanceof Error
                                ? err.message
                                : lang === 'de'
                                  ? 'Download fehlgeschlagen'
                                  : 'Download failed',
                          });
                        } finally {
                          setDownloadingNeuralVp(false);
                        }
                      }}
                    >
                      <Download size={12} />
                      <span>
                        {downloadingNeuralVp
                          ? lang === 'de'
                            ? 'Lädt…'
                            : 'Downloading…'
                          : lang === 'de'
                            ? 'Modell laden'
                            : 'Download'}
                      </span>
                    </button>
                  )}
                </div>
              </div>
              <div className="mono-ts" style={{ color: 'var(--text-secondary)' }}>
                {lang === 'de'
                  ? '256-dim neuronale Speaker-Embeddings (CoreML) für Sprechertrennung & automatische Wiedererkennung ab 1 Aufnahme.'
                  : '256-dim neural speaker embeddings (CoreML) for diarization & automatic voice recognition from 1 clip.'}
              </div>
              {neuralVpFeedback && (
                <div
                  className="mono-ts"
                  style={{
                    color: neuralVpFeedback.ok
                      ? 'var(--accent-sage)'
                      : 'var(--accent-terracotta)',
                  }}
                >
                  {neuralVpFeedback.msg}
                </div>
              )}
            </div>
          </section>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
            <section
              id="settings-nemotron-local-card"
              className="surface-sheet"
              style={{ display: 'flex', flexDirection: 'column', gap: 11 }}
            >
              <h2 className="section-heading">
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <Sparkles size={15} />
                  {lang === 'de'
                    ? 'Lokale High-Accuracy ASR-Modelle (Metal)'
                    : 'Local High-Accuracy ASR Models (Metal)'}
                </span>
                <span
                  id="crispasr-status-pill"
                  className={`pill ${telemetry.crispasr_detected ? 'pill-sage' : 'pill-ochre'}`}
                >
                  {telemetry.crispasr_detected
                    ? lang === 'de'
                      ? 'Apple Metal bereit'
                      : 'Apple Metal ready'
                    : lang === 'de'
                      ? 'crispasr fehlt'
                      : 'crispasr missing'}
                </span>
              </h2>
              <p style={{ margin: 0, fontSize: 12.2, color: 'var(--text-secondary)' }}>
                {lang === 'de'
                  ? 'Fluid Speech Pro, Parakeet Ultra, Cohere Transcribe 2B & Nemotron 3.5 laufen 100 % offline über die gebündelte Apple-Metal-Engine (crispasr) mit nativer Interpunktion.'
                  : 'Fluid Speech Pro, Parakeet Ultra, Cohere Transcribe 2B & Nemotron 3.5 run 100% offline via the bundled Apple Metal engine (crispasr) with native punctuation.'}
              </p>

              {nemotronModels.map((m) => {
                const isSelected =
                  aiForm.stt_provider === 'local_nemotron' &&
                  (aiForm.nemotron_model_id || 'nemotron-3.5-asr-streaming-0.6b-f16') === m.id;
                return (
                  <div key={m.id} className="transcript-row">
                    <div
                      className="transcript-meta"
                      style={{ gap: 10, flexWrap: 'nowrap', alignItems: 'center' }}
                    >
                      <div style={{ minWidth: 0, flex: 1 }}>
                        <strong style={{ fontSize: 13 }}>{m.name}</strong>
                        <div className="mono-ts">
                          {m.size_mb >= 1024
                            ? `${(m.size_mb / 1024).toFixed(2)} GB`
                            : `${m.size_mb} MB`}{' '}
                          · {m.language_support}
                        </div>
                      </div>
                      <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexShrink: 0 }}>
                        {m.installed ? (
                          isSelected ? (
                            <span className="pill pill-sage">
                              <CheckCircle2 size={11} />
                              Aktiv
                            </span>
                          ) : (
                            <button
                              type="button"
                              id={`activate-crispasr-${m.id}`}
                              className="mini-btn"
                              onClick={() => {
                                const next = {
                                  ...aiForm,
                                  stt_provider: 'local_nemotron',
                                  nemotron_model_id: m.id,
                                };
                                setAiForm(next);
                                onSaveAiSettings(next);
                              }}
                            >
                              Aktivieren
                            </button>
                          )
                        ) : (
                          <button
                            type="button"
                            id={`download-crispasr-${m.id}`}
                            className="btn"
                            style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                            disabled={downloadingModelId !== null}
                            onClick={async () => {
                              setDownloadingModelId(m.id);
                              try {
                                await onDownloadNemotronModel(m.id);
                                const next = {
                                  ...aiForm,
                                  stt_provider: 'local_nemotron',
                                  nemotron_model_id: m.id,
                                };
                                setAiForm(next);
                                await onSaveAiSettings(next);
                              } finally {
                                setDownloadingModelId(null);
                              }
                            }}
                          >
                            <Download size={13} />
                            <span>
                              {downloadingModelId === m.id || m.downloading
                                ? `${m.progress_pct}%…`
                                : 'Laden'}
                            </span>
                          </button>
                        )}
                      </div>
                    </div>
                  </div>
                );
              })}

              <div
                className="transcript-row"
                style={{ gap: 4, background: 'var(--bg-surface-subtle)' }}
              >
                <div className="transcript-meta" style={{ flexWrap: 'wrap', gap: 6 }}>
                  <strong style={{ fontSize: 12.4 }}>
                    {lang === 'de'
                      ? 'Kombi-Tipp: Lokal + 30B Nachbearbeitung'
                      : 'Hybrid Tip: Local + 30B Post-Pass'}
                  </strong>
                  <span
                    className={`pill ${
                      aiForm.nemotron_post_transcribe && aiForm.openrouter_api_key_set
                        ? 'pill-sage'
                        : 'pill-neutral'
                    }`}
                  >
                    {aiForm.nemotron_post_transcribe && aiForm.openrouter_api_key_set
                      ? lang === 'de'
                        ? 'Aktiv'
                        : 'Enabled'
                      : lang === 'de'
                        ? 'Optional unter KI & Zugänge'
                        : 'Optional in AI & Keys'}
                  </span>
                </div>
                <div className="mono-ts" style={{ color: 'var(--text-secondary)' }}>
                  {lang === 'de'
                    ? 'Aktiviere unter KI & Zugänge die Nemotron 3.5 Transcribe (30B) Nachbearbeitung für Studio-Genauigkeit nach Aufnahmeende.'
                    : 'Enable the Nemotron 3.5 Transcribe (30B) post-recording pass in AI & Keys for studio-grade accuracy after stopping.'}
                </div>
              </div>
            </section>

            <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
              <h2 className="section-heading">
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <Cpu size={15} />
                  Ollama (Lokale LLMs)
                </span>
                <span className="mono-ts">{ollamaModels.length} erkannt</span>
              </h2>

              <div style={{ display: 'flex', gap: 8, alignItems: 'flex-end', flexWrap: 'wrap' }}>
                <label style={{ fontSize: 12.5, fontWeight: 600, flex: 1 }}>
                  Endpoint URL
                  <input
                    className="input-field"
                    style={{ marginTop: 4, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                    value={aiForm.ollama_url}
                    onChange={(e) => setAiForm({ ...aiForm, ollama_url: e.target.value })}
                  />
                </label>
                <button
                  type="button"
                  className="btn"
                  onClick={async () => {
                    await onSaveAiSettings(aiForm);
                    const res = await onTestProvider('ollama');
                    setTestResults({ ...testResults, ollama: res });
                  }}
                >
                  Testen
                </button>
              </div>

              {testResults.ollama && (
                <div
                  className="mono-ts"
                  style={{ color: testResults.ollama.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)' }}
                >
                  {testResults.ollama.message}
                </div>
              )}

              {ollamaModels.length > 0 ? (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {ollamaModels.map((m) => (
                    <div
                      key={m}
                      className="transcript-row"
                      style={{ flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center' }}
                    >
                      <span className="mono-ts" style={{ color: 'var(--text-primary)' }}>
                        {m}
                      </span>
                      <button
                        type="button"
                        className={`mini-btn ${
                          aiForm.llm_provider === 'local_ollama' && aiForm.llm_model === m
                            ? 'active-choice'
                            : ''
                        }`}
                        onClick={() =>
                          onSaveAiSettings({
                            ...aiForm,
                            llm_provider: 'local_ollama',
                            llm_model: m,
                          })
                        }
                      >
                        Als LLM nutzen
                      </button>
                    </div>
                  ))}
                </div>
              ) : (
                <div className="transcript-row" style={{ fontSize: 12.3, color: 'var(--text-tertiary)' }}>
                  Kein lokaler Ollama-Server aktiv.
                </div>
              )}
            </section>
          </div>
        </div>
      )}

      {/* TAB 3: Voice Typing & Global Shortcuts */}
      {activeTab === 'shortcuts' && (
        <div className="two-col-grid" style={{ alignItems: 'start' }}>
          <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <h2 className="section-heading">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Command size={15} />
                Globale Tastenkürzel
              </span>
            </h2>

            <div className="transcript-row" style={{ gap: 9 }}>
              <div className="transcript-meta">
                <strong style={{ fontSize: 12.8 }}>Hover-Assistent</strong>
                <span className="kbd">{telemetry.global_shortcut}</span>
              </div>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                {SHORTCUT_PRESETS.map((preset) => (
                  <button
                    key={preset.value}
                    type="button"
                    className={`mini-btn ${shortcutDraft === preset.value ? 'active-choice' : ''}`}
                    onClick={() => handleApplyShortcut(preset.value)}
                  >
                    {preset.label}
                  </button>
                ))}
              </div>
              <div style={{ display: 'flex', gap: 8 }}>
                <input
                  id="hover-shortcut-input"
                  className="input-field"
                  style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                  value={shortcutDraft}
                  onChange={(e) => setShortcutDraft(e.target.value)}
                  placeholder="Alt+Space"
                />
                <button
                  type="button"
                  id="apply-shortcut-btn"
                  className="btn"
                  onClick={() => handleApplyShortcut(shortcutDraft)}
                >
                  Übernehmen
                </button>
              </div>
              {shortcutFeedback && (
                <div
                  className="mono-ts"
                  style={{
                    color: shortcutFeedback.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)',
                  }}
                >
                  {shortcutFeedback.msg}
                </div>
              )}
            </div>

            <div className="transcript-row" style={{ gap: 9 }}>
              <div className="transcript-meta">
                <strong style={{ fontSize: 12.8 }}>Voice Typing (Systemweites Diktat)</strong>
                <span className="kbd">{telemetry.voice_typing_shortcut || '⌥⇧ D'}</span>
              </div>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                {VOICE_TYPING_PRESETS.map((preset) => (
                  <button
                    key={preset.value}
                    type="button"
                    className={`mini-btn ${vtShortcutDraft === preset.value ? 'active-choice' : ''}`}
                    onClick={() => handleApplyVtShortcut(preset.value)}
                  >
                    {preset.label}
                  </button>
                ))}
              </div>
              <div style={{ display: 'flex', gap: 8 }}>
                <input
                  id="voice-typing-shortcut-input"
                  className="input-field"
                  style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                  value={vtShortcutDraft}
                  onChange={(e) => setVtShortcutDraft(e.target.value)}
                  placeholder="Alt+Shift+D"
                />
                <button
                  type="button"
                  id="apply-vt-shortcut-btn"
                  className="btn"
                  onClick={() => handleApplyVtShortcut(vtShortcutDraft)}
                >
                  Übernehmen
                </button>
              </div>
              {vtFeedback && (
                <div
                  className="mono-ts"
                  style={{
                    color: vtFeedback.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)',
                  }}
                >
                  {vtFeedback.msg}
                </div>
              )}
            </div>
          </section>

          <section
            className="surface-sheet"
            id="voice-typing-settings-card"
            style={{ display: 'flex', flexDirection: 'column', gap: 12 }}
          >
            <h2 className="section-heading">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Mic size={15} style={{ color: 'var(--accent-terracotta)' }} />
                Voice Typing & KI-Feinschliff
              </span>
              <span className="pill pill-neutral">
                {(aiForm.voice_typing_polish_mode || (aiForm.voice_typing_ai_polish ? 'router' : 'off')) === 'off'
                  ? 'Nur Wörterbuch'
                  : aiForm.voice_typing_polish_mode === 'local_ollama'
                    ? `Lokal (${aiForm.voice_typing_ollama_model || 'qwen3:4b'})`
                    : 'KI-Router'}
              </span>
            </h2>

            <div
              className="transcript-row"
              id="voice-typing-polish-controls"
              style={{ gap: 10, background: 'var(--bg-surface-subtle)' }}
            >
              <div style={{ fontSize: 12.2, fontWeight: 600 }}>
                {lang === 'de' ? 'Feinschliff-Engine' : 'Polish Engine'}
              </div>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                {(
                  [
                    ['off', lang === 'de' ? 'Aus (Wörterbuch)' : 'Off (Dictionary)'],
                    ['local_ollama', lang === 'de' ? 'Lokal (Ollama)' : 'Local (Ollama)'],
                    ['router', lang === 'de' ? 'KI-Router' : 'AI Router'],
                  ] as const
                ).map(([modeKey, label]) => {
                  const currentMode =
                    aiForm.voice_typing_polish_mode ||
                    (aiForm.voice_typing_ai_polish === false ? 'off' : 'router');
                  return (
                    <button
                      key={modeKey}
                      type="button"
                      id={`vt-polish-mode-${modeKey}`}
                      className={`mini-btn ${currentMode === modeKey ? 'active-choice' : ''}`}
                      onClick={() =>
                        onSaveAiSettings({
                          ...aiForm,
                          voice_typing_ai_polish: modeKey !== 'off',
                          voice_typing_polish_mode: modeKey,
                        })
                      }
                    >
                      {label}
                    </button>
                  );
                })}
              </div>

              {aiForm.voice_typing_polish_mode === 'local_ollama' && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  <label style={{ fontSize: 12, fontWeight: 600 }}>
                    Lokales Ollama-Modell
                    <input
                      id="vt-ollama-model-input"
                      className="input-field"
                      style={{ marginTop: 4, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                      value={aiForm.voice_typing_ollama_model ?? 'qwen3:4b'}
                      onChange={(e) =>
                        setAiForm({ ...aiForm, voice_typing_ollama_model: e.target.value })
                      }
                      onBlur={() => onSaveAiSettings(aiForm)}
                      placeholder="qwen3:4b"
                    />
                  </label>
                  <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
                    {Array.from(
                      new Set([...ollamaModels.slice(0, 4), 'qwen3:4b', 'gemma3:4b', 'llama3.2:3b']),
                    ).map((m) => (
                      <button
                        key={m}
                        type="button"
                        className={`mini-btn ${(aiForm.voice_typing_ollama_model ?? 'qwen3:4b') === m ? 'active-choice' : ''}`}
                        onClick={() =>
                          onSaveAiSettings({ ...aiForm, voice_typing_ollama_model: m })
                        }
                      >
                        {m}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {(aiForm.voice_typing_polish_mode || (aiForm.voice_typing_ai_polish === false ? 'off' : 'router')) !== 'off' && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  <div style={{ fontSize: 12, fontWeight: 600 }}>
                    {lang === 'de' ? 'Feinschliff-Stil' : 'Polish Style'}
                  </div>
                  <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
                    {(
                      [
                        ['minimal', lang === 'de' ? 'Minimal' : 'Minimal'],
                        ['clean', lang === 'de' ? 'Klar & Professionell' : 'Clean & Pro'],
                        ['bullets', lang === 'de' ? 'Stichpunkte' : 'Bullets'],
                        ['custom', lang === 'de' ? 'Eigener Prompt' : 'Custom Prompt'],
                      ] as const
                    ).map(([styleKey, label]) => {
                      const curStyle = aiForm.voice_typing_polish_style || 'minimal';
                      return (
                        <button
                          key={styleKey}
                          type="button"
                          id={`vt-polish-style-${styleKey}`}
                          className={`mini-btn ${curStyle === styleKey ? 'active-choice' : ''}`}
                          onClick={() =>
                            onSaveAiSettings({ ...aiForm, voice_typing_polish_style: styleKey })
                          }
                        >
                          {label}
                        </button>
                      );
                    })}
                  </div>

                  {aiForm.voice_typing_polish_style === 'custom' && (
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                      <textarea
                        id="vt-custom-prompt-input"
                        className="textarea-field"
                        rows={3}
                        style={{ fontSize: 12, fontFamily: 'var(--font-mono)' }}
                        value={aiForm.voice_typing_custom_prompt ?? ''}
                        onChange={(e) =>
                          setAiForm({ ...aiForm, voice_typing_custom_prompt: e.target.value })
                        }
                        placeholder="z. B. Formuliere das Diktat als kurze, freundliche Slack-Nachricht ohne Füllwörter."
                      />
                      <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
                        <button
                          type="button"
                          id="save-vt-custom-prompt-btn"
                          className="mini-btn active-choice"
                          onClick={async () => {
                            await onSaveAiSettings(aiForm);
                            setVtCustomSaved(true);
                            window.setTimeout(() => setVtCustomSaved(false), 1800);
                          }}
                        >
                          Speichern
                        </button>
                        {vtCustomSaved && <span className="pill pill-sage">Gespeichert</span>}
                      </div>
                    </div>
                  )}
                </div>
              )}
            </div>

            {!permissions.accessibility_granted && (
              <div
                className="transcript-row"
                style={{
                  flexDirection: 'row',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  background: 'var(--accent-ochre-soft)',
                }}
              >
                <span style={{ fontSize: 12 }}>
                  Für Auto-Einfügen wird „Bedienungshilfen“ benötigt.
                </span>
                <button
                  type="button"
                  className="mini-btn active-choice"
                  onClick={() => onRequestPermission('accessibility')}
                >
                  Freigeben
                </button>
              </div>
            )}

            <div style={{ display: 'flex', gap: 8, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap' }}>
              <button
                type="button"
                id="test-voice-typing-btn"
                className={voiceTypingActive ? 'btn btn-recording' : 'btn'}
                onClick={onToggleVoiceTyping}
              >
                {voiceTypingActive ? <Square size={12} /> : <Mic size={13} />}
                {voiceTypingActive ? 'Diktat stoppen & einfügen' : 'Voice Typing testen'}
              </button>

              {dictations.length > 0 && (
                <button
                  type="button"
                  className="mini-btn"
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                  onClick={() => setShowDictationHistory((v) => !v)}
                >
                  {showDictationHistory ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                  Letzte Diktate ({dictations.length})
                </button>
              )}
            </div>

            {showDictationHistory && dictations.length > 0 && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6, maxHeight: 170, overflowY: 'auto' }}>
                {dictations.slice(0, 6).map((d) => (
                  <div key={d.id} className="transcript-row" style={{ padding: '7px 10px' }}>
                    <div className="transcript-meta">
                      <span className="mono-ts">{d.target_app}</span>
                      <span className="mono-ts">
                        {new Date(d.created_at).toLocaleTimeString([], {
                          hour: '2-digit',
                          minute: '2-digit',
                        })}
                      </span>
                    </div>
                    <div style={{ fontSize: 12.3 }}>{d.cleaned_text}</div>
                  </div>
                ))}
              </div>
            )}
          </section>
        </div>
      )}

      {/* TAB 4: Meetings & Calendar (Single canonical home for Meeting Detail Width!) */}
      {activeTab === 'meetings' && (
        <div className="two-col-grid" style={{ alignItems: 'start' }}>
          <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 13 }}>
            <h2 className="section-heading">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <SlidersHorizontal size={15} />
                Meeting-Erkennung & Darstellung
              </span>
            </h2>

            <div className="transcript-row" style={{ gap: 10 }}>
              <label style={{ display: 'flex', gap: 9, alignItems: 'flex-start', fontSize: 13, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  style={{ marginTop: 3 }}
                  checked={profile.auto_record_meetings}
                  onChange={(e) =>
                    onSaveProfile({ ...profile, auto_record_meetings: e.target.checked })
                  }
                />
                <span>
                  <strong>Meetings automatisch starten & beenden</strong>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 2 }}>
                    Erkennt aktive Calls (Teams, Zoom, Meet, FaceTime) und beendet die Aufnahme nach dem Auflegen automatisch.
                  </div>
                </span>
              </label>

              <label style={{ display: 'flex', gap: 9, alignItems: 'center', fontSize: 13, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  checked={profile.consent_reminder_enabled}
                  onChange={(e) =>
                    onSaveProfile({ ...profile, consent_reminder_enabled: e.target.checked })
                  }
                />
                Einwilligungs-Erinnerung bei Meeting-Start anzeigen
              </label>
            </div>

            <div className="transcript-row" style={{ gap: 8 }}>
              <div className="transcript-meta">
                <strong>Breite der Meeting-Detailseite</strong>
                <span className="mono-ts">
                  {(profile.meeting_content_width || 'standard') === 'full'
                    ? 'Füllen (100 %)'
                    : (profile.meeting_content_width || 'standard') === 'wide'
                      ? 'Breit (1120 px)'
                      : 'Standard (820 px)'}
                </span>
              </div>
              <div className="width-segmented-control" id="settings-width-control">
                {(
                  [
                    { id: 'standard', label: 'Standard', hint: '820 px' },
                    { id: 'wide', label: 'Breit', hint: '1120 px' },
                    { id: 'full', label: 'Füllen', hint: '100 %' },
                  ] as const
                ).map((opt) => (
                  <button
                    key={opt.id}
                    type="button"
                    id={`width-opt-${opt.id}`}
                    className={`width-seg-btn ${(profile.meeting_content_width || 'standard') === opt.id ? 'active' : ''}`}
                    onClick={() => onSaveProfile({ ...profile, meeting_content_width: opt.id })}
                  >
                    <span>{opt.label}</span>
                    <span className="mono-ts">{opt.hint}</span>
                  </button>
                ))}
              </div>
            </div>
          </section>

          <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div className="section-heading" style={{ marginBottom: 0 }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Calendar size={15} />
                Kalender (EventKit & ICS)
              </span>
              <button
                type="button"
                className="btn"
                disabled={syncingCal}
                onClick={async () => {
                  setSyncingCal(true);
                  try {
                    await onSyncCalendars();
                  } finally {
                    setSyncingCal(false);
                  }
                }}
              >
                <RefreshCw size={13} className={syncingCal ? 'spin-icon' : ''} />
                {syncingCal ? 'Synchronisiere…' : 'Synchronisieren'}
              </button>
            </div>
            <p style={{ margin: 0, fontSize: 12.2, color: 'var(--text-secondary)' }}>
              Vergangene Kalendertermine ohne Aufzeichnung oder Notizen werden automatisch entfernt.
            </p>

            {calendarFeeds.length > 0 && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                {calendarFeeds.map((f) => (
                  <div
                    key={f.id}
                    className="transcript-row"
                    style={{ flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center' }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <strong>{f.name}</strong>
                      <div className="mono-ts" style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>
                        {f.ics_url}
                      </div>
                    </div>
                    <button type="button" className="mini-btn" onClick={() => onDeleteCalendarFeed(f.id)}>
                      <Trash2 size={12} />
                    </button>
                  </div>
                ))}
              </div>
            )}

            <form
              onSubmit={async (e) => {
                e.preventDefault();
                if (!feedUrl.trim()) return;
                await onAddCalendarFeed(feedName.trim() || 'Externer Kalender', feedUrl.trim());
                setFeedName('');
                setFeedUrl('');
              }}
              style={{ display: 'flex', flexDirection: 'column', gap: 8 }}
            >
              <input
                className="input-field"
                value={feedName}
                onChange={(e) => setFeedName(e.target.value)}
                placeholder="Kalendername (z. B. Arbeit)"
              />
              <input
                className="input-field"
                style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                value={feedUrl}
                onChange={(e) => setFeedUrl(e.target.value)}
                placeholder="https://calendar.google.com/calendar/ical/.../basic.ics"
              />
              <button type="submit" className="btn" style={{ alignSelf: 'flex-start' }}>
                <Plus size={14} />
                ICS-Feed verbinden
              </button>
            </form>
          </section>

          <section
            className="surface-sheet"
            style={{
              gridColumn: '1 / -1',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: 16,
              flexWrap: 'wrap',
            }}
          >
            <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
              <h2 className="section-heading" style={{ marginBottom: 0 }}>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <Upload size={15} />
                  {lang === 'de' ? 'Granola-Export importieren' : 'Import Granola Export'}
                </span>
                {telemetry.local_granola_cache_detected && (
                  <span className="pill pill-sage">
                    {lang === 'de' ? 'Granola-App erkannt' : 'Granola App Detected'}
                  </span>
                )}
              </h2>
              <p style={{ margin: 0, fontSize: 12.4, color: 'var(--text-secondary)' }}>
                {lang === 'de'
                  ? 'Importiere bestehende Granola-Meetings aus CSV-, Markdown-, JSON-/cache-v3.json- oder ZIP-Exporten inkl. Notizen, Transkripten, Ordnern & Teilnehmern.'
                  : 'Import existing Granola meetings from CSV, Markdown, JSON/cache-v3.json, or ZIP exports including notes, transcripts, folders, and attendees.'}
              </p>
            </div>
            <button
              type="button"
              id="settings-open-granola-import-btn"
              className="btn btn-primary"
              onClick={onOpenGranolaImport}
            >
              <Upload size={13} />
              {lang === 'de' ? 'Granola importieren…' : 'Import from Granola…'}
            </button>
          </section>
        </div>
      )}

      {/* TAB 5: Dedicated Littlebird-style Privacy Shield */}
      {activeTab === 'privacy' && (
        <PrivacyShieldView
          lang={lang}
          state={privacyShield}
          onUpdateSettings={onUpdatePrivacyShieldSettings}
          onToggleApp={onTogglePrivacyApp}
          onToggleWebsite={onTogglePrivacyWebsite}
          onAddApp={onAddPrivacyApp}
          onAddWebsite={onAddPrivacyWebsite}
          onRemoveCustomItem={onRemovePrivacyCustomItem}
          onToggleWindowRule={onTogglePrivacyRule}
          onAddWindowRule={(pattern, description) =>
            onAddPrivacyRule('window_title', pattern, description)
          }
          onDeleteWindowRule={onDeletePrivacyRule}
        />
      )}

      {/* TAB 6: MCP Server, Agent Governance & Live Audit Log */}
      {activeTab === 'mcp' && (
        <McpAndPrivacyView
          embedded
          lang={lang}
          policy={mcpPolicy}
          snippets={mcpSnippets}
          auditLogs={mcpAuditLogs}
          onSavePolicy={onSaveMcpPolicy}
        />
      )}

      {/* TAB 6: System, Permissions & 1-Click In-App Updater (No DB Encryption card!) */}
      {activeTab === 'system' && (
        <div className="two-col-grid" style={{ alignItems: 'start' }}>
          <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 11 }}>
            <h2 className="section-heading">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <ShieldCheck size={15} />
                macOS Berechtigungen
              </span>
              <button
                type="button"
                id="refresh-permissions-btn"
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
                <RefreshCw size={11} style={{ marginRight: 4, verticalAlign: 'middle' }} />
                {refreshingPerms ? 'Prüfe…' : 'Neu prüfen'}
              </button>
            </h2>

            {(
              [
                ['accessibility', 'Bedienungshilfen (Fenster & Auto-Einfügen)', permissions.accessibility_granted],
                ['screen', 'Bildschirmaufnahme (System-Audio & OCR)', permissions.screen_capture_granted],
                ['microphone', 'Mikrofon', permissions.microphone_granted],
                ['calendar', 'Kalender (EventKit)', permissions.calendar_granted],
              ] as const
            ).map(([kind, label, ok]) => (
              <div
                key={kind}
                className="transcript-row"
                style={{ flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center' }}
              >
                <strong style={{ fontSize: 12.8 }}>{label}</strong>
                <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                  <span className={`pill ${ok ? 'pill-sage' : 'pill-ochre'}`}>
                    {ok ? 'Erteilt' : 'Ausstehend'}
                  </span>
                  {!ok && (
                    <button
                      type="button"
                      className="mini-btn active-choice"
                      onClick={() => onRequestPermission(kind)}
                    >
                      Freigeben
                    </button>
                  )}
                </div>
              </div>
            ))}

            {/* Persistent Local Code-Signing Card */}
            <div
              className="transcript-row"
              id="persistent-signing-card"
              style={{ marginTop: 4, gap: 8, background: 'var(--bg-surface-subtle)' }}
            >
              <div className="transcript-meta">
                <strong style={{ fontSize: 12.8 }}>Dauerhafte Berechtigungen bei Updates</strong>
                <span
                  className={`pill ${telemetry.persistent_signing_ready ? 'pill-sage' : 'pill-ochre'}`}
                >
                  {telemetry.persistent_signing_ready ? 'Aktiv' : 'Einmalig einrichten'}
                </span>
              </div>
              <button
                type="button"
                id="setup-persistent-signing-btn"
                className="btn"
                style={{ alignSelf: 'flex-start' }}
                disabled={signingBusy}
                onClick={async () => {
                  setSigningBusy(true);
                  setSigningFeedback(null);
                  try {
                    const res = await onSetupPersistentSigning();
                    setSigningFeedback({ ok: res.ok, msg: res.message });
                  } catch (err) {
                    setSigningFeedback({
                      ok: false,
                      msg: err instanceof Error ? err.message : String(err),
                    });
                  } finally {
                    setSigningBusy(false);
                  }
                }}
              >
                <ShieldCheck size={13} />
                {signingBusy
                  ? 'Richte ein…'
                  : telemetry.persistent_signing_ready
                    ? 'App neu signieren'
                    : 'Signatur-Zertifikat einrichten'}
              </button>
              {signingFeedback && (
                <div
                  className="mono-ts"
                  style={{
                    color: signingFeedback.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)',
                  }}
                >
                  {signingFeedback.msg}
                </div>
              )}
            </div>
          </section>

          <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <h2 className="section-heading">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <Download size={15} />
                System & In-App-Updates
              </span>
              <span className="pill pill-sage">v{updateInfo?.current_version ?? '1.6.0'}</span>
            </h2>

            <label
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                padding: '10px 12px',
                borderRadius: 6,
                background: 'var(--bg-surface-subtle)',
                cursor: 'pointer',
              }}
            >
              <span style={{ fontSize: 13 }}>
                <strong>Autostart beim macOS-Login</strong>
              </span>
              <input
                id="autostart-toggle"
                type="checkbox"
                checked={telemetry.autostart_enabled}
                onChange={(e) => onToggleAutostart(e.target.checked)}
              />
            </label>

            <label
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                padding: '10px 12px',
                borderRadius: 6,
                background: 'var(--bg-surface-subtle)',
                cursor: 'pointer',
              }}
            >
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontSize: 13 }}>
                <Bell size={14} style={{ color: 'var(--text-secondary)' }} />
                <span>
                  <strong>Bei neuen Versionen benachrichtigen</strong>
                </span>
              </span>
              <input
                id="notify-updates-toggle"
                type="checkbox"
                checked={Boolean(aiForm.notify_on_updates)}
                onChange={(e) => {
                  const next = { ...aiForm, notify_on_updates: e.target.checked };
                  setAiForm(next);
                  void onSaveAiSettings(next);
                }}
              />
            </label>

            {/* 1-Click In-App Auto-Updater Card with Full Release Notes Preview */}
            <div
              className="transcript-row"
              id="in-app-updater-card"
              style={{ gap: 10, background: 'var(--bg-surface-subtle)' }}
            >
              <div className="transcript-meta">
                <strong style={{ fontSize: 12.8 }}>In-App Auto-Updater</strong>
                {updateInfo && (
                  <span
                    className={`pill ${updateInfo.update_available ? 'pill-terracotta' : 'pill-sage'}`}
                  >
                    {updateInfo.update_available
                      ? `Neu: v${updateInfo.latest_version}`
                      : `Aktuell (v${updateInfo.current_version})`}
                  </span>
                )}
              </div>

              {updateInfo && updateInfo.release_notes && !updateProgress && (
                <div className="updater-release-notes-box" id="updater-release-notes">
                  <div className="updater-release-notes-header">
                    <span>
                      {updateInfo.update_available
                        ? `Änderungen in v${updateInfo.latest_version}`
                        : `Release Notes (v${updateInfo.latest_version})`}
                    </span>
                  </div>
                  <div className="updater-release-notes-body">
                    <FormattedMarkdown text={updateInfo.release_notes} />
                  </div>
                </div>
              )}

              <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  id="check-updates-btn"
                  className="btn"
                  disabled={checkingUpdate || installingUpdate}
                  onClick={async () => {
                    setCheckingUpdate(true);
                    try {
                      const res = await onCheckUpdates();
                      setLocalUpdateInfo(res);
                    } finally {
                      setCheckingUpdate(false);
                    }
                  }}
                >
                  <RefreshCw size={13} className={checkingUpdate ? 'spin-icon' : ''} />
                  {checkingUpdate ? 'Prüfe Releases…' : 'Nach Updates suchen'}
                </button>

                {updateInfo?.update_available && updateInfo.download_url && (
                  <button
                    type="button"
                    id="install-update-btn"
                    className="btn btn-primary"
                    disabled={installingUpdate}
                    onClick={async () => {
                      if (!updateInfo.download_url) return;
                      setInstallingUpdate(true);
                      try {
                        await onInstallUpdate(updateInfo.download_url, updateInfo.asset_name);
                      } finally {
                        setInstallingUpdate(false);
                      }
                    }}
                  >
                    <Download size={13} />
                    {installingUpdate
                      ? 'Installiere Update…'
                      : `v${updateInfo.latest_version} installieren & neu starten`}
                  </button>
                )}
              </div>

              {updateProgress && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                  <div className="update-progress-track">
                    <div
                      className="update-progress-fill"
                      style={{ width: `${Math.min(100, Math.max(4, updateProgress.progress_pct))}%` }}
                    />
                  </div>
                  <div
                    className="mono-ts"
                    style={{
                      color: updateProgress.error
                        ? 'var(--accent-terracotta)'
                        : 'var(--accent-sage)',
                    }}
                  >
                    {updateProgress.progress_pct}% · {updateProgress.message}
                  </div>
                </div>
              )}
            </div>

            {telemetry.demo_data_present && (
              <div style={{ paddingTop: 10, borderTop: '1px solid var(--border-subtle)' }}>
                <button type="button" className="btn" onClick={onClearDemoData}>
                  <Trash2 size={13} />
                  Beispieldaten leeren & sauber starten
                </button>
              </div>
            )}
          </section>
        </div>
      )}
    </div>
  );
};
