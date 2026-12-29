import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  AudioLines,
  Bell,
  Calendar,
  CheckCircle2,
  CheckSquare,
  Command,
  Compass,
  Cpu,
  Download,
  Keyboard,
  KeyRound,
  Mic,
  Pencil,
  Plus,
  RefreshCw,
  RotateCcw,
  ScanEye,
  Settings,
  Shield,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  Upload,
} from 'lucide-react';
import type {
  AiProviderSettings,
  CalendarFeedConfig,
  DaemonTelemetry,
  DictationEntry,
  DictationPolishTemplate,
  Language,
  McpAuditEntry,
  McpClientConfigSnippets,
  McpGovernancePolicy,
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
import { ShortcutTriggerPicker } from '../components/ShortcutTriggerPicker';
import { DEFAULT_DICTATION_POLISH_TEMPLATES } from '../components/RadialDictationHud';
import {
  CustomLlmEndpointsSection,
  type CustomLlmEndpointDraft,
} from '../components/CustomLlmEndpointsSection';
import { stopNativeShortcutRecording } from '../lib/ipc';

export type SettingsTab =
  | 'ai'
  | 'local'
  | 'shortcuts'
  | 'meetings'
  | 'tasks'
  | 'privacy'
  | 'mcp'
  | 'system';

interface SettingsViewProps {
  lang: Language;
  initialTab?: SettingsTab;
  initialSubTab?: string;
  initialNavNonce?: number;
  profile: UserProfile;
  permissions: PermissionStatus;
  telemetry: DaemonTelemetry;
  aiSettings: AiProviderSettings;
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
  onUpsertCustomLlmEndpoint?: (draft: CustomLlmEndpointDraft) => Promise<void>;
  onDeleteCustomLlmEndpoint?: (id: string) => Promise<void>;
  onTestProvider: (provider: string) => Promise<ProviderTestResult>;
  onFetchProviderModels: (provider: string) => Promise<string[]>;
  onDownloadNemotronModel: (modelId: string) => Promise<void>;
  onDeleteNemotronModel?: (modelId: string) => Promise<WhisperModelInfo[] | void>;
  onRefreshSttCatalog?: () => Promise<WhisperModelInfo[] | void>;
  onAddCustomGgufModel?: (opts: {
    source: string;
    name?: string | null;
    backend?: string | null;
  }) => Promise<WhisperModelInfo | void>;
  onRemoveCustomGgufModel?: (modelId: string) => Promise<WhisperModelInfo[] | void>;
  onSetGlobalShortcut: (shortcut: string) => Promise<string>;
  onSetVoiceTypingShortcut: (shortcut: string) => Promise<string>;
  onSetVoiceTypingContextShortcut?: (shortcut: string) => Promise<string>;
  onSetVoiceTypingTriggerMode: (mode: 'toggle' | 'hold') => Promise<'toggle' | 'hold'>;
  onToggleVoiceTyping: () => Promise<void>;
  onToggleContextVoiceTyping?: () => Promise<void>;
  onAddCalendarFeed: (name: string, icsUrl: string) => Promise<void>;
  onDeleteCalendarFeed: (id: string) => Promise<void>;
  onSyncCalendars: () => Promise<void>;
  onScanContextTasks?: () => Promise<{ created: number; completed: number } | number | void>;
  onOpenGranolaImport: () => void;
  onOpenSetupGuide?: () => void;
  onToggleAutostart: (enabled: boolean) => Promise<void>;
  onToggleHideDockIcon?: (hidden: boolean) => Promise<void>;
  onCheckUpdates: () => Promise<UpdateCheckResult>;
  onInstallUpdate: (downloadUrl: string, assetName?: string | null) => Promise<void>;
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
    label: 'OpenRouter (Multi-Model & Nemotron 30B)',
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
    defaultModel: 'default',
    telemetryField: 'codex_cli_detected' as const,
  },
  {
    id: 'antigravity_cli',
    label: 'Antigravity Abo',
    cli: 'agy',
    loginCmd: 'agy',
    defaultModel: 'default',
    telemetryField: 'antigravity_cli_detected' as const,
  },
] as const;

type KeyProviderId = (typeof KEY_PROVIDERS)[number]['id'];

const PROVIDER_DEFAULT_MODELS: Record<string, string> = {
  hybrid_auto: 'claude-sonnet-4-20250514',
  claude_cli: 'sonnet',
  codex_cli: 'default',
  antigravity_cli: 'default',
  openrouter: 'anthropic/claude-sonnet-4',
  primalabs: 'primalabs-ai/DeepSeek-V4.1-Flash-1017',
  anthropic: 'claude-sonnet-4-20250514',
  openai: 'gpt-4o-mini',
  gemini: 'gemini-2.5-flash',
  local_ollama: 'qwen3:8b',
};

const PROVIDER_PRESET_MODELS: Record<string, string[]> = {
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

function formatSizeMb(sizeMb: number): string {
  return sizeMb >= 1024 ? `${(sizeMb / 1024).toFixed(2)} GB` : `${sizeMb} MB`;
}

export const SettingsView: React.FC<SettingsViewProps> = ({
  lang,
  initialTab,
  initialSubTab,
  initialNavNonce,
  profile,
  permissions,
  telemetry,
  aiSettings,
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
  onUpsertCustomLlmEndpoint,
  onDeleteCustomLlmEndpoint,
  onTestProvider,
  onFetchProviderModels,
  onDownloadNemotronModel,
  onDeleteNemotronModel,
  onRefreshSttCatalog,
  onAddCustomGgufModel,
  onRemoveCustomGgufModel,
  onSetGlobalShortcut,
  onSetVoiceTypingShortcut,
  onSetVoiceTypingContextShortcut,
  onSetVoiceTypingTriggerMode,
  onToggleVoiceTyping,
  onToggleContextVoiceTyping,
  onAddCalendarFeed,
  onDeleteCalendarFeed,
  onSyncCalendars,
  onScanContextTasks,
  onOpenGranolaImport,
  onOpenSetupGuide,
  onToggleAutostart,
  onToggleHideDockIcon,
  onCheckUpdates,
  onInstallUpdate,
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
  const normalizeAiSettings = (src: AiProviderSettings): AiProviderSettings => {
    let next = src;
    if (next.llm_provider === 'gemini_cli') {
      next = {
        ...next,
        llm_provider: 'antigravity_cli',
        llm_model: next.llm_model === 'gemini-2.5-pro' ? 'default' : next.llm_model,
      };
    }
    if (next.stt_provider === 'local_whisper') {
      next = {
        ...next,
        stt_provider: 'local_nemotron',
      };
    }
    return next;
  };

  const [activeTab, setActiveTab] = useState<SettingsTab>(initialTab ?? 'ai');
  const [aiSubTab, setAiSubTab] = useState<'router' | 'keys' | 'subscriptions'>('router');
  const [shortcutsSubTab, setShortcutsSubTab] = useState<'triggers' | 'polish'>('triggers');
  const [meetingsSubTab, setMeetingsSubTab] = useState<'recording' | 'calendar'>('recording');
  const [systemSubTab, setSystemSubTab] = useState<'updates' | 'permissions'>('updates');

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

  const [vtFetchedModels, setVtFetchedModels] = useState<string[]>([]);
  const [vtFetchedForProvider, setVtFetchedForProvider] = useState<string | null>(null);
  const [vtFetchingModels, setVtFetchingModels] = useState(false);

  const [downloadingModelId, setDownloadingModelId] = useState<string | null>(null);
  const [refreshingCatalog, setRefreshingCatalog] = useState(false);
  const [catalogFeedback, setCatalogFeedback] = useState<{
    type: 'ok' | 'err';
    text: string;
  } | null>(null);
  const [showCustomGgufForm, setShowCustomGgufForm] = useState(false);
  const [customGgufSource, setCustomGgufSource] = useState('');
  const [customGgufName, setCustomGgufName] = useState('');
  const [customGgufBackend, setCustomGgufBackend] = useState('');
  const [addingCustomGguf, setAddingCustomGguf] = useState(false);
  const [customGgufError, setCustomGgufError] = useState<string | null>(null);
  const [removingModelId, setRemovingModelId] = useState<string | null>(null);
  const [shortcutFeedback, setShortcutFeedback] = useState<{ ok: boolean; msg: string } | null>(
    null,
  );
  const [vtFeedback, setVtFeedback] = useState<{ ok: boolean; msg: string } | null>(null);
  const [vtContextFeedback, setVtContextFeedback] = useState<{ ok: boolean; msg: string } | null>(
    null,
  );
  const [editingTemplateId, setEditingTemplateId] = useState<string | null>(null);
  const [templateDraftName, setTemplateDraftName] = useState('');
  const [templateDraftPrompt, setTemplateDraftPrompt] = useState('');
  const [showNewTemplateForm, setShowNewTemplateForm] = useState(false);
  const [newTemplateName, setNewTemplateName] = useState('');
  const [newTemplatePrompt, setNewTemplatePrompt] = useState('');
  const [templateFeedback, setTemplateFeedback] = useState<string | null>(null);

  const [feedName, setFeedName] = useState('');
  const [feedUrl, setFeedUrl] = useState('');
  const [syncingCal, setSyncingCal] = useState(false);
  const [scanningContextTasks, setScanningContextTasks] = useState(false);
  const [contextTasksScanFeedback, setContextTasksScanFeedback] = useState<string | null>(null);

  const [localUpdateInfo, setLocalUpdateInfo] = useState<UpdateCheckResult | null>(
    externalUpdateInfo,
  );
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [refreshingPerms, setRefreshingPerms] = useState(false);

  const updateInfo = localUpdateInfo ?? externalUpdateInfo;

  useEffect(() => {
    if (initialTab) setActiveTab(initialTab);
    if (!initialSubTab) return;
    if (initialSubTab === 'router' || initialSubTab === 'keys' || initialSubTab === 'subscriptions') {
      setAiSubTab(initialSubTab);
    } else if (initialSubTab === 'triggers' || initialSubTab === 'polish') {
      setShortcutsSubTab(initialSubTab);
    } else if (initialSubTab === 'recording' || initialSubTab === 'calendar') {
      setMeetingsSubTab(initialSubTab);
    } else if (initialSubTab === 'context_tasks') {
      setActiveTab('tasks');
    } else if (initialSubTab === 'updates' || initialSubTab === 'permissions') {
      setSystemSubTab(initialSubTab);
    }
  }, [initialTab, initialSubTab, initialNavNonce]);

  useEffect(() => {
    if (externalUpdateInfo) setLocalUpdateInfo(externalUpdateInfo);
  }, [externalUpdateInfo]);

  useEffect(() => {
    setAiForm(normalizeAiSettings(aiSettings));
  }, [aiSettings]);

  const onRefreshPermissionsRef = useRef(onRefreshPermissions);
  useEffect(() => {
    onRefreshPermissionsRef.current = onRefreshPermissions;
  }, [onRefreshPermissions]);

  useEffect(() => {
    if (
      activeTab !== 'system' ||
      systemSubTab !== 'permissions' ||
      permissions.accessibility_granted
    ) {
      return;
    }
    const platform = permissions.platform.toLowerCase();
    if (!platform.includes('mac') && !platform.includes('darwin')) {
      return;
    }
    const timer = window.setInterval(() => {
      void onRefreshPermissionsRef.current();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [activeTab, systemSubTab, permissions.accessibility_granted, permissions.platform]);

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

  const customEndpoints = useMemo(
    () => aiForm.custom_llm_endpoints ?? [],
    [aiForm.custom_llm_endpoints],
  );

  const hasKeyForSelectedProvider = useMemo(() => {
    if (aiForm.llm_provider.startsWith('custom:')) {
      const epId = aiForm.llm_provider.slice('custom:'.length);
      return customEndpoints.some((ep) => ep.id === epId);
    }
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
          customEndpoints.length > 0 ||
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
  }, [aiForm, configuredProviders.length, customEndpoints, ollamaModels.length, telemetry]);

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
  }, [
    activeTab,
    aiForm.llm_provider,
    fetchedForProvider,
    hasKeyForSelectedProvider,
    onFetchProviderModels,
  ]);

  const isLiveModelList = fetchedForProvider === aiForm.llm_provider;

  const modelSuggestions = useMemo(() => {
    if (isLiveModelList) return Array.from(new Set(fetchedModels));
    if (aiForm.llm_provider.startsWith('custom:')) {
      const epId = aiForm.llm_provider.slice('custom:'.length);
      const ep = customEndpoints.find((e) => e.id === epId);
      const epModels = ep?.default_model ? [ep.default_model] : [];
      return Array.from(
        new Set([...epModels, ...(aiForm.llm_model ? [aiForm.llm_model] : [])]),
      );
    }
    if (aiForm.llm_provider === 'local_ollama') return Array.from(new Set(ollamaModels));
    if (aiForm.llm_provider === 'hybrid_auto') {
      const activePresets = configuredProviders.flatMap((p) => PROVIDER_PRESET_MODELS[p.id] ?? []);
      const customDefaults = customEndpoints.map((e) => e.default_model).filter(Boolean);
      return Array.from(
        new Set([
          ...activePresets,
          ...customDefaults,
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
    customEndpoints,
  ]);

  const saveAiPatch = async (patch: Partial<AiProviderSettings>) => {
    const next = { ...aiForm, ...patch };
    setAiForm(next);
    if (patch.voice_typing_hud_detail !== undefined) {
      try {
        const normalized =
          patch.voice_typing_hud_detail === 'detailed'
            ? 'detailed'
            : patch.voice_typing_hud_detail === 'radial'
              ? 'radial'
              : 'minimal';
        localStorage.setItem('backtext-hud-detail', normalized);
      } catch {
        // ignore storage errors in restricted contexts
      }
    }
    await onSaveAiSettings(next);
    setAiSaved(true);
    window.setTimeout(() => setAiSaved(false), 1500);
  };

  const handleProviderChange = async (nextProvider: string) => {
    setFetchedModels([]);
    setFetchedForProvider(null);
    if (nextProvider.startsWith('custom:')) {
      const epId = nextProvider.slice('custom:'.length);
      const ep = customEndpoints.find((e) => e.id === epId);
      await saveAiPatch({
        llm_provider: nextProvider,
        llm_model: ep?.default_model ?? '',
      });
      return;
    }
    const defaultModel = PROVIDER_DEFAULT_MODELS[nextProvider] ?? '';
    await saveAiPatch({
      llm_provider: nextProvider,
      llm_model: nextProvider === 'primalabs' ? '' : defaultModel,
    });
  };

  const handleApplyShortcut = async (nextSpec: string) => {
    setShortcutFeedback(null);
    try {
      const display = await onSetGlobalShortcut(nextSpec);
      setAiForm((prev) => ({ ...prev, hover_shortcut: nextSpec }));
      setShortcutFeedback({
        ok: true,
        msg: lang === 'de' ? `Aktiv: ${display}` : `Active: ${display}`,
      });
    } catch (err) {
      void stopNativeShortcutRecording();
      setShortcutFeedback({
        ok: false,
        msg: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleApplyVtShortcut = async (nextSpec: string) => {
    setVtFeedback(null);
    try {
      const display = await onSetVoiceTypingShortcut(nextSpec);
      setAiForm((prev) => ({ ...prev, voice_typing_shortcut: nextSpec }));
      setVtFeedback({
        ok: true,
        msg: lang === 'de' ? `Aktiv: ${display}` : `Active: ${display}`,
      });
    } catch (err) {
      void stopNativeShortcutRecording();
      setVtFeedback({
        ok: false,
        msg: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleApplyVtContextShortcut = async (nextSpec: string) => {
    setVtContextFeedback(null);
    if (!onSetVoiceTypingContextShortcut) return;
    try {
      const display = await onSetVoiceTypingContextShortcut(nextSpec);
      setAiForm((prev) => ({ ...prev, voice_typing_context_shortcut: nextSpec }));
      setVtContextFeedback({
        ok: true,
        msg: nextSpec.trim()
          ? lang === 'de'
            ? `Aktiv: ${display}`
            : `Active: ${display}`
          : lang === 'de'
            ? 'Kontext-Auslöser deaktiviert.'
            : 'Context trigger disabled.',
      });
    } catch (err) {
      void stopNativeShortcutRecording();
      setVtContextFeedback({
        ok: false,
        msg: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleApplyVtTriggerMode = async (mode: 'toggle' | 'hold') => {
    setVtFeedback(null);
    try {
      const saved = await onSetVoiceTypingTriggerMode(mode);
      setAiForm((prev) => ({ ...prev, voice_typing_trigger_mode: saved }));
      setVtFeedback({
        ok: true,
        msg:
          saved === 'hold'
            ? lang === 'de'
              ? 'Modus aktiv: Gedrückt halten (Push-to-Talk)'
              : 'Active mode: Press & Hold (Push-to-Talk)'
            : lang === 'de'
              ? 'Modus aktiv: Antippen (Start / Stopp)'
              : 'Active mode: Tap to Toggle',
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

  const currentTriggerMode: 'toggle' | 'hold' =
    (aiForm.voice_typing_trigger_mode || telemetry.voice_typing_trigger_mode) === 'hold'
      ? 'hold'
      : 'toggle';

  const currentHudDetail: 'minimal' | 'radial' | 'detailed' =
    aiForm.voice_typing_hud_detail === 'detailed'
      ? 'detailed'
      : aiForm.voice_typing_hud_detail === 'radial'
        ? 'radial'
        : 'minimal';

  const polishTemplates: DictationPolishTemplate[] = Array.isArray(aiForm.voice_typing_templates)
    ? aiForm.voice_typing_templates
    : [...DEFAULT_DICTATION_POLISH_TEMPLATES];

  const showTempTemplateFeedback = (msg: string) => {
    setTemplateFeedback(msg);
    window.setTimeout(() => setTemplateFeedback(null), 1800);
  };

  const handleAddPolishTemplate = async (e: React.FormEvent) => {
    e.preventDefault();
    const name = newTemplateName.trim();
    const prompt = newTemplatePrompt.trim();
    if (!name || !prompt) return;
    const slugBase = name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 24);
    let candidateId = `tpl-${slugBase || 'custom'}`;
    let suffix = 2;
    while (polishTemplates.some((t) => t.id === candidateId)) {
      candidateId = `tpl-${slugBase || 'custom'}-${suffix++}`;
    }
    const nextTemplates = [...polishTemplates, { id: candidateId, name, prompt }];
    await saveAiPatch({ voice_typing_templates: nextTemplates });
    setNewTemplateName('');
    setNewTemplatePrompt('');
    setShowNewTemplateForm(false);
    showTempTemplateFeedback(lang === 'de' ? 'Template angelegt' : 'Template created');
  };

  const handleSaveEditedTemplate = async (tplId: string) => {
    const name = templateDraftName.trim();
    const prompt = templateDraftPrompt.trim();
    if (!name || !prompt) return;
    const nextTemplates = polishTemplates.map((t) =>
      t.id === tplId ? { ...t, name, prompt } : t,
    );
    await saveAiPatch({ voice_typing_templates: nextTemplates });
    setEditingTemplateId(null);
    showTempTemplateFeedback(lang === 'de' ? 'Template gespeichert' : 'Template saved');
  };

  const handleDeletePolishTemplate = async (tplId: string) => {
    const nextTemplates = polishTemplates.filter((t) => t.id !== tplId);
    const patch: Partial<AiProviderSettings> = { voice_typing_templates: nextTemplates };
    if (aiForm.voice_typing_polish_style === tplId) {
      patch.voice_typing_polish_style = nextTemplates[0]?.id ?? 'clean';
    }
    if (tplId === 'custom') {
      patch.voice_typing_custom_prompt = '';
    }
    await saveAiPatch(patch);
    if (editingTemplateId === tplId) {
      setEditingTemplateId(null);
    }
    showTempTemplateFeedback(lang === 'de' ? 'Template gelöscht' : 'Template deleted');
  };

  const handleResetPolishTemplates = async () => {
    const defaults = [...DEFAULT_DICTATION_POLISH_TEMPLATES];
    await saveAiPatch({
      voice_typing_templates: defaults,
      voice_typing_polish_style: defaults[0].id,
      voice_typing_custom_prompt: '',
    });
    setEditingTemplateId(null);
    showTempTemplateFeedback(
      lang === 'de' ? 'Standard-Templates wiederhergestellt' : 'Default templates restored',
    );
  };

  const currentVtSpec = aiForm.voice_typing_shortcut || 'Alt+Shift+D';
  const currentVtContextSpec = aiForm.voice_typing_context_shortcut ?? 'Alt+Shift+C';
  const currentHoverSpec = aiForm.hover_shortcut || 'Alt+Space';
  const isVtDoubleTap = currentVtSpec.startsWith('DoubleTap:');
  const isVtSingleModifier = currentVtSpec.startsWith('Modifier:');

  const missingPermCount = [
    permissions.accessibility_granted,
    permissions.screen_capture_granted,
    permissions.microphone_granted,
    permissions.calendar_granted,
  ].filter((ok) => !ok).length;

  const navGroups: Array<{
    groupLabel: string;
    items: Array<{ id: SettingsTab; label: string; icon: React.ReactNode; badge?: string }>;
  }> = [
    {
      groupLabel: lang === 'de' ? 'KI & Sprache' : 'AI & Speech',
      items: [
        {
          id: 'ai',
          label: lang === 'de' ? 'KI & Zugänge' : 'AI & Access',
          icon: <Cpu size={14} />,
        },
        {
          id: 'local',
          label: lang === 'de' ? 'Spracherkennung' : 'Transcription',
          icon: <AudioLines size={14} />,
        },
        {
          id: 'shortcuts',
          label: lang === 'de' ? 'Diktieren & Shortcuts' : 'Voice & Shortcuts',
          icon: <Keyboard size={14} />,
        },
      ],
    },
    {
      groupLabel: lang === 'de' ? 'Aufnahme & Schutz' : 'Capture & Privacy',
      items: [
        {
          id: 'meetings',
          label: lang === 'de' ? 'Meetings & Kalender' : 'Meetings & Calendar',
          icon: <Calendar size={14} />,
        },
        {
          id: 'tasks',
          label: lang === 'de' ? 'Aufgaben & Kontext' : 'Tasks & Context',
          icon: <CheckSquare size={14} />,
        },
        {
          id: 'privacy',
          label: 'Privacy Shield',
          icon: <Shield size={14} />,
        },
      ],
    },
    {
      groupLabel: lang === 'de' ? 'System & Agenten' : 'System & Agents',
      items: [
        {
          id: 'mcp',
          label: 'MCP-Server',
          icon: <Terminal size={14} />,
        },
        {
          id: 'system',
          label: lang === 'de' ? 'System & Updates' : 'System & Updates',
          icon: <Settings size={14} />,
          badge: updateInfo?.update_available
            ? 'Neu'
            : missingPermCount > 0
              ? `${missingPermCount}`
              : undefined,
        },
      ],
    },
  ];

  const currentPolishMode =
    aiForm.voice_typing_polish_mode || (aiForm.voice_typing_ai_polish === false ? 'off' : 'router');

  const currentMediaBehavior: 'off' | 'duck' | 'mute' =
    aiForm.voice_typing_media_behavior === 'off'
      ? 'off'
      : aiForm.voice_typing_media_behavior === 'mute'
        ? 'mute'
        : 'duck';

  const currentMeetingMute: 'off' | 'during_dictation' | 'stay_muted' =
    aiForm.voice_typing_meeting_mute === 'off'
      ? 'off'
      : aiForm.voice_typing_meeting_mute === 'stay_muted'
        ? 'stay_muted'
        : 'during_dictation';

  const vtProviderOverride = (aiForm.voice_typing_llm_provider ?? '').trim();
  const vtModelOverride = (aiForm.voice_typing_llm_model ?? '').trim();
  const vtEffectiveProvider = vtProviderOverride || aiForm.llm_provider || 'hybrid_auto';

  useEffect(() => {
    if (activeTab !== 'shortcuts' || shortcutsSubTab !== 'polish' || currentPolishMode !== 'router') {
      return;
    }
    if (vtFetchedForProvider === vtEffectiveProvider) return;
    let cancelled = false;
    setVtFetchingModels(true);
    onFetchProviderModels(vtEffectiveProvider)
      .then((list) => {
        if (!cancelled) {
          setVtFetchedModels(list);
          setVtFetchedForProvider(vtEffectiveProvider);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setVtFetchedModels([]);
          setVtFetchedForProvider(vtEffectiveProvider);
        }
      })
      .finally(() => {
        if (!cancelled) setVtFetchingModels(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    activeTab,
    shortcutsSubTab,
    currentPolishMode,
    vtEffectiveProvider,
    vtFetchedForProvider,
    onFetchProviderModels,
  ]);

  const vtModelSuggestions = useMemo(() => {
    if (vtFetchedForProvider === vtEffectiveProvider && vtFetchedModels.length > 0) {
      return Array.from(new Set(vtFetchedModels));
    }
    if (vtEffectiveProvider.startsWith('custom:')) {
      const epId = vtEffectiveProvider.slice('custom:'.length);
      const ep = customEndpoints.find((e) => e.id === epId);
      const epModels = ep?.default_model ? [ep.default_model] : [];
      return Array.from(
        new Set([...epModels, ...(vtModelOverride ? [vtModelOverride] : [])]),
      );
    }
    if (vtEffectiveProvider === 'local_ollama') {
      return Array.from(
        new Set([...ollamaModels, ...(vtModelOverride ? [vtModelOverride] : [])]),
      );
    }
    const presets = PROVIDER_PRESET_MODELS[vtEffectiveProvider] ?? [];
    return Array.from(new Set([...presets, ...(vtModelOverride ? [vtModelOverride] : [])]));
  }, [
    vtFetchedForProvider,
    vtEffectiveProvider,
    vtFetchedModels,
    customEndpoints,
    ollamaModels,
    vtModelOverride,
  ]);

  const handleVtProviderChange = async (nextProvider: string) => {
    setVtFetchedForProvider(null);
    setVtFetchedModels([]);
    if (!nextProvider) {
      await saveAiPatch({
        voice_typing_llm_provider: '',
        voice_typing_llm_model: '',
      });
      return;
    }
    if (nextProvider.startsWith('custom:')) {
      const epId = nextProvider.slice('custom:'.length);
      const ep = customEndpoints.find((e) => e.id === epId);
      await saveAiPatch({
        voice_typing_llm_provider: nextProvider,
        voice_typing_llm_model: ep?.default_model ?? '',
      });
      return;
    }
    const defaultModel = PROVIDER_DEFAULT_MODELS[nextProvider] ?? '';
    await saveAiPatch({
      voice_typing_llm_provider: nextProvider,
      voice_typing_llm_model: nextProvider === 'primalabs' ? '' : defaultModel,
    });
  };

  return (
    <div className="page-container settings-page-container">
      <header className="page-header" style={{ marginBottom: 14 }}>
        <div>
          <h1 className="page-title">{lang === 'de' ? 'Einstellungen' : 'Settings'}</h1>
        </div>
        {aiSaved && (
          <span className="pill pill-sage" id="settings-saved-pill">
            <CheckCircle2 size={11} />
            {lang === 'de' ? 'Gespeichert' : 'Saved'}
          </span>
        )}
      </header>

      <div className="settings-shell">
        {/* Clean Grouped Left Navigation Rail (Zwischenebene) */}
        <aside className="settings-rail" aria-label={lang === 'de' ? 'Einstellungs-Kategorien' : 'Settings categories'}>
          {navGroups.map((group) => (
            <div key={group.groupLabel} className="settings-rail-group">
              <div className="settings-rail-heading">{group.groupLabel}</div>
              {group.items.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  id={`settings-tab-${item.id}`}
                  className={`settings-rail-item ${activeTab === item.id ? 'active' : ''}`}
                  onClick={() => setActiveTab(item.id)}
                >
                  <span className="settings-rail-item-main">
                    {item.icon}
                    <span>{item.label}</span>
                  </span>
                  {item.badge && (
                    <span className="pill pill-ochre" style={{ padding: '1px 6px', fontSize: 10 }}>
                      {item.badge}
                    </span>
                  )}
                </button>
              ))}
            </div>
          ))}
        </aside>

        {/* Clean Focused Main Content Pane */}
        <div className="settings-main-pane">
          {/* ================================================================
              PAGE 1: KI & ZUGÄNGE (LLM-Router | API-Schlüssel | Abo-CLIs & Ollama)
              ================================================================ */}
          {activeTab === 'ai' && (
            <div className="settings-stack">
              <div className="settings-subtab-bar" role="tablist">
                <button
                  type="button"
                  role="tab"
                  id="ai-subtab-router"
                  aria-selected={aiSubTab === 'router'}
                  className={`settings-subtab-btn ${aiSubTab === 'router' ? 'active' : ''}`}
                  onClick={() => setAiSubTab('router')}
                >
                  <Cpu size={13} />
                  {lang === 'de' ? 'KI-Router & Suche' : 'AI Router & Search'}
                </button>
                <button
                  type="button"
                  role="tab"
                  id="ai-subtab-keys"
                  aria-selected={aiSubTab === 'keys'}
                  className={`settings-subtab-btn ${aiSubTab === 'keys' ? 'active' : ''}`}
                  onClick={() => setAiSubTab('keys')}
                >
                  <KeyRound size={13} />
                  {lang === 'de' ? 'API-Schlüssel' : 'API Keys'}
                  <span className="mono-ts">{configuredProviders.length}</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  id="ai-subtab-subscriptions"
                  aria-selected={aiSubTab === 'subscriptions'}
                  className={`settings-subtab-btn ${aiSubTab === 'subscriptions' ? 'active' : ''}`}
                  onClick={() => setAiSubTab('subscriptions')}
                >
                  <Terminal size={13} />
                  {lang === 'de' ? 'Abo-CLIs, Ollama & Eigene APIs' : 'CLIs, Ollama & Custom APIs'}
                </button>
              </div>

              {aiSubTab === 'router' && (
                <section className="surface-sheet settings-card">
                  <h2 className="section-heading">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                      <Cpu size={15} />
                      {lang === 'de' ? 'Sprachmodell (LLM) & Semantische Suche' : 'LLM & Semantic Search'}
                    </span>
                    <span className="mono-ts">
                      {lang === 'de' ? 'Speichert automatisch' : 'Auto-saves'}
                    </span>
                  </h2>

                  <div className="settings-field-grid">
                    <label className="settings-field-label">
                      <span>{lang === 'de' ? 'LLM-Provider' : 'LLM Provider'}</span>
                      <select
                        id="llm-provider-select"
                        className="select-field"
                        value={aiForm.llm_provider}
                        onChange={(e) => void handleProviderChange(e.target.value)}
                      >
                        <option value="hybrid_auto">
                          Automatisch (API-Keys → Abo-CLIs → Ollama)
                        </option>
                        <optgroup
                          label={
                            lang === 'de'
                              ? 'Abo-Modelle (CLI-Login · kein API-Key)'
                              : 'Subscriptions (CLI Login · No API Key)'
                          }
                        >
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
                        {customEndpoints.length > 0 && (
                          <optgroup label={lang === 'de' ? 'Eigene Endpunkte' : 'Custom Endpoints'}>
                            {customEndpoints.map((ep) => (
                              <option key={ep.id} value={`custom:${ep.id}`}>
                                {ep.name} ({ep.api_format === 'openai_responses' ? 'Responses' : ep.api_format === 'anthropic_messages' ? 'Messages' : 'Chat Completions'})
                              </option>
                            ))}
                          </optgroup>
                        )}
                        <optgroup label={lang === 'de' ? 'Lokal' : 'Local'}>
                          <option value="local_ollama">Lokal via Ollama</option>
                        </optgroup>
                      </select>
                    </label>

                    <label className="settings-field-label">
                      <span>{lang === 'de' ? 'Semantische Embeddings' : 'Semantic Embeddings'}</span>
                      <select
                        id="embedding-provider-select"
                        className="select-field"
                        value={aiForm.embedding_provider}
                        onChange={(e) => void saveAiPatch({ embedding_provider: e.target.value })}
                      >
                        <option value="local_hybrid">Offline Multilingual Hash-256</option>
                        <option value="ollama">Ollama Lokal (nomic-embed-text)</option>
                        <option value="openai">OpenAI text-embedding-3-small</option>
                      </select>
                    </label>
                  </div>

                  <div>
                    <div
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        marginBottom: 5,
                      }}
                    >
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
                        lang === 'de' ? 'Modell suchen oder wählen…' : 'Search or pick a model…'
                      }
                      emptyLabel={
                        !hasKeyForSelectedProvider
                          ? lang === 'de'
                            ? 'Zuerst API-Key im Tab „API-Schlüssel“ hinterlegen.'
                            : 'Add an API key in the API Keys tab first.'
                          : lang === 'de'
                            ? 'Kein passendes Modell gefunden'
                            : 'No matching model found'
                      }
                      refreshLabel={lang === 'de' ? 'Aktualisieren' : 'Refresh'}
                      onChange={(nextModel) => {
                        setAiForm((prev) => ({ ...prev, llm_model: nextModel }));
                        if (nextModel.trim()) {
                          void saveAiPatch({ llm_model: nextModel });
                        }
                      }}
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
                            await saveAiPatch({ llm_model: aiForm.llm_model || list[0] });
                          }
                        } finally {
                          setFetchingModels(false);
                        }
                      }}
                    />
                    {isLiveModelList && fetchedModels.length === 0 && (
                      <div style={{ fontSize: 11.5, color: 'var(--accent-terracotta)', marginTop: 4 }}>
                        {lang === 'de'
                          ? 'Keine Modelle geladen — bitte Zugang prüfen.'
                          : 'No models returned — please check credentials.'}
                      </div>
                    )}
                  </div>

                  {(aiForm.llm_provider === 'claude_cli' ||
                    aiForm.llm_provider === 'codex_cli' ||
                    aiForm.llm_provider === 'antigravity_cli' ||
                    aiForm.llm_provider === 'hybrid_auto') && (
                    <div
                      id="llm-reasoning-effort-picker"
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 10,
                        flexWrap: 'wrap',
                        paddingTop: 6,
                      }}
                    >
                      <div>
                        <strong style={{ fontSize: 12.5 }}>
                          {lang === 'de'
                            ? 'Thinking-Effort (Meetings & Chat)'
                            : 'Thinking Effort (Meetings & Chat)'}
                        </strong>
                        <div className="mono-ts" style={{ marginTop: 2 }}>
                          {lang === 'de'
                            ? 'Gilt für ChatGPT/Codex-, Claude- & Antigravity-CLIs. „CLI-Standard“ nutzt deine lokale CLI-Konfiguration.'
                            : 'Applies to ChatGPT/Codex, Claude & Antigravity CLIs. “CLI Default” uses your local CLI config.'}
                        </div>
                      </div>
                      <div
                        className="segmented-pill-group"
                        role="radiogroup"
                        aria-label={
                          lang === 'de'
                            ? 'Thinking-Effort für Meetings und Chat'
                            : 'Thinking effort for meetings and chat'
                        }
                      >
                        {(
                          [
                            ['default', lang === 'de' ? 'CLI-Standard' : 'CLI Default'],
                            ['low', 'Low'],
                            ['medium', 'Medium'],
                            ['high', 'High'],
                          ] as const
                        ).map(([levelKey, label]) => {
                          const currentEffort = aiForm.llm_reasoning_effort || 'default';
                          const active = currentEffort === levelKey;
                          return (
                            <button
                              key={levelKey}
                              type="button"
                              id={`llm-effort-${levelKey}`}
                              role="radio"
                              aria-checked={active}
                              className={`segmented-pill-btn ${active ? 'active' : ''}`}
                              onClick={() => void saveAiPatch({ llm_reasoning_effort: levelKey })}
                            >
                              {label}
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  )}

                  <div className="settings-inline-callout">
                    <span style={{ fontSize: 12.2, color: 'var(--text-secondary)' }}>
                      {lang === 'de'
                        ? 'Spracherkennung und lokale High-Accuracy Metal-Modelle findest du gebündelt unter „Spracherkennung“.'
                        : 'Speech-to-text engines and local High-Accuracy Metal models live in “Transcription”.'}
                    </span>
                    <button
                      type="button"
                      className="mini-btn"
                      onClick={() => setActiveTab('local')}
                    >
                      <AudioLines size={11} style={{ marginRight: 4, verticalAlign: 'middle' }} />
                      {lang === 'de' ? 'Zur Spracherkennung' : 'Open Transcription'}
                    </button>
                  </div>
                </section>
              )}

              {aiSubTab === 'keys' && (
                <section className="surface-sheet settings-card">
                  <h2 className="section-heading">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                      <KeyRound size={15} />
                      {lang === 'de' ? 'Verbundene API-Schlüssel' : 'Connected API Keys'}
                    </span>
                    <span className="mono-ts">{configuredProviders.length} aktiv</span>
                  </h2>

                  <div id="configured-apikeys-list" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {configuredProviders.length === 0 ? (
                      <div
                        className="transcript-row"
                        style={{
                          fontSize: 12.4,
                          color: 'var(--text-tertiary)',
                          background: 'var(--bg-surface-subtle)',
                        }}
                      >
                        {lang === 'de'
                          ? 'Noch keine API-Schlüssel hinterlegt. Füge unten einen Provider hinzu oder nutze Abo-CLIs / lokale Modelle.'
                          : 'No API keys configured yet. Add a provider below or use CLI subscriptions / local models.'}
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
                                      setTestResults((prev) => ({ ...prev, [prov.id]: res }));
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
                                    if (editingKeyProvider === prov.id) setEditingKeyProvider(null);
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
                                  color: testRes.ok
                                    ? 'var(--accent-sage)'
                                    : 'var(--accent-terracotta)',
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
                        marginTop: 4,
                        background: 'var(--bg-surface-subtle)',
                        borderStyle: 'dashed',
                      }}
                    >
                      <div style={{ fontSize: 12.2, fontWeight: 600 }}>
                        {lang === 'de' ? 'Neuen API-Key hinzufügen' : 'Add New API Key'}
                      </div>
                      <div style={{ display: 'flex', gap: 7, flexWrap: 'wrap' }}>
                        <select
                          id="add-apikey-provider-select"
                          className="select-field"
                          style={{ flex: '1 1 200px' }}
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
                        <input
                          id="add-apikey-input"
                          type="password"
                          className="input-field"
                          style={{ flex: '2 1 220px', fontFamily: 'var(--font-mono)', fontSize: 12 }}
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
              )}

              {aiSubTab === 'subscriptions' && (
                <div className="settings-stack">
                  <section className="surface-sheet settings-card" id="subscription-cli-card">
                    <h2 className="section-heading">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Terminal size={15} />
                        {lang === 'de' ? 'Abo-Modelle (CLI-Login)' : 'Subscription Models (CLI Login)'}
                      </span>
                    </h2>
                    <p className="settings-section-hint">
                      {lang === 'de'
                        ? 'Nutze bestehende Abos (Claude Pro/Max, ChatGPT Plus/Pro, Antigravity) direkt über die lokale CLI — ohne separaten API-Schlüssel.'
                        : 'Use existing subscriptions (Claude, ChatGPT/Codex, Antigravity) through local CLIs without separate API keys.'}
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
                                <strong style={{ fontSize: 12.8 }}>{sub.label}</strong>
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
                                    setFetchedForProvider(null);
                                    await saveAiPatch({
                                      llm_provider: sub.id,
                                      llm_model: sub.defaultModel,
                                    });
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
                                  color: testRes.ok
                                    ? 'var(--accent-sage)'
                                    : 'var(--accent-terracotta)',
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

                  <section className="surface-sheet settings-card">
                    <h2 className="section-heading">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Cpu size={15} />
                        Ollama (Lokale LLMs)
                      </span>
                      <span className="mono-ts">{ollamaModels.length} erkannt</span>
                    </h2>

                    <div style={{ display: 'flex', gap: 8, alignItems: 'flex-end', flexWrap: 'wrap' }}>
                      <label className="settings-field-label" style={{ flex: 1 }}>
                        <span>Endpoint URL</span>
                        <input
                          className="input-field"
                          style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                          value={aiForm.ollama_url}
                          onChange={(e) => setAiForm({ ...aiForm, ollama_url: e.target.value })}
                          onBlur={() => void saveAiPatch({ ollama_url: aiForm.ollama_url })}
                        />
                      </label>
                      <button
                        type="button"
                        className="btn"
                        onClick={async () => {
                          await onSaveAiSettings(aiForm);
                          const res = await onTestProvider('ollama');
                          setTestResults((prev) => ({ ...prev, ollama: res }));
                        }}
                      >
                        Testen
                      </button>
                    </div>

                    {testResults.ollama && (
                      <div
                        className="mono-ts"
                        style={{
                          color: testResults.ollama.ok
                            ? 'var(--accent-sage)'
                            : 'var(--accent-terracotta)',
                        }}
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
                            style={{
                              flexDirection: 'row',
                              justifyContent: 'space-between',
                              alignItems: 'center',
                            }}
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
                                void saveAiPatch({ llm_provider: 'local_ollama', llm_model: m })
                              }
                            >
                              {aiForm.llm_provider === 'local_ollama' && aiForm.llm_model === m
                                ? 'Aktiv'
                                : 'Als LLM nutzen'}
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

                  {onUpsertCustomLlmEndpoint && onDeleteCustomLlmEndpoint && (
                    <CustomLlmEndpointsSection
                      lang={lang}
                      endpoints={customEndpoints}
                      activeProvider={aiForm.llm_provider}
                      activeModel={aiForm.llm_model}
                      testingProvider={testingProvider}
                      testResults={testResults}
                      onTestProvider={async (prov) => {
                        setTestingProvider(prov);
                        try {
                          const res = await onTestProvider(prov);
                          setTestResults((prev) => ({ ...prev, [prov]: res }));
                          return res;
                        } finally {
                          setTestingProvider(null);
                        }
                      }}
                      onActivateEndpoint={async (ep) => {
                        setFetchedForProvider(null);
                        await saveAiPatch({
                          llm_provider: `custom:${ep.id}`,
                          llm_model: ep.default_model || aiForm.llm_model,
                        });
                      }}
                      onUpsertEndpoint={async (draft) => {
                        await onUpsertCustomLlmEndpoint(draft);
                        setFetchedForProvider(null);
                      }}
                      onDeleteEndpoint={async (id) => {
                        await onDeleteCustomLlmEndpoint(id);
                        setFetchedForProvider(null);
                      }}
                    />
                  )}
                </div>
              )}
            </div>
          )}

          {/* ================================================================
              PAGE 2: SPRACHERKENNUNG (Unified Engine Control + Model Shelf)
              ================================================================ */}
          {activeTab === 'local' && (
            <div className="settings-stack">
              {/* Top Canonical Speech Engine Control Sheet */}
              <section className="surface-sheet settings-card">
                <h2 className="section-heading">
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                    <AudioLines size={15} />
                    {lang === 'de' ? 'Aktive Spracherkennung & Live-Aufnahme' : 'Active Transcription & Live Capture'}
                  </span>
                  <span className="mono-ts">
                    {lang === 'de' ? 'Gilt für Meetings & Diktat' : 'Applies to Meetings & Dictation'}
                  </span>
                </h2>

                <div className="settings-field-grid">
                  <label className="settings-field-label">
                    <span>{lang === 'de' ? 'Transkriptions-Engine' : 'Transcription Engine'}</span>
                    <select
                      id="stt-provider-select"
                      className="select-field"
                      value={aiForm.stt_provider}
                      onChange={(e) => void saveAiPatch({ stt_provider: e.target.value })}
                    >
                      <option value="local_nemotron">
                        Lokal: High-Accuracy Metal (Cohere Transcribe 2)
                      </option>
                      <option value="openrouter_nemotron">
                        Cloud: Nemotron 3.5 (30B · OpenRouter)
                      </option>
                      <option value="deepgram">Cloud: Deepgram Nova-3</option>
                      <option value="openai_audio">Cloud: OpenAI Whisper</option>
                      <option value="groq_whisper">Cloud: Groq Whisper</option>
                    </select>
                  </label>

                  <label className="settings-field-label">
                    <span>{lang === 'de' ? 'Transkriptions-Sprache' : 'Transcription Language'}</span>
                    <select
                      id="stt-language-select"
                      className="select-field"
                      value={aiForm.stt_language || 'profile'}
                      onChange={(e) => void saveAiPatch({ stt_language: e.target.value })}
                    >
                      <option value="profile">Aus Profil (DE/EN)</option>
                      <option value="de">Deutsch fest</option>
                      <option value="en">Englisch fest</option>
                      <option value="auto">Automatisch</option>
                    </select>
                  </label>
                </div>

                {/* Live Meeting Segment Window (Clearly labeled for ALL models!) */}
                <div className="settings-row-split">
                  <div>
                    <strong style={{ fontSize: 12.6 }}>
                      {lang === 'de'
                        ? 'Live-Segment-Fenster (Meetings)'
                        : 'Live Chunk Window (Meetings)'}
                    </strong>
                    <div className="mono-ts" style={{ marginTop: 2 }}>
                      {lang === 'de'
                        ? 'Maximale Länge pro Live-Chunk für alle STT-Engines (Pausen flushen bereits früher).'
                        : 'Max chunk duration for all live STT engines (natural pauses flush sooner).'}
                    </div>
                  </div>
                  <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap', flexShrink: 0 }}>
                    {(
                      [
                        [8, lang === 'de' ? '8s · Schnell' : '8s · Fast'],
                        [12, lang === 'de' ? '12s · Standard' : '12s · Balanced'],
                        [18, lang === 'de' ? '18s · Max. Fluss' : '18s · Max Flow'],
                      ] as const
                    ).map(([sec, label]) => (
                      <button
                        key={sec}
                        type="button"
                        id={`stt-chunk-btn-${sec}`}
                        className={`mini-btn ${(aiForm.stt_max_chunk_secs || 12) === sec ? 'active-choice' : ''}`}
                        onClick={() => void saveAiPatch({ stt_max_chunk_secs: sec })}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>

                {/* Optional Provider-Agnostic LLM Post-Recording Transcript Polish */}
                {(() => {
                  const providerLabels: Record<string, string> = {
                    hybrid_auto: lang === 'de' ? 'Standard-KI' : 'Default AI',
                    claude_cli: 'Claude CLI',
                    codex_cli: 'Codex CLI',
                    antigravity_cli: 'Antigravity CLI',
                    openrouter: 'OpenRouter',
                    primalabs: 'PrimaLabs',
                    anthropic: 'Anthropic',
                    openai: 'OpenAI',
                    gemini: 'Gemini',
                    local_ollama: 'Ollama',
                  };
                  const p = aiForm.llm_provider || 'hybrid_auto';
                  const hasAnyKey =
                    aiForm.openrouter_api_key_set ||
                    aiForm.anthropic_api_key_set ||
                    aiForm.openai_api_key_set ||
                    aiForm.gemini_api_key_set ||
                    aiForm.primalabs_api_key_set;
                  const llmReady =
                    p === 'local_ollama' ||
                    p === 'claude_cli' ||
                    p === 'codex_cli' ||
                    p === 'antigravity_cli' ||
                    (p === 'openrouter' && aiForm.openrouter_api_key_set) ||
                    (p === 'anthropic' && aiForm.anthropic_api_key_set) ||
                    (p === 'openai' && aiForm.openai_api_key_set) ||
                    (p === 'gemini' && aiForm.gemini_api_key_set) ||
                    (p === 'primalabs' && aiForm.primalabs_api_key_set) ||
                    (p === 'hybrid_auto' && hasAnyKey);
                  const providerLabel = providerLabels[p] || p;
                  return (
                    <label
                      htmlFor="llm-transcript-polish-toggle"
                      id="llm-transcript-polish-card"
                      className="settings-toggle-row"
                    >
                      <div style={{ minWidth: 0 }}>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 7, flexWrap: 'wrap' }}>
                          <strong style={{ fontSize: 12.6 }}>
                            {lang === 'de'
                              ? 'KI-Transkript-Korrektur nach Meeting-Ende'
                              : 'AI Transcript Polish after Meeting'}
                          </strong>
                          <span className={`pill ${llmReady ? 'pill-sage' : 'pill-neutral'}`}>
                            {llmReady
                              ? `${providerLabel} ${lang === 'de' ? 'bereit' : 'ready'}`
                              : lang === 'de'
                                ? 'KI-Provider nötig'
                                : 'AI provider required'}
                          </span>
                        </div>
                        <div className="mono-ts" style={{ marginTop: 2 }}>
                          {lang === 'de'
                            ? 'Korrigiert nach Aufnahmeende Fachbegriffe, Namen, Zeichensetzung und Hörfehler im Transkript über dein konfiguriertes Standard-LLM (inkl. Fachglossar, ohne Audio-Upload).'
                            : 'Refines glossary terms, speaker names, punctuation, and recognition typos after stopping using your configured default LLM (no audio upload).'}
                        </div>
                      </div>
                      <input
                        id="llm-transcript-polish-toggle"
                        type="checkbox"
                        checked={Boolean(aiForm.llm_transcript_polish)}
                        onChange={(e) =>
                          void saveAiPatch({ llm_transcript_polish: e.target.checked })
                        }
                      />
                    </label>
                  );
                })()}
              </section>

              <section className="surface-sheet settings-card" id="settings-nemotron-local-card">
                <h2 className="section-heading">
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                    <Sparkles size={15} />
                    {lang === 'de'
                      ? 'Lokale High-Accuracy ASR-Modelle (Apple Metal)'
                      : 'Local High-Accuracy ASR Models (Apple Metal)'}
                  </span>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    <button
                      type="button"
                      id="refresh-stt-catalog-btn"
                      className="mini-btn"
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                      disabled={refreshingCatalog || !onRefreshSttCatalog}
                      onClick={async () => {
                        if (!onRefreshSttCatalog) return;
                        setRefreshingCatalog(true);
                        setCatalogFeedback(null);
                        try {
                          await onRefreshSttCatalog();
                          setCatalogFeedback({
                            type: 'ok',
                            text:
                              lang === 'de'
                                ? 'Online-Katalog aktualisiert.'
                                : 'Remote catalog updated.',
                          });
                        } catch (err) {
                          setCatalogFeedback({ type: 'err', text: String(err) });
                        } finally {
                          setRefreshingCatalog(false);
                        }
                      }}
                    >
                      <RefreshCw size={12} />
                      <span>
                        {refreshingCatalog
                          ? lang === 'de'
                            ? 'Prüfe…'
                            : 'Checking…'
                          : lang === 'de'
                            ? 'Katalog aktualisieren'
                            : 'Refresh catalog'}
                      </span>
                    </button>
                    <span
                      id="crispasr-status-pill"
                      className={`pill ${telemetry.crispasr_detected ? 'pill-sage' : 'pill-ochre'}`}
                    >
                      {telemetry.crispasr_detected
                        ? lang === 'de'
                          ? 'Apple Metal bereit'
                          : 'Apple Metal ready'
                        : 'crispasr fehlt'}
                    </span>
                  </span>
                </h2>
                <p className="settings-section-hint">
                  {lang === 'de'
                    ? 'Cohere Transcribe 2 (2B) & Cohere Transcribe 2 Nano laufen 100 % offline über die gebündelte Apple-Metal-Engine.'
                    : 'Cohere Transcribe 2 (2B) & Cohere Transcribe 2 Nano run 100% offline via the bundled Apple Metal engine.'}
                </p>

                {catalogFeedback && (
                  <div
                    id="stt-catalog-feedback"
                    className={`pill ${catalogFeedback.type === 'ok' ? 'pill-sage' : 'pill-ochre'}`}
                    style={{ marginBottom: 10 }}
                  >
                    {catalogFeedback.text}
                  </div>
                )}

                {nemotronModels.map((m) => {
                  const isSelected =
                    aiForm.stt_provider === 'local_nemotron' &&
                    (aiForm.nemotron_model_id || 'cohere-transcribe-2-q8_0') === m.id;
                  const backendSupported = m.backend_supported !== false;
                  return (
                    <div key={m.id} className="transcript-row">
                      <div
                        className="transcript-meta"
                        style={{ gap: 10, flexWrap: 'nowrap', alignItems: 'center' }}
                      >
                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              gap: 6,
                              flexWrap: 'wrap',
                            }}
                          >
                            <strong style={{ fontSize: 13 }}>{m.name}</strong>
                            {m.source === 'remote' && (
                              <span className="pill">
                                {lang === 'de' ? 'Online-Katalog' : 'Remote catalog'}
                              </span>
                            )}
                            {m.source === 'custom' && (
                              <span className="pill pill-sage">
                                {lang === 'de' ? 'Eigenes GGUF' : 'Custom GGUF'}
                              </span>
                            )}
                            {!backendSupported && (
                              <span className="pill pill-ochre">
                                {lang === 'de' ? 'Engine-Update nötig' : 'Engine update needed'}
                              </span>
                            )}
                          </div>
                          <div className="mono-ts">
                            {formatSizeMb(m.size_mb)} · {m.language_support}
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
                                disabled={!backendSupported}
                                onClick={() =>
                                  void saveAiPatch({
                                    stt_provider: 'local_nemotron',
                                    nemotron_model_id: m.id,
                                  })
                                }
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
                              disabled={downloadingModelId !== null || !backendSupported}
                              onClick={async () => {
                                setDownloadingModelId(m.id);
                                try {
                                  await onDownloadNemotronModel(m.id);
                                  await saveAiPatch({
                                    stt_provider: 'local_nemotron',
                                    nemotron_model_id: m.id,
                                  });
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
                          {m.installed && m.source !== 'custom' && onDeleteNemotronModel && (
                            <button
                              type="button"
                              id={`delete-crispasr-${m.id}`}
                              className="mini-btn"
                              disabled={removingModelId !== null || downloadingModelId !== null}
                              title={
                                lang === 'de'
                                  ? 'Lokales Modell löschen (Speicher freigeben)'
                                  : 'Delete local model (free disk space)'
                              }
                              aria-label={
                                lang === 'de'
                                  ? 'Lokales Modell löschen'
                                  : 'Delete local model'
                              }
                              onClick={async () => {
                                setRemovingModelId(m.id);
                                setCatalogFeedback(null);
                                try {
                                  await onDeleteNemotronModel(m.id);
                                  setCatalogFeedback({
                                    type: 'ok',
                                    text:
                                      lang === 'de'
                                        ? 'Modell gelöscht (Speicher freigegeben).'
                                        : 'Model deleted (disk space freed).',
                                  });
                                } catch (err) {
                                  setCatalogFeedback({ type: 'err', text: String(err) });
                                } finally {
                                  setRemovingModelId(null);
                                }
                              }}
                            >
                              <Trash2 size={12} />
                            </button>
                          )}
                          {m.source === 'custom' && onRemoveCustomGgufModel && (
                            <button
                              type="button"
                              id={`delete-custom-gguf-${m.id}`}
                              className="mini-btn"
                              disabled={removingModelId !== null || downloadingModelId !== null}
                              title={
                                lang === 'de'
                                  ? 'Eigenes Modell entfernen'
                                  : 'Remove custom model'
                              }
                              aria-label={
                                lang === 'de'
                                  ? 'Eigenes Modell entfernen'
                                  : 'Remove custom model'
                              }
                              onClick={async () => {
                                setRemovingModelId(m.id);
                                setCatalogFeedback(null);
                                try {
                                  await onRemoveCustomGgufModel(m.id);
                                  setCatalogFeedback({
                                    type: 'ok',
                                    text:
                                      lang === 'de'
                                        ? 'Eigenes Modell entfernt.'
                                        : 'Custom model removed.',
                                  });
                                } catch (err) {
                                  setCatalogFeedback({ type: 'err', text: String(err) });
                                } finally {
                                  setRemovingModelId(null);
                                }
                              }}
                            >
                              <Trash2 size={12} />
                            </button>
                          )}
                        </div>
                      </div>
                    </div>
                  );
                })}

                <div style={{ marginTop: 12, display: 'flex', flexDirection: 'column', gap: 10 }}>
                  <div>
                    <button
                      type="button"
                      id="toggle-add-custom-gguf-btn"
                      className="mini-btn"
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                      onClick={() => {
                        setShowCustomGgufForm((prev) => !prev);
                        setCustomGgufError(null);
                      }}
                    >
                      <Plus size={13} />
                      <span>
                        {lang === 'de' ? 'Eigenes GGUF hinzufügen' : 'Add custom GGUF'}
                      </span>
                    </button>
                  </div>

                  {showCustomGgufForm && (
                    <form
                      id="custom-gguf-form"
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 8,
                        padding: 12,
                        borderRadius: 10,
                        border: '1px solid var(--border-subtle, rgba(128,128,128,0.2))',
                      }}
                      onSubmit={async (e) => {
                        e.preventDefault();
                        const source = customGgufSource.trim();
                        if (!source || !onAddCustomGgufModel) {
                          return;
                        }
                        setAddingCustomGguf(true);
                        setCustomGgufError(null);
                        try {
                          const added = await onAddCustomGgufModel({
                            source,
                            name: customGgufName.trim() || null,
                            backend: customGgufBackend.trim() || null,
                          });
                          if (added && added.id) {
                            await saveAiPatch({
                              stt_provider: 'local_nemotron',
                              nemotron_model_id: added.id,
                            });
                          }
                          setCustomGgufSource('');
                          setCustomGgufName('');
                          setCustomGgufBackend('');
                          setShowCustomGgufForm(false);
                        } catch (err) {
                          setCustomGgufError(String(err));
                        } finally {
                          setAddingCustomGguf(false);
                        }
                      }}
                    >
                      <div className="form-grid" style={{ gap: 8 }}>
                        <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                          <span className="mono-ts">
                            {lang === 'de'
                              ? 'Lokaler Pfad oder HTTPS-URL (Hugging Face / GitHub .gguf)'
                              : 'Local path or HTTPS URL (Hugging Face / GitHub .gguf)'}
                          </span>
                          <input
                            id="custom-gguf-source-input"
                            type="text"
                            className="input"
                            value={customGgufSource}
                            onChange={(e) => setCustomGgufSource(e.target.value)}
                            placeholder={
                              lang === 'de'
                                ? 'https://huggingface.co/.../model.gguf oder ~/Downloads/model.gguf'
                                : 'https://huggingface.co/.../model.gguf or ~/Downloads/model.gguf'
                            }
                            required
                          />
                        </label>
                        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                          <label
                            style={{
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 4,
                              flex: '1 1 200px',
                            }}
                          >
                            <span className="mono-ts">
                              {lang === 'de' ? 'Anzeigename (optional)' : 'Display name (optional)'}
                            </span>
                            <input
                              id="custom-gguf-name-input"
                              type="text"
                              className="input"
                              value={customGgufName}
                              onChange={(e) => setCustomGgufName(e.target.value)}
                              placeholder="Cohere / Parakeet / Custom"
                            />
                          </label>
                          <label
                            style={{
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 4,
                              flex: '1 1 180px',
                            }}
                          >
                            <span className="mono-ts">
                              {lang === 'de' ? 'Backend-Architektur' : 'Backend architecture'}
                            </span>
                            <select
                              id="custom-gguf-backend-select"
                              className="input"
                              value={customGgufBackend}
                              onChange={(e) => setCustomGgufBackend(e.target.value)}
                            >
                              <option value="">
                                {lang === 'de'
                                  ? 'Auto-Erkennung (GGUF-Header)'
                                  : 'Auto-detect (GGUF header)'}
                              </option>
                              <option value="cohere_v2">cohere_v2</option>
                              <option value="cohere">cohere</option>
                              <option value="parakeet">parakeet</option>
                              <option value="nemotron">nemotron</option>
                              <option value="whisper">whisper</option>
                              <option value="qwen3">qwen3</option>
                              <option value="voxtral">voxtral</option>
                              <option value="granite">granite</option>
                              <option value="canary">canary</option>
                              <option value="moonshine">moonshine</option>
                            </select>
                          </label>
                        </div>
                      </div>
                      {customGgufError && (
                        <div id="custom-gguf-error" className="pill pill-ochre">
                          {customGgufError}
                        </div>
                      )}
                      <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
                        <button
                          type="button"
                          className="mini-btn"
                          onClick={() => {
                            setShowCustomGgufForm(false);
                            setCustomGgufError(null);
                          }}
                        >
                          {lang === 'de' ? 'Abbrechen' : 'Cancel'}
                        </button>
                        <button
                          type="submit"
                          id="submit-custom-gguf-btn"
                          className="btn"
                          disabled={
                            addingCustomGguf || !customGgufSource.trim() || !onAddCustomGgufModel
                          }
                        >
                          {addingCustomGguf
                            ? lang === 'de'
                              ? 'Importiere…'
                              : 'Importing…'
                            : lang === 'de'
                              ? 'Importieren & Aktivieren'
                              : 'Import & Activate'}
                        </button>
                      </div>
                    </form>
                  )}
                </div>
              </section>
            </div>
          )}

          {/* ================================================================
              PAGE 3: DIKTIEREN & SHORTCUTS (Auslöser & Shortcuts | Feinschliff & Verlauf)
              ================================================================ */}
          {activeTab === 'shortcuts' && (
            <div className="settings-stack">
              <div className="settings-subtab-bar" role="tablist">
                <button
                  type="button"
                  role="tab"
                  id="shortcuts-subtab-triggers"
                  aria-selected={shortcutsSubTab === 'triggers'}
                  className={`settings-subtab-btn ${shortcutsSubTab === 'triggers' ? 'active' : ''}`}
                  onClick={() => setShortcutsSubTab('triggers')}
                >
                  <Keyboard size={13} />
                  {lang === 'de' ? 'Auslöser & Shortcuts' : 'Triggers & Shortcuts'}
                </button>
                <button
                  type="button"
                  role="tab"
                  id="shortcuts-subtab-polish"
                  aria-selected={shortcutsSubTab === 'polish'}
                  className={`settings-subtab-btn ${shortcutsSubTab === 'polish' ? 'active' : ''}`}
                  onClick={() => setShortcutsSubTab('polish')}
                >
                  <Sparkles size={13} />
                  {lang === 'de' ? 'KI-Feinschliff & Verlauf' : 'AI Polish & History'}
                  {dictations.length > 0 && <span className="mono-ts">{dictations.length}</span>}
                </button>
              </div>

              {shortcutsSubTab === 'triggers' && (
                <div className="settings-stack">
                  {/* Voice Typing Trigger & Mode Card */}
                  <section className="surface-sheet settings-card" id="voice-typing-trigger-card">
                    <h2 className="section-heading">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Mic size={15} style={{ color: 'var(--accent-terracotta)' }} />
                        {lang === 'de'
                          ? 'Voice Typing (Systemweites Diktat)'
                          : 'Voice Typing (System-Wide Dictation)'}
                      </span>
                      <button
                        type="button"
                        id="test-voice-typing-btn"
                        className={voiceTypingActive ? 'btn btn-recording' : 'mini-btn'}
                        style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                        onClick={onToggleVoiceTyping}
                      >
                        {voiceTypingActive ? <Square size={11} /> : <Mic size={11} />}
                        {voiceTypingActive ? 'Stoppen & einfügen' : 'Testen'}
                      </button>
                    </h2>

                    {/* Trigger Mode: Tap to Toggle vs Press & Hold */}
                    <div className="settings-row-split">
                      <div>
                        <strong style={{ fontSize: 12.6 }}>
                          {lang === 'de' ? 'Auslöse-Verhalten' : 'Trigger Behavior'}
                        </strong>
                        <div className="mono-ts" style={{ marginTop: 2 }}>
                          {currentTriggerMode === 'hold'
                            ? isVtDoubleTap
                              ? lang === 'de'
                                ? '2× kurz tippen und beim 2. Mal gedrückt halten — loslassen fügt ein.'
                                : 'Double-tap and hold on the 2nd press — release to insert.'
                              : lang === 'de'
                                ? 'Taste gedrückt halten zum Sprechen, loslassen fügt sofort ein (normale Kombis wie ⌥+L bleiben unberührt).'
                                : 'Hold key while speaking, release to insert immediately (normal chords stay unaffected).'
                            : isVtSingleModifier
                              ? lang === 'de'
                                ? 'Einmal kurz antippen startet, erneut antippen (oder Enter) fügt ein.'
                                : 'Tap once to start, tap again (or Enter) to insert.'
                              : lang === 'de'
                                ? 'Auslösen startet Diktat, erneut auslösen (oder Enter) fügt ein · Esc bricht ab.'
                                : 'Trigger once to start, trigger again (or Enter) to insert · Esc cancels.'}
                        </div>
                      </div>
                      <div
                        className="segmented-pill-group"
                        id="vt-trigger-mode-control"
                        role="radiogroup"
                      >
                        <button
                          type="button"
                          id="vt-mode-toggle-btn"
                          className={`segmented-pill-btn ${currentTriggerMode === 'toggle' ? 'active' : ''}`}
                          onClick={() => void handleApplyVtTriggerMode('toggle')}
                        >
                          {lang === 'de' ? 'Antippen (Start/Stopp)' : 'Tap (Toggle)'}
                        </button>
                        <button
                          type="button"
                          id="vt-mode-hold-btn"
                          className={`segmented-pill-btn ${currentTriggerMode === 'hold' ? 'active' : ''}`}
                          onClick={() => void handleApplyVtTriggerMode('hold')}
                        >
                          {lang === 'de' ? 'Gedrückt halten' : 'Press & Hold'}
                        </button>
                      </div>
                    </div>

                    {/* Dictation HUD Display Mode: Minimal (Default) vs Radial vs Detailed */}
                    <div className="settings-row-split">
                      <div>
                        <strong style={{ fontSize: 12.6 }}>
                          {lang === 'de' ? 'Diktat-Pop-up' : 'Dictation Pop-up'}
                        </strong>
                        <div className="mono-ts" style={{ marginTop: 2 }}>
                          {currentHudDetail === 'radial'
                            ? lang === 'de'
                              ? 'Radial (am Mauscursor): Zentrum = Nur Transkribieren, Ring = deine Feinschliff-Templates (Halten: Maus ziehen & loslassen · Antippen: klicken).'
                              : 'Radial (at cursor): Center = transcribe only, ring slices = your polish templates (Hold: hover & release · Tap: click).'
                            : currentHudDetail === 'detailed'
                              ? lang === 'de'
                                ? 'Detailliert: zeigt Live-Vorschau, Ziel-App, Feinschliff-Auswahl und Aktionen.'
                                : 'Detailed: shows live transcript preview, target app, polish selector, and actions.'
                              : lang === 'de'
                                ? 'Minimal (Standard): kompakter visueller Hinweis, dass das Diktat läuft.'
                                : 'Minimal (default): compact visual indicator showing that dictation is active.'}
                        </div>
                      </div>
                      <div
                        className="segmented-pill-group"
                        id="vt-hud-detail-control"
                        role="radiogroup"
                        aria-label={lang === 'de' ? 'Darstellung des Diktat-Pop-ups' : 'Dictation pop-up style'}
                      >
                        <button
                          type="button"
                          id="vt-hud-detail-minimal"
                          role="radio"
                          aria-checked={currentHudDetail === 'minimal'}
                          className={`segmented-pill-btn ${currentHudDetail === 'minimal' ? 'active' : ''}`}
                          onClick={() => void saveAiPatch({ voice_typing_hud_detail: 'minimal' })}
                        >
                          Minimal
                        </button>
                        <button
                          type="button"
                          id="vt-hud-detail-radial"
                          role="radio"
                          aria-checked={currentHudDetail === 'radial'}
                          className={`segmented-pill-btn ${currentHudDetail === 'radial' ? 'active' : ''}`}
                          onClick={() => void saveAiPatch({ voice_typing_hud_detail: 'radial' })}
                        >
                          Radial
                        </button>
                        <button
                          type="button"
                          id="vt-hud-detail-detailed"
                          role="radio"
                          aria-checked={currentHudDetail === 'detailed'}
                          className={`segmented-pill-btn ${currentHudDetail === 'detailed' ? 'active' : ''}`}
                          onClick={() => void saveAiPatch({ voice_typing_hud_detail: 'detailed' })}
                        >
                          {lang === 'de' ? 'Detailliert' : 'Detailed'}
                        </button>
                      </div>
                    </div>

                    {/* Music / Media Ducking or Muting During Dictation */}
                    <div className="settings-row-split">
                      <div>
                        <strong style={{ fontSize: 12.6 }}>
                          {lang === 'de'
                            ? 'Musik & Medien beim Diktat'
                            : 'Music & Media During Dictation'}
                        </strong>
                        <div className="mono-ts" style={{ marginTop: 2 }}>
                          {currentMediaBehavior === 'mute'
                            ? lang === 'de'
                              ? 'Schaltet die System-Ausgabe (Apple Music, Spotify, YouTube …) während des Diktats stumm und hebt Stumm danach sofort wieder auf.'
                              : 'Mutes system output (Apple Music, Spotify, YouTube…) while dictating and restores it immediately on stop.'
                            : currentMediaBehavior === 'duck'
                              ? lang === 'de'
                                ? 'Regelt Musik & Medien während des Diktats automatisch leiser (max. 15 %) und stellt die exakte Lautstärke danach sofort wieder her.'
                                : 'Automatically lowers music & media while dictating (max 15%) and restores exact volume immediately on stop.'
                              : lang === 'de'
                                ? 'System-Lautstärke bleibt beim Diktieren unverändert.'
                                : 'System output volume stays unchanged during dictation.'}
                        </div>
                      </div>
                      <div
                        className="segmented-pill-group"
                        id="vt-media-behavior-control"
                        role="radiogroup"
                        aria-label={
                          lang === 'de'
                            ? 'Musik- und Medienverhalten beim Diktat'
                            : 'Music and media behavior during dictation'
                        }
                      >
                        {(
                          [
                            ['off', lang === 'de' ? 'Aus' : 'Off'],
                            ['duck', lang === 'de' ? 'Leiser (15 %)' : 'Duck (15%)'],
                            ['mute', lang === 'de' ? 'Stumm' : 'Mute'],
                          ] as const
                        ).map(([modeKey, label]) => (
                          <button
                            key={modeKey}
                            type="button"
                            id={`vt-media-behavior-${modeKey}`}
                            role="radio"
                            aria-checked={currentMediaBehavior === modeKey}
                            className={`segmented-pill-btn ${currentMediaBehavior === modeKey ? 'active' : ''}`}
                            onClick={() =>
                              void saveAiPatch({ voice_typing_media_behavior: modeKey })
                            }
                          >
                            {label}
                          </button>
                        ))}
                      </div>
                    </div>

                    {/* Auto-Mute User in Active Meetings on Dictation Start */}
                    <div className="settings-row-split">
                      <div>
                        <strong style={{ fontSize: 12.6 }}>
                          {lang === 'de'
                            ? 'In Meetings automatisch stummschalten'
                            : 'Auto-Mute in Active Meetings'}
                        </strong>
                        <div className="mono-ts" style={{ marginTop: 2 }}>
                          {currentMeetingMute === 'during_dictation'
                            ? lang === 'de'
                              ? 'Schaltet dich in Zoom, Teams, Google Meet, Slack Huddle, FaceTime, Webex & Discord stumm (Diktat-Mikro bleibt aktiv) und hebt Stumm danach nur auf, wenn backtext dich stummgeschaltet hat.'
                              : 'Mutes you inside Zoom, Teams, Google Meet, Slack Huddle, FaceTime, Webex & Discord (dictation mic stays active) and unmutes on stop only if backtext muted you.'
                            : currentMeetingMute === 'stay_muted'
                              ? lang === 'de'
                                ? 'Schaltet dich beim Diktatstart im Meeting stumm und lässt dich nach dem Diktat sicherheitshalber stummgeschaltet.'
                                : 'Mutes you in the meeting when dictation starts and leaves you muted afterward.'
                              : lang === 'de'
                                ? 'Greift beim Diktat nicht in aktive Meeting-Apps ein.'
                                : 'Does not change mute state in active meeting apps.'}
                        </div>
                      </div>
                      <div
                        className="segmented-pill-group"
                        id="vt-meeting-mute-control"
                        role="radiogroup"
                        aria-label={
                          lang === 'de'
                            ? 'Meeting-Stummschaltung beim Diktat'
                            : 'Meeting auto-mute during dictation'
                        }
                      >
                        {(
                          [
                            ['off', lang === 'de' ? 'Aus' : 'Off'],
                            [
                              'during_dictation',
                              lang === 'de' ? 'Während Diktat' : 'During dictation',
                            ],
                            ['stay_muted', lang === 'de' ? 'Stumm bleiben' : 'Stay muted'],
                          ] as const
                        ).map(([modeKey, label]) => (
                          <button
                            key={modeKey}
                            type="button"
                            id={`vt-meeting-mute-${modeKey}`}
                            role="radio"
                            aria-checked={currentMeetingMute === modeKey}
                            className={`segmented-pill-btn ${currentMeetingMute === modeKey ? 'active' : ''}`}
                            onClick={() =>
                              void saveAiPatch({ voice_typing_meeting_mute: modeKey })
                            }
                          >
                            {label}
                          </button>
                        ))}
                      </div>
                    </div>

                    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                      <strong style={{ fontSize: 12.6 }}>
                        {lang === 'de' ? 'Auslöse-Taste / Tastenkürzel (Standard-Diktat)' : 'Trigger Key / Shortcut (Standard Dictation)'}
                      </strong>
                      <ShortcutTriggerPicker
                        id="vt-shortcut-picker"
                        lang={lang}
                        value={currentVtSpec}
                        displayLabel={telemetry.voice_typing_shortcut || '⌥⇧ D'}
                        feedback={vtFeedback}
                        onApply={handleApplyVtShortcut}
                      />
                    </div>

                    {/* Second Dictation Trigger: Screen-Context Dictation (OCR + Vision) */}
                    <div
                      id="vt-context-shortcut-section"
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                        paddingTop: 10,
                        borderTop: '1px solid var(--border-subtle)',
                      }}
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
                        <strong
                          style={{
                            fontSize: 12.6,
                            display: 'inline-flex',
                            alignItems: 'center',
                            gap: 6,
                          }}
                        >
                          <ScanEye size={14} style={{ color: 'var(--accent-terracotta)' }} />
                          {lang === 'de'
                            ? 'Kontext-Diktat (mit Screenerfassung)'
                            : 'Context Dictation (with Screen Capture)'}
                        </strong>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                          {currentVtContextSpec && onSetVoiceTypingContextShortcut && (
                            <button
                              type="button"
                              id="clear-vt-context-shortcut-btn"
                              className="mini-btn"
                              onClick={() => void handleApplyVtContextShortcut('')}
                            >
                              {lang === 'de' ? 'Deaktivieren' : 'Disable'}
                            </button>
                          )}
                          {onToggleContextVoiceTyping && (
                            <button
                              type="button"
                              id="test-context-voice-typing-btn"
                              className={voiceTypingActive ? 'btn btn-recording' : 'mini-btn'}
                              style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                              onClick={onToggleContextVoiceTyping}
                            >
                              {voiceTypingActive ? <Square size={11} /> : <ScanEye size={11} />}
                              {voiceTypingActive
                                ? lang === 'de'
                                  ? 'Stoppen & einfügen'
                                  : 'Stop & insert'
                                : lang === 'de'
                                  ? 'Testen'
                                  : 'Test'}
                            </button>
                          )}
                        </div>
                      </div>
                      <div className="mono-ts">
                        {lang === 'de'
                          ? 'Erfasst beim Diktatstart das aktive Fenster (Apple Vision OCR + Screenshot für Vision-LLMs, geschützt durch Privacy Shield) für exakte Namen, Begriffe und kontextbezogene Antworten.'
                          : 'Captures the foreground window on dictation start (Apple Vision OCR + screenshot for Vision LLMs, guarded by Privacy Shield) for accurate names, terms, and contextual replies.'}
                      </div>
                      <ShortcutTriggerPicker
                        id="vt-context-shortcut-picker"
                        lang={lang}
                        value={currentVtContextSpec}
                        displayLabel={
                          telemetry.voice_typing_context_shortcut ||
                          (currentVtContextSpec
                            ? currentVtContextSpec
                            : lang === 'de'
                              ? 'Nicht belegt'
                              : 'Not set')
                        }
                        feedback={vtContextFeedback}
                        onApply={handleApplyVtContextShortcut}
                      />
                    </div>

                    {!permissions.accessibility_granted && (
                      <div
                        className="settings-inline-callout"
                        style={{ background: 'var(--accent-ochre-soft)' }}
                      >
                        <span style={{ fontSize: 12.2 }}>
                          {lang === 'de'
                            ? 'Für Modifier-Doppelklick & Auto-Einfügen wird „Bedienungshilfen“ benötigt.'
                            : 'Accessibility permission is required for modifier triggers & auto-paste.'}
                        </span>
                        <button
                          type="button"
                          className="mini-btn active-choice"
                          onClick={() => onRequestPermission('accessibility')}
                        >
                          {lang === 'de' ? 'Freigeben' : 'Grant'}
                        </button>
                      </div>
                    )}

                    {!permissions.screen_capture_granted && (
                      <div
                        className="settings-inline-callout"
                        style={{ background: 'var(--accent-ochre-soft)' }}
                      >
                        <span style={{ fontSize: 12.2 }}>
                          {lang === 'de'
                            ? 'Für das Kontext-Diktat mit Screenerfassung wird „Bildschirmaufnahme“ benötigt.'
                            : 'Screen Recording permission is required for Screen-Context Dictation.'}
                        </span>
                        <button
                          type="button"
                          className="mini-btn active-choice"
                          onClick={() => onRequestPermission('screen')}
                        >
                          {lang === 'de' ? 'Freigeben' : 'Grant'}
                        </button>
                      </div>
                    )}
                  </section>

                  {/* Hover Assistant Shortcut Card */}
                  <section className="surface-sheet settings-card" id="hover-shortcut-card">
                    <h2 className="section-heading">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Command size={15} />
                        {lang === 'de' ? 'Hover-Assistent (Kontext-Chat)' : 'Hover Assistant (Context Chat)'}
                      </span>
                    </h2>
                    <p className="settings-section-hint">
                      {lang === 'de'
                        ? 'Öffnet den schnellen Kontext-Assistenten über allen Apps (unsichtbar bei Screen-Sharing).'
                        : 'Opens the quick context overlay above any app (hidden from screen sharing).'}
                    </p>
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                      <strong style={{ fontSize: 12.6 }}>
                        {lang === 'de' ? 'Auslöse-Taste / Tastenkürzel' : 'Trigger Key / Shortcut'}
                      </strong>
                      <ShortcutTriggerPicker
                        id="hover-shortcut-picker"
                        lang={lang}
                        value={currentHoverSpec}
                        displayLabel={telemetry.global_shortcut || '⌥ Space'}
                        feedback={shortcutFeedback}
                        onApply={handleApplyShortcut}
                      />
                    </div>
                  </section>
                </div>
              )}

              {shortcutsSubTab === 'polish' && (
                <div className="settings-stack">
                  <section className="surface-sheet settings-card" id="voice-typing-settings-card">
                    <h2 className="section-heading">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Sparkles size={15} />
                        {lang === 'de' ? 'KI-Feinschliff für Diktate' : 'AI Polish for Dictations'}
                      </span>
                      <span className="pill pill-neutral">
                        {currentPolishMode === 'off'
                          ? 'Nur Wörterbuch'
                          : currentPolishMode === 'local_ollama'
                            ? `Lokal (${aiForm.voice_typing_ollama_model || 'qwen3:4b'})`
                            : vtModelOverride
                              ? `KI-Router (${vtModelOverride})`
                              : 'KI-Router'}
                      </span>
                    </h2>

                    <div className="settings-row-split" id="voice-typing-polish-controls">
                      <div>
                        <strong style={{ fontSize: 12.6 }}>
                          {lang === 'de' ? 'Feinschliff-Engine' : 'Polish Engine'}
                        </strong>
                        <div className="mono-ts" style={{ marginTop: 2 }}>
                          {lang === 'de'
                            ? 'Glättet Füllwörter, Grammatik & Fachbegriffe vor dem Einfügen (im Radial-HUD pro Diktat über die Segmente steuerbar).'
                            : 'Cleans filler words, grammar, and glossary terms before pasting (selectable per dictation via Radial HUD slices).'}
                        </div>
                      </div>
                      <div className="segmented-pill-group">
                        {(
                          [
                            ['off', lang === 'de' ? 'Aus' : 'Off'],
                            ['local_ollama', lang === 'de' ? 'Lokal (Ollama)' : 'Local (Ollama)'],
                            ['router', lang === 'de' ? 'KI-Router' : 'AI Router'],
                          ] as const
                        ).map(([modeKey, label]) => (
                          <button
                            key={modeKey}
                            type="button"
                            id={`vt-polish-mode-${modeKey}`}
                            className={`segmented-pill-btn ${currentPolishMode === modeKey ? 'active' : ''}`}
                            onClick={() =>
                              void saveAiPatch({
                                voice_typing_ai_polish: modeKey !== 'off',
                                voice_typing_polish_mode: modeKey,
                              })
                            }
                          >
                            {label}
                          </button>
                        ))}
                      </div>
                    </div>

                    {currentPolishMode === 'local_ollama' && (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                        <label className="settings-field-label">
                          <span>Lokales Ollama-Modell</span>
                          <input
                            id="vt-ollama-model-input"
                            className="input-field"
                            style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                            value={aiForm.voice_typing_ollama_model ?? 'qwen3:4b'}
                            onChange={(e) =>
                              setAiForm({ ...aiForm, voice_typing_ollama_model: e.target.value })
                            }
                            onBlur={() =>
                              void saveAiPatch({
                                voice_typing_ollama_model: aiForm.voice_typing_ollama_model,
                              })
                            }
                            placeholder="qwen3:4b"
                          />
                        </label>
                        <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
                          {Array.from(
                            new Set([
                              ...ollamaModels.slice(0, 4),
                              'qwen3:4b',
                              'gemma3:4b',
                              'llama3.2:3b',
                            ]),
                          ).map((m) => (
                            <button
                              key={m}
                              type="button"
                              className={`mini-btn ${(aiForm.voice_typing_ollama_model ?? 'qwen3:4b') === m ? 'active-choice' : ''}`}
                              onClick={() => void saveAiPatch({ voice_typing_ollama_model: m })}
                            >
                              {m}
                            </button>
                          ))}
                        </div>
                      </div>
                    )}

                    {currentPolishMode === 'router' && (
                      <div
                        id="vt-llm-override-section"
                        style={{
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 10,
                          paddingTop: 8,
                          borderTop: '1px solid var(--border-subtle)',
                        }}
                      >
                        <div className="settings-field-grid">
                          <label className="settings-field-label">
                            <span>
                              {lang === 'de'
                                ? 'Diktat-Feinschliff Provider (unabhängig vom Chat)'
                                : 'Dictation Polish Provider (independent of Chat)'}
                            </span>
                            <select
                              id="vt-llm-provider-select"
                              className="select-field"
                              value={vtProviderOverride}
                              onChange={(e) => void handleVtProviderChange(e.target.value)}
                            >
                              <option value="">
                                {lang === 'de'
                                  ? `Wie Haupt-LLM (${aiForm.llm_provider})`
                                  : `Same as Main LLM (${aiForm.llm_provider})`}
                              </option>
                              <optgroup label={lang === 'de' ? 'Abo-Modelle (CLI)' : 'Subscriptions (CLI)'}>
                                <option value="claude_cli">Claude Abo (claude CLI)</option>
                                <option value="codex_cli">ChatGPT / Codex Abo (codex CLI)</option>
                                <option value="antigravity_cli">Antigravity Abo (agy CLI)</option>
                              </optgroup>
                              <optgroup label={lang === 'de' ? 'API-Provider' : 'API Providers'}>
                                <option value="openrouter">OpenRouter</option>
                                <option value="primalabs">PrimaLabs (Zero Data Retention)</option>
                                <option value="anthropic">Anthropic Claude (API)</option>
                                <option value="openai">OpenAI (API)</option>
                                <option value="gemini">Google Gemini (API)</option>
                              </optgroup>
                              {customEndpoints.length > 0 && (
                                <optgroup label={lang === 'de' ? 'Eigene Endpunkte' : 'Custom Endpoints'}>
                                  {customEndpoints.map((ep) => (
                                    <option key={ep.id} value={`custom:${ep.id}`}>
                                      {ep.name}
                                    </option>
                                  ))}
                                </optgroup>
                              )}
                              <optgroup label={lang === 'de' ? 'Lokal & Auto' : 'Local & Auto'}>
                                <option value="local_ollama">Lokal via Ollama</option>
                                <option value="hybrid_auto">Automatisch (Hybrid)</option>
                              </optgroup>
                            </select>
                          </label>

                          <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                            <div
                              style={{
                                display: 'flex',
                                justifyContent: 'space-between',
                                alignItems: 'center',
                              }}
                            >
                              <label
                                htmlFor="vt-llm-model-input"
                                style={{ fontSize: 12.5, fontWeight: 600 }}
                              >
                                {lang === 'de' ? 'Diktat-Feinschliff Modell' : 'Dictation Polish Model'}
                              </label>
                              {vtFetchingModels && (
                                <span className="mono-ts">{lang === 'de' ? 'Lädt…' : 'Loading…'}</span>
                              )}
                            </div>
                            <ModelCombobox
                              id="vt-llm-model-input"
                              value={vtModelOverride || aiForm.llm_model}
                              options={vtModelSuggestions}
                              loading={vtFetchingModels}
                              placeholder={
                                lang === 'de'
                                  ? 'Schnelles Modell wählen…'
                                  : 'Choose a fast model…'
                              }
                              emptyLabel={
                                lang === 'de'
                                  ? 'Kein passendes Modell gefunden'
                                  : 'No matching model found'
                              }
                              refreshLabel={lang === 'de' ? 'Aktualisieren' : 'Refresh'}
                              onChange={(nextModel) => {
                                setAiForm((prev) => ({
                                  ...prev,
                                  voice_typing_llm_provider:
                                    vtProviderOverride || vtEffectiveProvider,
                                  voice_typing_llm_model: nextModel,
                                }));
                                if (nextModel.trim()) {
                                  void saveAiPatch({
                                    voice_typing_llm_provider:
                                      vtProviderOverride || vtEffectiveProvider,
                                    voice_typing_llm_model: nextModel.trim(),
                                  });
                                }
                              }}
                              onRefresh={async () => {
                                setVtFetchingModels(true);
                                try {
                                  const list = await onFetchProviderModels(vtEffectiveProvider);
                                  setVtFetchedModels(list);
                                  setVtFetchedForProvider(vtEffectiveProvider);
                                } finally {
                                  setVtFetchingModels(false);
                                }
                              }}
                            />
                          </div>
                        </div>

                        <div className="mono-ts">
                          {lang === 'de'
                            ? 'Tipp: Das Chat-Modell kannst du jederzeit direkt im Chat-Fenster (⌘K oder Hover) unabhängig vom Diktat umstellen.'
                            : 'Tip: You can switch the Chat model independently right inside the Chat bar (⌘K or Hover) anytime.'}
                        </div>

                        <div
                          id="vt-reasoning-effort-picker"
                          style={{
                            display: 'flex',
                            alignItems: 'center',
                            justifyContent: 'space-between',
                            gap: 10,
                            flexWrap: 'wrap',
                          }}
                        >
                          <div>
                            <strong style={{ fontSize: 12.5 }}>
                              {lang === 'de'
                                ? 'Thinking-Effort (Diktat-Feinschliff)'
                                : 'Thinking Effort (Dictation Polish)'}
                            </strong>
                            <div className="mono-ts" style={{ marginTop: 2 }}>
                              {lang === 'de'
                                ? 'Für Abo-CLIs (ChatGPT/Codex, Claude, Antigravity). „Low“ hält Diktate schnell, selbst wenn im Terminal ein höheres Level aktiv ist.'
                                : 'For subscription CLIs (ChatGPT/Codex, Claude, Antigravity). “Low” keeps dictation fast even if your terminal uses a higher level.'}
                            </div>
                          </div>
                          <div
                            className="segmented-pill-group"
                            role="radiogroup"
                            aria-label={
                              lang === 'de'
                                ? 'Thinking-Effort für Diktat-Feinschliff'
                                : 'Thinking effort for dictation polish'
                            }
                          >
                            {(
                              [
                                ['default', lang === 'de' ? 'CLI-Standard' : 'CLI Default'],
                                ['low', lang === 'de' ? 'Low (schnell)' : 'Low (fast)'],
                                ['medium', 'Medium'],
                                ['high', 'High'],
                              ] as const
                            ).map(([levelKey, label]) => {
                              const currentEffort = aiForm.voice_typing_reasoning_effort || 'low';
                              const active = currentEffort === levelKey;
                              return (
                                <button
                                  key={levelKey}
                                  type="button"
                                  id={`vt-effort-${levelKey}`}
                                  role="radio"
                                  aria-checked={active}
                                  className={`segmented-pill-btn ${active ? 'active' : ''}`}
                                  onClick={() =>
                                    void saveAiPatch({ voice_typing_reasoning_effort: levelKey })
                                  }
                                >
                                  {label}
                                </button>
                              );
                            })}
                          </div>
                        </div>
                      </div>
                    )}

                    {/* Multi-template Polish Manager (powers Radial HUD slices + Detailed HUD pills) */}
                    <div
                      id="vt-polish-templates-section"
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 8,
                        paddingTop: 10,
                        borderTop: '1px solid var(--border-subtle)',
                      }}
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
                        <div>
                          <strong style={{ fontSize: 12.6 }}>
                            {lang === 'de'
                              ? 'Feinschliff-Templates (Radialmenü & Detailliert-HUD)'
                              : 'Polish Templates (Radial Menu & Detailed HUD)'}
                          </strong>
                          <div className="mono-ts" style={{ marginTop: 2 }}>
                            {lang === 'de'
                              ? 'Bis zu 6 Templates pro Ring-Seite (Zentrum = Nur Transkribieren). Per Scrollrad wählst du direkt aus — ab 7 Templates blättert das Scrollrad durch die Seiten.'
                              : 'Up to 6 templates per ring page (Center = transcribe only). Use the scroll wheel to select directly — with 7+ templates, scrolling flips pages.'}
                          </div>
                        </div>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                          {templateFeedback && (
                            <span id="vt-template-feedback" className="pill pill-sage">
                              {templateFeedback}
                            </span>
                          )}
                          <button
                            type="button"
                            id="reset-vt-templates-btn"
                            className="mini-btn"
                            style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                            onClick={() => void handleResetPolishTemplates()}
                            title={
                              lang === 'de'
                                ? 'Standard-Templates (Klar, Professionell, Stichpunkte, Englisch) wiederherstellen'
                                : 'Restore default templates (Clean, Professional, Bullets, English)'
                            }
                          >
                            <RotateCcw size={11} />
                            {lang === 'de' ? 'Standard' : 'Reset'}
                          </button>
                          <button
                            type="button"
                            id="add-vt-template-btn"
                            className="mini-btn active-choice"
                            style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                            onClick={() => {
                              setShowNewTemplateForm((prev) => !prev);
                              setEditingTemplateId(null);
                            }}
                          >
                            <Plus size={12} />
                            {lang === 'de' ? 'Neues Template' : 'New Template'}
                          </button>
                        </div>
                      </div>

                      {showNewTemplateForm && (
                        <form
                          id="new-vt-template-form"
                          onSubmit={handleAddPolishTemplate}
                          style={{
                            display: 'flex',
                            flexDirection: 'column',
                            gap: 8,
                            padding: 10,
                            borderRadius: 10,
                            background: 'var(--bg-surface-subtle)',
                            border: '1px solid var(--border-subtle)',
                          }}
                        >
                          <input
                            id="new-vt-template-name"
                            className="input-field"
                            value={newTemplateName}
                            onChange={(e) => setNewTemplateName(e.target.value)}
                            placeholder={
                              lang === 'de'
                                ? 'Name (z. B. E-Mail, Slack, KI-Prompt, Jira-Ticket)'
                                : 'Name (e.g. Email, Slack, AI Prompt, Ticket)'
                            }
                            maxLength={32}
                            required
                          />
                          <textarea
                            id="new-vt-template-prompt"
                            className="textarea-field"
                            rows={3}
                            style={{ fontSize: 12, fontFamily: 'var(--font-mono)' }}
                            value={newTemplatePrompt}
                            onChange={(e) => setNewTemplatePrompt(e.target.value)}
                            placeholder={
                              lang === 'de'
                                ? 'Prompt-Anweisung, z. B.: Formuliere das Diktat als höfliche, prägnante geschäftliche E-Mail mit Betreffzeile.'
                                : 'Prompt instruction, e.g.: Rewrite dictation as a concise, friendly Slack message.'
                            }
                            required
                          />
                          <div style={{ display: 'flex', gap: 6, justifyContent: 'flex-end' }}>
                            <button
                              type="button"
                              className="mini-btn"
                              onClick={() => {
                                setShowNewTemplateForm(false);
                                setNewTemplateName('');
                                setNewTemplatePrompt('');
                              }}
                            >
                              {lang === 'de' ? 'Abbrechen' : 'Cancel'}
                            </button>
                            <button
                              type="submit"
                              id="save-new-vt-template-btn"
                              className="mini-btn active-choice"
                              disabled={!newTemplateName.trim() || !newTemplatePrompt.trim()}
                            >
                              {lang === 'de' ? 'Template speichern' : 'Save template'}
                            </button>
                          </div>
                        </form>
                      )}

                      {polishTemplates.length === 0 ? (
                        <div className="mono-ts" style={{ padding: '6px 0' }}>
                          {lang === 'de'
                            ? 'Noch keine Feinschliff-Templates vorhanden (im Radialmenü wird nur transkribiert).'
                            : 'No polish templates configured yet (Radial HUD will transcribe only).'}
                        </div>
                      ) : (
                        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                          {polishTemplates.map((tpl, idx) => {
                            const isDefaultStyle =
                              (aiForm.voice_typing_polish_style || 'clean') === tpl.id;
                            const isEditing = editingTemplateId === tpl.id;
                            return (
                              <div
                                key={tpl.id}
                                id={`vt-template-row-${tpl.id}`}
                                className="transcript-row"
                                style={{ padding: '8px 10px' }}
                              >
                                {isEditing ? (
                                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                                    <input
                                      id="edit-vt-template-name"
                                      className="input-field"
                                      value={templateDraftName}
                                      onChange={(e) => setTemplateDraftName(e.target.value)}
                                      maxLength={32}
                                    />
                                    <textarea
                                      id="edit-vt-template-prompt"
                                      className="textarea-field"
                                      rows={3}
                                      style={{ fontSize: 12, fontFamily: 'var(--font-mono)' }}
                                      value={templateDraftPrompt}
                                      onChange={(e) => setTemplateDraftPrompt(e.target.value)}
                                    />
                                    <div
                                      style={{ display: 'flex', gap: 6, justifyContent: 'flex-end' }}
                                    >
                                      <button
                                        type="button"
                                        className="mini-btn"
                                        onClick={() => setEditingTemplateId(null)}
                                      >
                                        {lang === 'de' ? 'Abbrechen' : 'Cancel'}
                                      </button>
                                      <button
                                        type="button"
                                        id="save-edit-vt-template-btn"
                                        className="mini-btn active-choice"
                                        disabled={
                                          !templateDraftName.trim() || !templateDraftPrompt.trim()
                                        }
                                        onClick={() => void handleSaveEditedTemplate(tpl.id)}
                                      >
                                        {lang === 'de' ? 'Speichern' : 'Save'}
                                      </button>
                                    </div>
                                  </div>
                                ) : (
                                  <div
                                    className="transcript-meta"
                                    style={{ gap: 10, flexWrap: 'nowrap', alignItems: 'flex-start' }}
                                  >
                                    <div style={{ minWidth: 0, flex: 1 }}>
                                      <div
                                        style={{
                                          display: 'flex',
                                          alignItems: 'center',
                                          gap: 6,
                                          flexWrap: 'wrap',
                                        }}
                                      >
                                        <strong style={{ fontSize: 12.8 }}>{tpl.name}</strong>
                                        {isDefaultStyle && currentPolishMode !== 'off' && (
                                          <span className="pill pill-sage">
                                            <CheckCircle2 size={10} />
                                            {lang === 'de' ? 'Standard' : 'Default'}
                                          </span>
                                        )}
                                        {idx >= 8 && (
                                          <span className="pill">
                                            {lang === 'de' ? 'Nur Detailliert-HUD' : 'Detailed HUD only'}
                                          </span>
                                        )}
                                      </div>
                                      <div
                                        className="mono-ts"
                                        style={{
                                          marginTop: 2,
                                          whiteSpace: 'normal',
                                          lineHeight: 1.38,
                                        }}
                                      >
                                        {tpl.prompt}
                                      </div>
                                    </div>
                                    <div
                                      style={{
                                        display: 'flex',
                                        gap: 5,
                                        alignItems: 'center',
                                        flexShrink: 0,
                                      }}
                                    >
                                      {!isDefaultStyle && currentPolishMode !== 'off' && (
                                        <button
                                          type="button"
                                          id={`vt-polish-style-${tpl.id}`}
                                          className="mini-btn"
                                          onClick={() =>
                                            void saveAiPatch({ voice_typing_polish_style: tpl.id })
                                          }
                                        >
                                          {lang === 'de' ? 'Standard' : 'Set default'}
                                        </button>
                                      )}
                                      <button
                                        type="button"
                                        id={`edit-vt-template-${tpl.id}`}
                                        className="mini-btn"
                                        title={
                                          lang === 'de'
                                            ? 'Template bearbeiten'
                                            : 'Edit template'
                                        }
                                        aria-label={
                                          lang === 'de'
                                            ? 'Template bearbeiten'
                                            : 'Edit template'
                                        }
                                        onClick={() => {
                                          setShowNewTemplateForm(false);
                                          setEditingTemplateId(tpl.id);
                                          setTemplateDraftName(tpl.name);
                                          setTemplateDraftPrompt(tpl.prompt);
                                        }}
                                      >
                                        <Pencil size={12} />
                                      </button>
                                      <button
                                        type="button"
                                        id={`delete-vt-template-${tpl.id}`}
                                        className="mini-btn"
                                        title={
                                          lang === 'de' ? 'Template löschen' : 'Delete template'
                                        }
                                        aria-label={
                                          lang === 'de' ? 'Template löschen' : 'Delete template'
                                        }
                                        onClick={() => void handleDeletePolishTemplate(tpl.id)}
                                      >
                                        <Trash2 size={12} />
                                      </button>
                                    </div>
                                  </div>
                                )}
                              </div>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  </section>

                  <section className="surface-sheet settings-card">
                    <h2 className="section-heading">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <Mic size={15} />
                        {lang === 'de' ? 'Letzte Diktate' : 'Recent Dictations'}
                      </span>
                      <span className="mono-ts">{dictations.length}</span>
                    </h2>
                    {dictations.length === 0 ? (
                      <div style={{ fontSize: 12.5, color: 'var(--text-tertiary)' }}>
                        {lang === 'de'
                          ? 'Noch keine Diktate aufgezeichnet.'
                          : 'No dictations recorded yet.'}
                      </div>
                    ) : (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 6, maxHeight: 260, overflowY: 'auto' }}>
                        {dictations.slice(0, 10).map((d) => (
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
                            <div style={{ fontSize: 12.4 }}>{d.cleaned_text}</div>
                          </div>
                        ))}
                      </div>
                    )}
                  </section>
                </div>
              )}
            </div>
          )}

          {/* ================================================================
              PAGE 4: MEETINGS & KALENDER (Aufnahme & Ansicht | Kalender & Import)
              ================================================================ */}
          {activeTab === 'meetings' && (
            <div className="settings-stack">
              <div className="settings-subtab-bar" role="tablist">
                <button
                  type="button"
                  role="tab"
                  id="meetings-subtab-recording"
                  aria-selected={meetingsSubTab === 'recording'}
                  className={`settings-subtab-btn ${meetingsSubTab === 'recording' ? 'active' : ''}`}
                  onClick={() => setMeetingsSubTab('recording')}
                >
                  <SlidersHorizontal size={13} />
                  {lang === 'de' ? 'Aufnahme & Ansicht' : 'Recording & Layout'}
                </button>
                <button
                  type="button"
                  role="tab"
                  id="meetings-subtab-calendar"
                  aria-selected={meetingsSubTab === 'calendar'}
                  className={`settings-subtab-btn ${meetingsSubTab === 'calendar' ? 'active' : ''}`}
                  onClick={() => setMeetingsSubTab('calendar')}
                >
                  <Calendar size={13} />
                  {lang === 'de' ? 'Kalender & Granola-Import' : 'Calendar & Granola Import'}
                  {calendarFeeds.length > 0 && <span className="mono-ts">{calendarFeeds.length}</span>}
                </button>
              </div>

              {meetingsSubTab === 'recording' && (
                <section className="surface-sheet settings-card">
                  <h2 className="section-heading">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                      <SlidersHorizontal size={15} />
                      {lang === 'de' ? 'Meeting-Erkennung & Darstellung' : 'Meeting Detection & Layout'}
                    </span>
                  </h2>

                  <label className="settings-toggle-row">
                    <div>
                      <strong style={{ fontSize: 13 }}>Meetings automatisch starten & beenden</strong>
                      <div className="mono-ts" style={{ marginTop: 2 }}>
                        Erkennt aktive Calls (Teams, Zoom, Meet, FaceTime) und beendet die Aufnahme nach dem Auflegen automatisch.
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={profile.auto_record_meetings}
                      onChange={(e) =>
                        void onSaveProfile({ ...profile, auto_record_meetings: e.target.checked })
                      }
                    />
                  </label>

                  <label className="settings-toggle-row">
                    <strong style={{ fontSize: 13 }}>
                      Einwilligungs-Erinnerung bei Meeting-Start anzeigen
                    </strong>
                    <input
                      type="checkbox"
                      checked={profile.consent_reminder_enabled}
                      onChange={(e) =>
                        void onSaveProfile({
                          ...profile,
                          consent_reminder_enabled: e.target.checked,
                        })
                      }
                    />
                  </label>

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
                          onClick={() =>
                            void onSaveProfile({ ...profile, meeting_content_width: opt.id })
                          }
                        >
                          <span>{opt.label}</span>
                          <span className="mono-ts">{opt.hint}</span>
                        </button>
                      ))}
                    </div>
                  </div>
                </section>
              )}

              {meetingsSubTab === 'calendar' && (
                <div className="settings-stack">
                  <section className="surface-sheet settings-card">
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
                    <p className="settings-section-hint">
                      Vergangene Kalendertermine ohne Aufzeichnung oder Notizen werden automatisch entfernt.
                    </p>

                    {calendarFeeds.length > 0 && (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                        {calendarFeeds.map((f) => (
                          <div
                            key={f.id}
                            className="transcript-row"
                            style={{
                              flexDirection: 'row',
                              justifyContent: 'space-between',
                              alignItems: 'center',
                            }}
                          >
                            <div style={{ minWidth: 0 }}>
                              <strong>{f.name}</strong>
                              <div className="mono-ts" style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>
                                {f.ics_url}
                              </div>
                            </div>
                            <button
                              type="button"
                              className="mini-btn"
                              onClick={() => void onDeleteCalendarFeed(f.id)}
                            >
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
                      style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}
                    >
                      <input
                        className="input-field"
                        style={{ flex: '1 1 160px' }}
                        value={feedName}
                        onChange={(e) => setFeedName(e.target.value)}
                        placeholder="Kalendername (z. B. Arbeit)"
                      />
                      <input
                        className="input-field"
                        style={{ flex: '2 1 260px', fontFamily: 'var(--font-mono)', fontSize: 12 }}
                        value={feedUrl}
                        onChange={(e) => setFeedUrl(e.target.value)}
                        placeholder="https://calendar.google.com/calendar/ical/.../basic.ics"
                      />
                      <button type="submit" className="btn">
                        <Plus size={14} />
                        ICS verbinden
                      </button>
                    </form>
                  </section>

                  <section className="surface-sheet settings-card">
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 14,
                        flexWrap: 'wrap',
                      }}
                    >
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0, flex: 1 }}>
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
                        <p className="settings-section-hint">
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
                    </div>
                  </section>
                </div>
              )}
            </div>
          )}

          {/* ================================================================
              PAGE 5: AUFGABEN & KONTEXT (Kontext-Aufgaben & Auto-Abschluss)
              ================================================================ */}
          {activeTab === 'tasks' && (
            <div className="settings-stack">
              <section className="surface-sheet settings-card">
                <div className="section-heading" style={{ marginBottom: 0 }}>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                    <CheckSquare size={15} />
                    {lang === 'de'
                      ? 'Aufgaben & Kontext-Erkennung'
                      : 'Tasks & Context Detection'}
                  </span>
                  {onScanContextTasks && (
                    <button
                      type="button"
                      id="settings-scan-context-tasks-btn"
                      className="btn"
                      disabled={scanningContextTasks || !(aiForm.context_tasks_enabled ?? true)}
                      onClick={async () => {
                        setScanningContextTasks(true);
                        setContextTasksScanFeedback(null);
                        try {
                          const res = await onScanContextTasks();
                          const created =
                            typeof res === 'number'
                              ? res
                              : res && typeof res === 'object'
                                ? res.created
                                : 0;
                          const completed =
                            res && typeof res === 'object' ? res.completed : 0;
                          if (created > 0 || completed > 0) {
                            setContextTasksScanFeedback(
                              lang === 'de'
                                ? `${created} neue Aufgabe(n) · ${completed} automatisch erledigt`
                                : `${created} new task(s) · ${completed} auto-completed`,
                            );
                          } else {
                            setContextTasksScanFeedback(
                              lang === 'de'
                                ? 'Keine neuen hochkonfidenten Aufgaben gefunden'
                                : 'No new high-confidence tasks found',
                            );
                          }
                        } finally {
                          setScanningContextTasks(false);
                        }
                      }}
                    >
                      <RefreshCw
                        size={13}
                        className={scanningContextTasks ? 'spin-icon' : ''}
                      />
                      {lang === 'de' ? 'Jetzt aus Kontext prüfen' : 'Scan context now'}
                    </button>
                  )}
                </div>
                <p className="settings-section-hint">
                  {lang === 'de'
                    ? 'Erkennt hochkonfidente Zusagen und direkte Anfragen aus Mails, Chats, Tickets, Notizen und Diktaten – und kann offene Aufgaben auf Wunsch automatisch als erledigt markieren.'
                    : 'Detects high-confidence commitments and direct requests across mail, chat, issues, docs, and dictations — and can optionally mark open tasks complete automatically.'}
                </p>

                {contextTasksScanFeedback && (
                  <div className="pill pill-sage" style={{ alignSelf: 'flex-start' }}>
                    <CheckCircle2 size={12} />
                    {contextTasksScanFeedback}
                  </div>
                )}

                <label className="settings-toggle-row">
                  <div>
                    <strong style={{ fontSize: 13 }}>
                      {lang === 'de'
                        ? 'Automatische Aufgabenerkennung aktivieren'
                        : 'Enable automatic context task detection'}
                    </strong>
                    <div className="mono-ts" style={{ marginTop: 2 }}>
                      {lang === 'de'
                        ? 'Filtert Rauschen lokal vor und prüft nur relevante Signale mit wörtlichem Beleg.'
                        : 'Pre-filters noise locally and only validates high-signal snippets with verbatim quotes.'}
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    checked={aiForm.context_tasks_enabled ?? true}
                    onChange={(e) =>
                      void saveAiPatch({ context_tasks_enabled: e.target.checked })
                    }
                  />
                </label>

                <div className="settings-field-grid">
                  <label className="field-label">
                    <span>{lang === 'de' ? 'Erkennungs-Modus' : 'Detection Mode'}</span>
                    <select
                      className="input-field"
                      value={aiForm.context_tasks_mode ?? 'hybrid'}
                      disabled={!(aiForm.context_tasks_enabled ?? true)}
                      onChange={(e) =>
                        void saveAiPatch({ context_tasks_mode: e.target.value })
                      }
                    >
                      <option value="hybrid">
                        {lang === 'de'
                          ? 'Hybrid: Vorfilter + KI + Offline-Fallback'
                          : 'Hybrid: Pre-filter + AI + Offline fallback'}
                      </option>
                      <option value="offline_only">
                        {lang === 'de'
                          ? 'Nur Offline-Regeln (ohne LLM)'
                          : 'Offline rules only (no LLM)'}
                      </option>
                    </select>
                  </label>

                  <label className="field-label">
                    <span>{lang === 'de' ? 'Präzision & Schwelle' : 'Precision & Threshold'}</span>
                    <select
                      className="input-field"
                      value={aiForm.context_tasks_strictness ?? 'very_strict'}
                      disabled={!(aiForm.context_tasks_enabled ?? true)}
                      onChange={(e) =>
                        void saveAiPatch({ context_tasks_strictness: e.target.value })
                      }
                    >
                      <option value="very_strict">
                        {lang === 'de'
                          ? 'Sehr streng (≥ 88 % Konfidenz)'
                          : 'Very strict (≥ 88% confidence)'}
                      </option>
                      <option value="balanced">
                        {lang === 'de'
                          ? 'Ausgewogen (≥ 82 % Konfidenz)'
                          : 'Balanced (≥ 82% confidence)'}
                      </option>
                    </select>
                  </label>
                </div>

                <label className="settings-toggle-row">
                  <div>
                    <strong style={{ fontSize: 13 }}>
                      {lang === 'de'
                        ? 'macOS-Benachrichtigungen bei Aufgaben-Änderungen'
                        : 'macOS notifications for task updates'}
                    </strong>
                    <div className="mono-ts" style={{ marginTop: 2 }}>
                      {lang === 'de'
                        ? 'Unterbricht niemals aktive Meetings oder Diktate und fasst Hinweise mit 15-Minuten-Cooldown zusammen.'
                        : 'Never interrupts active meetings or dictation and batches notifications with a 15-minute cooldown.'}
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    checked={aiForm.context_tasks_notify ?? true}
                    disabled={!(aiForm.context_tasks_enabled ?? true)}
                    onChange={(e) =>
                      void saveAiPatch({ context_tasks_notify: e.target.checked })
                    }
                  />
                </label>

                <label className="settings-toggle-row">
                  <div>
                    <strong style={{ fontSize: 13 }}>
                      {lang === 'de'
                        ? 'Sehr sichere Treffer direkt übernehmen (≥ 94 %)'
                        : 'Auto-accept very high confidence tasks (≥ 94%)'}
                    </strong>
                    <div className="mono-ts" style={{ marginTop: 2 }}>
                      {lang === 'de'
                        ? 'Übernimmt Aufgaben ab 94 % Konfidenz direkt nach „Aufgaben“ statt zuerst als Vorschlag.'
                        : 'Places tasks with ≥ 94% confidence directly into Tasks instead of the suggestions inbox.'}
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    checked={aiForm.context_tasks_auto_accept ?? false}
                    disabled={!(aiForm.context_tasks_enabled ?? true)}
                    onChange={(e) =>
                      void saveAiPatch({ context_tasks_auto_accept: e.target.checked })
                    }
                  />
                </label>

                <label className="settings-toggle-row">
                  <div>
                    <strong style={{ fontSize: 13 }}>
                      {lang === 'de'
                        ? 'Aufgaben automatisch als erledigt markieren (Opt-in)'
                        : 'Automatically mark tasks complete from context (opt-in)'}
                    </strong>
                    <div className="mono-ts" style={{ marginTop: 2 }}>
                      {lang === 'de'
                        ? 'Schließt offene Meeting- und Kontext-Aufgaben nur bei eindeutigem Abschluss-Beleg (z. B. gesendete Mail, gemergter PR oder Diktat). Jederzeit mit einem Klick wieder öffenbar.'
                        : 'Closes open meeting and context tasks only with unambiguous completion evidence (e.g. sent email, merged PR, or dictation). Always reversible in one click.'}
                    </div>
                  </div>
                  <input
                    id="settings-context-tasks-auto-complete-toggle"
                    type="checkbox"
                    checked={aiForm.context_tasks_auto_complete ?? false}
                    disabled={!(aiForm.context_tasks_enabled ?? true)}
                    onChange={(e) =>
                      void saveAiPatch({ context_tasks_auto_complete: e.target.checked })
                    }
                  />
                </label>

                <div style={{ display: 'flex', flexDirection: 'column', gap: 6, marginTop: 4 }}>
                  <span className="mono-ts" style={{ fontWeight: 600 }}>
                    {lang === 'de' ? 'Aktive Quellen' : 'Active Sources'}
                  </span>
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                    {[
                      { id: 'email', label: 'E-Mail' },
                      { id: 'chat', label: 'Chat (Slack / Teams)' },
                      { id: 'issue', label: 'Tickets & PRs' },
                      { id: 'doc', label: lang === 'de' ? 'Notizen & Docs' : 'Notes & Docs' },
                      { id: 'dictation', label: lang === 'de' ? 'Diktate' : 'Dictations' },
                    ].map((src) => {
                      const currentSources = aiForm.context_tasks_sources ?? [
                        'email',
                        'chat',
                        'issue',
                        'doc',
                        'dictation',
                      ];
                      const checked = currentSources.includes(src.id);
                      return (
                        <label
                          key={src.id}
                          style={{
                            display: 'inline-flex',
                            alignItems: 'center',
                            gap: 6,
                            fontSize: 12.5,
                            cursor: 'pointer',
                          }}
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={!(aiForm.context_tasks_enabled ?? true)}
                            onChange={(e) => {
                              const nextSources = e.target.checked
                                ? Array.from(new Set([...currentSources, src.id]))
                                : currentSources.filter((s) => s !== src.id);
                              void saveAiPatch({ context_tasks_sources: nextSources });
                            }}
                          />
                          {src.label}
                        </label>
                      );
                    })}
                  </div>
                </div>
              </section>
            </div>
          )}

          {/* ================================================================
              PAGE 5: PRIVACY SHIELD (Littlebird-style with internal sub-tabs)
              ================================================================ */}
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

          {/* ================================================================
              PAGE 6: MCP-SERVER (Policy | Client Setup | Audit Log sub-tabs)
              ================================================================ */}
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

          {/* ================================================================
              PAGE 7: SYSTEM & UPDATES (Updates & Start | macOS Berechtigungen)
              ================================================================ */}
          {activeTab === 'system' && (
            <div className="settings-stack">
              <div className="settings-subtab-bar" role="tablist">
                <button
                  type="button"
                  role="tab"
                  id="system-subtab-updates"
                  aria-selected={systemSubTab === 'updates'}
                  className={`settings-subtab-btn ${systemSubTab === 'updates' ? 'active' : ''}`}
                  onClick={() => setSystemSubTab('updates')}
                >
                  <Download size={13} />
                  {lang === 'de' ? 'Updates & Start' : 'Updates & Startup'}
                  <span className="pill pill-sage" style={{ padding: '1px 6px', fontSize: 10 }}>
                    v{updateInfo?.current_version ?? '1.8.1'}
                  </span>
                </button>
                <button
                  type="button"
                  role="tab"
                  id="system-subtab-permissions"
                  aria-selected={systemSubTab === 'permissions'}
                  className={`settings-subtab-btn ${systemSubTab === 'permissions' ? 'active' : ''}`}
                  onClick={() => setSystemSubTab('permissions')}
                >
                  <ShieldCheck size={13} />
                  {lang === 'de' ? 'macOS Berechtigungen' : 'macOS Permissions'}
                  {missingPermCount > 0 && (
                    <span className="pill pill-ochre" style={{ padding: '1px 6px', fontSize: 10 }}>
                      {missingPermCount} offen
                    </span>
                  )}
                </button>
              </div>

              {systemSubTab === 'updates' && (
                <section className="surface-sheet settings-card">
                  <h2 className="section-heading">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                      <Download size={15} />
                      System & In-App-Updates
                    </span>
                    <span className="pill pill-sage">v{updateInfo?.current_version ?? '1.8.1'}</span>
                  </h2>

                  <label className="settings-toggle-row">
                    <strong style={{ fontSize: 13 }}>
                      {lang === 'de' ? 'Autostart beim macOS-Login' : 'Launch at macOS login'}
                    </strong>
                    <input
                      id="autostart-toggle"
                      type="checkbox"
                      checked={telemetry.autostart_enabled}
                      onChange={(e) => void onToggleAutostart(e.target.checked)}
                    />
                  </label>

                  <label className="settings-toggle-row">
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                      <strong style={{ fontSize: 13 }}>
                        {lang === 'de'
                          ? 'Aus dem Dock ausblenden (nur Menüleiste)'
                          : 'Hide Dock icon (Menubar only)'}
                      </strong>
                      <span style={{ fontSize: 11.8, color: 'var(--text-secondary)' }}>
                        {lang === 'de'
                          ? 'Entfernt backtext aus dem macOS-Dock; die App bleibt jederzeit über das Menüleisten-Icon erreichbar.'
                          : 'Removes backtext from the macOS Dock; the app stays accessible anytime from the menubar icon.'}
                      </span>
                    </div>
                    <input
                      id="hide-dock-icon-toggle"
                      type="checkbox"
                      checked={Boolean(telemetry.hide_dock_icon)}
                      onChange={(e) => void onToggleHideDockIcon?.(e.target.checked)}
                    />
                  </label>

                  <label className="settings-toggle-row">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontSize: 13 }}>
                      <Bell size={14} style={{ color: 'var(--text-secondary)' }} />
                      <strong>Bei neuen Versionen benachrichtigen</strong>
                    </span>
                    <input
                      id="notify-updates-toggle"
                      type="checkbox"
                      checked={Boolean(aiForm.notify_on_updates)}
                      onChange={(e) => void saveAiPatch({ notify_on_updates: e.target.checked })}
                    />
                  </label>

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
                            style={{
                              width: `${Math.min(100, Math.max(4, updateProgress.progress_pct))}%`,
                            }}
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

                  {onOpenSetupGuide && (
                    <div
                      className="transcript-row"
                      id="settings-setup-guide-card"
                      style={{
                        flexDirection: 'row',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        gap: 12,
                        background: 'var(--bg-surface-subtle)',
                      }}
                    >
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                        <strong style={{ fontSize: 12.8 }}>
                          {lang === 'de' ? 'Interaktiver Setup-Guide' : 'Interactive Setup Guide'}
                        </strong>
                        <span style={{ fontSize: 11.8, color: 'var(--text-secondary)' }}>
                          {lang === 'de'
                            ? 'Geführte Tour durch Berechtigungen, KI-Modelle, Voice Typing & Meetings.'
                            : 'Guided tour through permissions, AI models, Voice Typing & meetings.'}
                        </span>
                      </div>
                      <button
                        type="button"
                        id="settings-open-setup-guide-btn"
                        className="btn"
                        style={{ flexShrink: 0 }}
                        onClick={onOpenSetupGuide}
                      >
                        <Compass size={13} />
                        {lang === 'de' ? 'Guide starten' : 'Launch Guide'}
                      </button>
                    </div>
                  )}

                  {telemetry.demo_data_present && (
                    <div style={{ paddingTop: 6, borderTop: '1px solid var(--border-subtle)' }}>
                      <button type="button" className="btn" onClick={() => void onClearDemoData()}>
                        <Trash2 size={13} />
                        Beispieldaten leeren & sauber starten
                      </button>
                    </div>
                  )}
                </section>
              )}

              {systemSubTab === 'permissions' && (
                <section className="surface-sheet settings-card">
                  <h2 className="section-heading">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                      <ShieldCheck size={15} />
                      {lang === 'de' ? 'macOS Berechtigungen' : 'macOS Permissions'}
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
                      [
                        'accessibility',
                        'Bedienungshilfen (Fenster, Modifier-Shortcuts & Auto-Einfügen)',
                        permissions.accessibility_granted,
                      ],
                      [
                        'screen',
                        'Bildschirmaufnahme (System-Audio & OCR)',
                        permissions.screen_capture_granted,
                      ],
                      ['microphone', 'Mikrofon', permissions.microphone_granted],
                      ['calendar', 'Kalender (EventKit)', permissions.calendar_granted],
                    ] as const
                  ).map(([kind, label, ok]) => (
                    <div
                      key={kind}
                      className="transcript-row"
                      style={{
                        flexDirection: 'row',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                      }}
                    >
                      <strong style={{ fontSize: 12.8 }}>{label}</strong>
                      <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexShrink: 0 }}>
                        <span className={`pill ${ok ? 'pill-sage' : 'pill-ochre'}`}>
                          {ok ? 'Erteilt' : 'Ausstehend'}
                        </span>
                        {!ok && (
                          <button
                            type="button"
                            className="mini-btn active-choice"
                            onClick={() => void onRequestPermission(kind)}
                          >
                            Freigeben
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                  {!permissions.accessibility_granted &&
                    (permissions.platform.toLowerCase().includes('mac') ||
                      permissions.platform.toLowerCase().includes('darwin')) && (
                      <div
                        className="setup-guide-note"
                        style={{
                          marginTop: 10,
                          padding: '10px 12px',
                          borderRadius: 8,
                          border: '1px solid var(--border-subtle)',
                          background: 'var(--bg-surface-subtle)',
                          fontSize: 12,
                          lineHeight: 1.45,
                          color: 'var(--text-secondary)',
                        }}
                      >
                        <strong style={{ color: 'var(--text-primary)' }}>
                          {lang === 'de'
                            ? 'Hinweis für macOS Beta / 27.3:'
                            : 'macOS Beta / 27.3 note:'}
                        </strong>{' '}
                        {lang === 'de'
                          ? 'In neueren macOS-Betas trennt Apple „Gerätesteuerung & Datenzugriff“ in „System- & App-Schutz aufheben“ und „Bedienungshilfen“. Aktiviere Backtext dort explizit. Falls macOS Beta den Status verzögert aktualisiert, hilft einmaliges Aus- & Wiedereinschalten oder ein App-Neustart.'
                          : 'Recent macOS betas split Device Control & Data Access into System & App Protection Override and Accessibility. Enable Backtext there explicitly; if macOS Beta caches the old state, toggle it off & on or restart Backtext once.'}
                      </div>
                    )}
                </section>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
};
