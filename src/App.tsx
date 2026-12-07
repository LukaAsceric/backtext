import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  Calendar,
  FileText,
  Layers,
  Users,
  Sparkles,
  Sliders,
  Settings,
  Sun,
  Moon,
  Mic,
  Square,
  PanelLeftClose,
  PanelLeftOpen,
} from 'lucide-react';
import type {
  AiProviderSettings,
  BootstrapPayload,
  CalendarFeedConfig,
  CaptureStatus,
  ChatMessage,
  ChatScope,
  ChatThreadSummary,
  DaemonTelemetry,
  DictationEntry,
  GranolaImportFile,
  GranolaImportProgressPayload,
  GranolaImportResult,
  Language,
  McpGovernancePolicy,
  Meeting,
  MeetingDetail,
  MeetingFolder,
  MeetingParticipant,
  MeetingTemplate,
  MemorySearchHit,
  PermissionStatus,
  Person,
  PrivacyRule,
  PrivacyShieldState,
  ProviderTestResult,
  Recipe,
  RecordingAudioLevel,
  ScreenShareFrame,
  ScrubberPreview,
  TranscriptSegment,
  UpdateCheckResult,
  UpdateInstallProgressPayload,
  UserProfile,
  VocabularyEntry,
  VoiceTypingStatePayload,
  LearnedPreference,
  WhisperModelInfo,
} from './types';
import {
  callRpc,
  handleTitlebarMouseDown,
  isTauriRuntime,
  setNativeAutostart,
  setNativeGlobalShortcut,
  setNativeVoiceTypingShortcut,
  setNativeVoiceTypingTriggerMode,
  subscribeBacktextEvents,
  subscribeOpenMeeting,
  subscribeOpenRoute,
} from './lib/ipc';
import { t } from './lib/i18n';
import { TodayView } from './views/TodayView';
import { MeetingWorkspace } from './views/MeetingWorkspace';
import { ContextTimelineView } from './views/ContextTimelineView';
import {
  PeopleAndProjectsView,
  type ActiveContactSelection,
} from './views/PeopleAndProjectsView';
import { RecipesStudioView } from './views/RecipesStudioView';
import { PersonalizationView } from './views/PersonalizationView';
import { SettingsView, type SettingsTab } from './views/SettingsView';
import { HoverModal } from './components/HoverModal';
import { UnifiedCommandDock } from './components/UnifiedCommandDock';
import { DictationHud } from './components/DictationHud';
import { GranolaImportModal } from './components/GranolaImportModal';
import {
  SetupGuide,
  SETUP_GUIDE_DISMISSED_KEY,
  computeSetupReadiness,
  type GuideNavKey,
  type SetupGuideCloseMode,
} from './components/SetupGuide';

type NavKey =
  | 'today'
  | 'meetings'
  | 'context'
  | 'people'
  | 'recipes'
  | 'personalization'
  | 'settings';

export const App: React.FC = () => {
  const winParam =
    typeof window !== 'undefined'
      ? new URLSearchParams(window.location.search).get('window')
      : null;

  if (winParam === 'dictation') {
    return <DictationHud />;
  }

  return <MainApp isHoverStandalone={winParam === 'hover'} />;
};

const MainApp: React.FC<{ isHoverStandalone: boolean }> = ({ isHoverStandalone }) => {
  const [data, setData] = useState<BootstrapPayload | null>(null);
  const [activeNav, setActiveNav] = useState<NavKey>('today');
  const [recipesInitialTab, setRecipesInitialTab] = useState<'recipes' | 'templates'>('recipes');
  const [settingsInitialTab, setSettingsInitialTab] = useState<SettingsTab | undefined>(undefined);
  const [settingsInitialSubTab, setSettingsInitialSubTab] = useState<string | undefined>(undefined);
  const [settingsNavNonce, setSettingsNavNonce] = useState(0);
  const [granolaImportOpen, setGranolaImportOpen] = useState(false);
  const [granolaImportProgress, setGranolaImportProgress] =
    useState<GranolaImportProgressPayload | null>(null);
  const [setupGuideOpen, setSetupGuideOpen] = useState(false);
  const [setupGuideAutoChecked, setSetupGuideAutoChecked] = useState(false);
  const [navCollapsed, setNavCollapsed] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth <= 1080 : false,
  );
  const [selectedMeeting, setSelectedMeeting] = useState<MeetingDetail | null>(null);
  const [recordingLevel, setRecordingLevel] = useState<RecordingAudioLevel | null>(null);
  const [globalMessages, setGlobalMessages] = useState<ChatMessage[]>([]);
  const [chatScope, setChatScope] = useState<{ scope: ChatScope; label: string } | null>(null);
  const [dockOpen, setDockOpen] = useState(false);
  const [dockMode, setDockMode] = useState<'chat' | 'search'>('chat');
  const [dockThreads, setDockThreads] = useState<ChatThreadSummary[]>([]);
  const [workspaceThreadId, setWorkspaceThreadId] = useState<string>('global:workspace');
  const [dockThreadOverride, setDockThreadOverride] = useState<string | null>(null);
  const [scopeBroadened, setScopeBroadened] = useState(false);
  const [activeContactContext, setActiveContactContext] =
    useState<ActiveContactSelection>(null);
  const [jumpToTranscriptSignal, setJumpToTranscriptSignal] = useState<{
    segmentId: string;
    nonce: number;
  } | null>(null);
  const [switchToEnhancedNonce, setSwitchToEnhancedNonce] = useState(0);
  const [voiceTypingState, setVoiceTypingState] = useState<VoiceTypingStatePayload | null>(null);
  const vtClearTimerRef = useRef<number | null>(null);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateInstallProgressPayload | null>(null);
  const [streamingByThread, setStreamingByThread] = useState<Record<string, string>>({});
  const [hoverOpen, setHoverOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [theme, setTheme] = useState<'light' | 'dark'>(() =>
    (localStorage.getItem('backtext-theme') as 'light' | 'dark') || 'light',
  );

  // Reset temporary scope overrides smoothly when switching pages or active meeting
  useEffect(() => {
    setScopeBroadened(false);
    setDockThreadOverride(null);
    if (activeNav !== 'people') {
      setActiveContactContext(null);
    }
  }, [activeNav, selectedMeeting?.meeting.id]);

  // Auto-open the interactive Setup Guide on first run (when steps are open) or when deferred via "Später"
  useEffect(() => {
    if (!data || isHoverStandalone || setupGuideAutoChecked) return;
    setSetupGuideAutoChecked(true);
    let storedState: string | null = null;
    try {
      storedState = localStorage.getItem(SETUP_GUIDE_DISMISSED_KEY);
    } catch {
      // Ignore storage access errors in restricted contexts
    }
    if (storedState === '1') return;
    if (storedState === 'later' || computeSetupReadiness(data).openCoreCount > 0) {
      setSetupGuideOpen(true);
    }
  }, [data, isHoverStandalone, setupGuideAutoChecked]);

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem('backtext-theme', theme);
  }, [theme]);

  useEffect(() => {
    const isMacDesktop =
      isTauriRuntime() &&
      typeof navigator !== 'undefined' &&
      /mac/i.test(navigator.platform || navigator.userAgent);
    if (isMacDesktop && !isHoverStandalone) {
      document.documentElement.setAttribute('data-titlebar', 'overlay');
    } else {
      document.documentElement.removeAttribute('data-titlebar');
    }
  }, [isHoverStandalone]);

  // Auto-adapt main navigation rail on half-screen / narrow desktop windows
  useEffect(() => {
    let lastCompact = window.innerWidth <= 1080;
    const onResize = () => {
      const compact = window.innerWidth <= 1080;
      if (compact !== lastCompact) {
        lastCompact = compact;
        setNavCollapsed(compact);
      }
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  // Silent non-blocking check for GitHub Releases shortly after startup
  useEffect(() => {
    if (isHoverStandalone) return;
    const timer = window.setTimeout(() => {
      callRpc<UpdateCheckResult>('check_for_updates')
        .then((res) => setUpdateInfo(res))
        .catch(() => {});
    }, 5500);
    return () => window.clearTimeout(timer);
  }, [isHoverStandalone]);

  const refreshPermissions = useCallback(async () => {
    try {
      const perms = await callRpc<PermissionStatus>('check_permissions');
      setData((prev) => (prev ? { ...prev, permissions: perms } : prev));
    } catch {
      // ignore transient errors
    }
  }, []);

  const refreshChatThreads = useCallback(async () => {
    try {
      const list = await callRpc<ChatThreadSummary[]>('list_chat_threads', { limit: 24 });
      setDockThreads(list);
    } catch {
      // ignore
    }
  }, []);

  const refreshBootstrap = useCallback(
    async (preferredMeetingId?: string) => {
      try {
        const boot = await callRpc<BootstrapPayload>('get_bootstrap');
        setData(boot);
        const globalMsgs = await callRpc<ChatMessage[]>('get_chat_messages', {
          threadId: workspaceThreadId,
        });
        setGlobalMessages(globalMsgs);
        void refreshChatThreads();

        const targetId =
          preferredMeetingId ??
          selectedMeeting?.meeting.id ??
          boot.meetings.find((m) => m.status === 'live')?.id ??
          boot.meetings.find((m) => m.status === 'completed')?.id ??
          boot.meetings[0]?.id;
        if (targetId) {
          const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
            meetingId: targetId,
          });
          setSelectedMeeting(detail);
        } else {
          setSelectedMeeting(null);
        }
        setErrorMsg(null);
      } catch (err) {
        setErrorMsg(err instanceof Error ? err.message : String(err));
      }
    },
    [selectedMeeting?.meeting.id, workspaceThreadId, refreshChatThreads],
  );

  useEffect(() => {
    refreshBootstrap();
  }, []);

  // Auto-recheck macOS permissions whenever the user returns from System Settings
  useEffect(() => {
    const onFocus = () => {
      refreshPermissions();
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [refreshPermissions]);

  // Subscribe to live backend streaming events (Tauri EventBus / HTTP SSE)
  useEffect(() => {
    const unsub = subscribeBacktextEvents((ev) => {
      if (ev.event === 'chat_stream_delta') {
        const payload = ev.payload as {
          thread_id: string;
          delta: string;
          done: boolean;
        };
        setStreamingByThread((prev) => {
          if (payload.done) {
            const copy = { ...prev };
            delete copy[payload.thread_id];
            return copy;
          }
          return {
            ...prev,
            [payload.thread_id]: (prev[payload.thread_id] ?? '') + payload.delta,
          };
        });
      } else if (ev.event === 'recording_audio_level') {
        setRecordingLevel(ev.payload as RecordingAudioLevel);
      } else if (ev.event === 'transcript_segment_added') {
        const seg = ev.payload as TranscriptSegment;
        setSelectedMeeting((prev) => {
          if (!prev || prev.meeting.id !== seg.meeting_id) return prev;
          if (prev.transcript.some((t) => t.id === seg.id)) return prev;
          return {
            ...prev,
            meeting: {
              ...prev.meeting,
              transcript_count: prev.transcript.length + 1,
            },
            transcript: [...prev.transcript, seg],
          };
        });
        setData((prev) =>
          prev
            ? {
                ...prev,
                meetings: prev.meetings.map((m) =>
                  m.id === seg.meeting_id
                    ? { ...m, transcript_count: m.transcript_count + 1 }
                    : m,
                ),
              }
            : prev,
        );
      } else if (ev.event === 'transcript_segment_updated') {
        const seg = ev.payload as TranscriptSegment;
        setSelectedMeeting((prev) => {
          if (!prev || prev.meeting.id !== seg.meeting_id) return prev;
          const exists = prev.transcript.some((t) => t.id === seg.id);
          return {
            ...prev,
            transcript: exists
              ? prev.transcript.map((t) => (t.id === seg.id ? seg : t))
              : [...prev.transcript, seg],
          };
        });
      } else if (ev.event === 'screenshare_captured') {
        const frame = ev.payload as ScreenShareFrame;
        setSelectedMeeting((prev) => {
          if (!prev || prev.meeting.id !== frame.meeting_id) return prev;
          if (prev.screenshares.some((f) => f.id === frame.id)) return prev;
          return {
            ...prev,
            meeting: {
              ...prev.meeting,
              screenshare_count: prev.screenshares.length + 1,
            },
            screenshares: [...prev.screenshares, frame],
          };
        });
      } else if (ev.event === 'participant_updated') {
        const p = ev.payload as { meeting_id: string; participant: MeetingParticipant };
        setSelectedMeeting((prev) => {
          if (!prev || prev.meeting.id !== p.meeting_id) return prev;
          const idx = prev.meeting.participants.findIndex(
            (x) => x.speaker_label === p.participant.speaker_label,
          );
          const nextParts = [...prev.meeting.participants];
          if (idx >= 0) nextParts[idx] = p.participant;
          else nextParts.push(p.participant);
          return {
            ...prev,
            meeting: { ...prev.meeting, participants: nextParts },
          };
        });
      } else if (ev.event === 'meeting_notes_updated') {
        const p = ev.payload as { meeting_id: string; enhanced_markdown: string };
        setSelectedMeeting((prev) =>
          prev && prev.meeting.id === p.meeting_id
            ? {
                ...prev,
                meeting: { ...prev.meeting, enhanced_markdown: p.enhanced_markdown },
              }
            : prev,
        );
        setData((prev) =>
          prev
            ? {
                ...prev,
                meetings: prev.meetings.map((m) =>
                  m.id === p.meeting_id
                    ? { ...m, enhanced_markdown: p.enhanced_markdown }
                    : m,
                ),
              }
            : prev,
        );
        void callRpc<MeetingDetail | null>('get_meeting_detail', {
          meetingId: p.meeting_id,
        })
          .then((fresh) => {
            if (fresh) {
              setSelectedMeeting((prev) =>
                prev && prev.meeting.id === p.meeting_id ? fresh : prev,
              );
            }
          })
          .catch(() => {});
      } else if (ev.event === 'voice_typing_state_changed') {
        const p = ev.payload as VoiceTypingStatePayload;
        setVoiceTypingState(p);
        if (vtClearTimerRef.current !== null) {
          window.clearTimeout(vtClearTimerRef.current);
          vtClearTimerRef.current = null;
        }
        if (!p.active) {
          vtClearTimerRef.current = window.setTimeout(() => {
            vtClearTimerRef.current = null;
            setVoiceTypingState((cur) => (cur && !cur.active ? null : cur));
          }, 3400);
        }
      } else if (ev.event === 'daemon_telemetry_updated') {
        setData((prev) =>
          prev
            ? {
                ...prev,
                telemetry: ev.payload as BootstrapPayload['telemetry'],
              }
            : prev,
        );
      } else if (ev.event === 'capture_status_changed') {
        const nextStatus = ev.payload as CaptureStatus;
        if (nextStatus.mode !== 'recording_meeting') {
          setRecordingLevel(null);
        }
        setData((prev) => (prev ? { ...prev, capture_status: nextStatus } : prev));
      } else if (ev.event === 'update_install_progress') {
        setUpdateProgress(ev.payload as UpdateInstallProgressPayload);
      } else if (ev.event === 'granola_import_progress') {
        setGranolaImportProgress(ev.payload as GranolaImportProgressPayload);
      } else if (ev.event === 'model_download_progress') {
        const p = ev.payload as {
          model_id: string;
          progress_pct: number;
          installed: boolean;
        };
        const patchModel = (m: WhisperModelInfo) =>
          m.id === p.model_id
            ? {
                ...m,
                progress_pct: p.progress_pct,
                installed: p.installed,
                downloading: !p.installed && p.progress_pct < 100,
              }
            : m;
        setData((prev) =>
          prev
            ? {
                ...prev,
                whisper_models: prev.whisper_models.map(patchModel),
                nemotron_models: (prev.nemotron_models ?? []).map(patchModel),
              }
            : prev,
        );
      } else if (ev.event === 'meeting_detected') {
        const payload = ev.payload as { meeting_id?: string };
        refreshBootstrap(payload.meeting_id);
      } else if (ev.event === 'meeting_summarized') {
        const payload = ev.payload as {
          meeting_id?: string;
          executive_summary?: string;
          updated_title?: string | null;
        };
        if (payload.meeting_id && payload.updated_title) {
          const mid = payload.meeting_id;
          const nextTitle = payload.updated_title;
          setSelectedMeeting((prev) =>
            prev && prev.meeting.id === mid
              ? { ...prev, meeting: { ...prev.meeting, title: nextTitle } }
              : prev,
          );
          setData((prev) =>
            prev
              ? {
                  ...prev,
                  meetings: prev.meetings.map((m) =>
                    m.id === mid ? { ...m, title: nextTitle } : m,
                  ),
                }
              : prev,
          );
        }
        refreshBootstrap(payload.meeting_id);
      } else if (
        ev.event === 'calendar_synced' ||
        ev.event === 'context_episode_updated' ||
        ev.event === 'context_snapshot_captured'
      ) {
        refreshBootstrap();
      }
    });
    return () => {
      if (vtClearTimerRef.current !== null) {
        window.clearTimeout(vtClearTimerRef.current);
        vtClearTimerRef.current = null;
      }
      unsub();
    };
  }, [refreshBootstrap]);

  // Clicking a native macOS notification brings backtext to the front and opens that exact meeting
  useEffect(() => {
    if (isHoverStandalone) return;
    return subscribeOpenMeeting(async (meetingId) => {
      try {
        const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
          meetingId,
        });
        if (detail) {
          setSelectedMeeting(detail);
          setActiveNav('meetings');
        }
      } catch {
        setActiveNav('meetings');
      }
    });
  }, [isHoverStandalone]);

  // Clicking an update notification jumps straight to Settings -> System & Updates with live Release Notes
  useEffect(() => {
    if (isHoverStandalone) return;
    return subscribeOpenRoute(async (route) => {
      if (route === 'settings:system') {
        setSettingsInitialTab('system');
        setActiveNav('settings');
        try {
          const info = await callRpc<UpdateCheckResult>('check_for_updates');
          setUpdateInfo(info);
        } catch {
          // ignore network errors
        }
      }
    });
  }, [isHoverStandalone]);

  // In-window keyboard shortcut fallback (Alt+Space / Escape)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.altKey && e.code === 'Space') {
        e.preventDefault();
        setHoverOpen((prev) => !prev);
      } else if (e.key === 'Escape') {
        setHoverOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  if (!data) {
    return (
      <div style={{ padding: 48, fontFamily: 'var(--font-sans)' }}>
        <strong>backtext</strong> wird initialisiert…
        {errorMsg && (
          <div style={{ marginTop: 12, color: 'var(--accent-terracotta)' }}>{errorMsg}</div>
        )}
      </div>
    );
  }

  const lang: Language = data.profile.ui_language ?? 'de';
  const status: CaptureStatus = data.capture_status;
  const defaultTemplateId = data.ai_settings.default_meeting_template_id || 'general';
  const meetingContentWidth = data.profile.meeting_content_width ?? 'standard';

  // Derive active Unified Command & Chat Dock context automatically from the current screen
  const activeDockContext: {
    meetingId: string | null;
    scope?: ChatScope;
    label: string;
    isScoped: boolean;
  } = (() => {
    if (chatScope) {
      return {
        meetingId: null,
        scope: chatScope.scope,
        label: chatScope.label,
        isScoped: true,
      };
    }
    if (!scopeBroadened && activeNav === 'meetings' && selectedMeeting) {
      const shortTitle =
        selectedMeeting.meeting.title.length > 36
          ? `${selectedMeeting.meeting.title.slice(0, 35)}…`
          : selectedMeeting.meeting.title;
      return {
        meetingId: selectedMeeting.meeting.id,
        label: shortTitle,
        isScoped: true,
      };
    }
    if (!scopeBroadened && activeNav === 'people' && activeContactContext) {
      if (activeContactContext.kind === 'person') {
        return {
          meetingId: null,
          scope: { person_id: activeContactContext.person.id },
          label: activeContactContext.person.full_name,
          isScoped: true,
        };
      }
      if (activeContactContext.meetingIds.length > 0) {
        return {
          meetingId: null,
          scope: { meeting_ids: activeContactContext.meetingIds },
          label: activeContactContext.name,
          isScoped: true,
        };
      }
    }
    return {
      meetingId: null,
      label: lang === 'de' ? 'Gesamter Workspace' : 'Entire Workspace',
      isScoped: false,
    };
  })();

  const useMeetingThread =
    Boolean(activeDockContext.meetingId) &&
    !dockThreadOverride &&
    !chatScope;
  const activeDockThreadId = useMeetingThread
    ? `meeting:${activeDockContext.meetingId}`
    : (dockThreadOverride ?? workspaceThreadId);
  const dockMessages = useMeetingThread
    ? (selectedMeeting?.chat_messages ?? [])
    : globalMessages;
  const dockStreamText = streamingByThread[activeDockThreadId] ?? null;
  const globalStreamText = streamingByThread[workspaceThreadId] ?? null;

  const handleGuideNavigate = (
    nav: GuideNavKey,
    settingsTab?: SettingsTab,
    settingsSubTab?: string,
  ) => {
    if (nav === 'settings') {
      if (settingsTab) setSettingsInitialTab(settingsTab);
      setSettingsInitialSubTab(settingsSubTab);
      setSettingsNavNonce((n) => n + 1);
    }
    setActiveNav(nav);
  };

  const handlePause = async (minutes: number | null) => {
    const next = await callRpc<CaptureStatus>('set_capture_pause', { minutes });
    setData((prev) => (prev ? { ...prev, capture_status: next } : prev));
  };

  const handleStartAdhocMeeting = async () => {
    setBusy(true);
    try {
      const nowLabel = new Date().toLocaleTimeString(lang === 'de' ? 'de-DE' : 'en-US', {
        hour: '2-digit',
        minute: '2-digit',
      });
      const detail = await callRpc<MeetingDetail>('start_live_meeting', {
        title: lang === 'de' ? `Neues Meeting (${nowLabel})` : `New Meeting (${nowLabel})`,
        detectedApp: '',
      });
      setSelectedMeeting(detail);
      setActiveNav('meetings');
      setNavCollapsed(true);
      await refreshBootstrap(detail.meeting.id);
    } finally {
      setBusy(false);
    }
  };

  const handleStartScheduledMeeting = async (meetingId: string) => {
    setBusy(true);
    try {
      const detail = await callRpc<MeetingDetail>('start_live_meeting', {
        existingMeetingId: meetingId,
      });
      setSelectedMeeting(detail);
      setActiveNav('meetings');
      setNavCollapsed(true);
      await refreshBootstrap(detail.meeting.id);
    } finally {
      setBusy(false);
    }
  };

  const handleSetDefaultTemplate = async (templateId: string) => {
    const ai_settings = await callRpc<AiProviderSettings>('save_ai_settings', {
      settings: { ...data.ai_settings, default_meeting_template_id: templateId },
    });
    setData((prev) => (prev ? { ...prev, ai_settings } : prev));
  };

  const handleResetTemplate = async (id: string) => {
    const templates = await callRpc<MeetingTemplate[]>('reset_meeting_template', { id });
    setData((prev) => (prev ? { ...prev, templates } : prev));
  };

  const handleRunGlobalChat = async (input: string, recipeSlug?: string) => {
    setBusy(true);
    try {
      await callRpc<ChatMessage>('run_chat_or_recipe', {
        input,
        recipeSlug,
        threadId: workspaceThreadId,
        scope: chatScope?.scope,
      });
      const updated = await callRpc<ChatMessage[]>('get_chat_messages', {
        threadId: workspaceThreadId,
      });
      setGlobalMessages(updated);
      await refreshChatThreads();
      await refreshBootstrap();
    } finally {
      setBusy(false);
    }
  };

  const handleRunUnifiedChat = async (input: string, recipeSlug?: string) => {
    setBusy(true);
    try {
      const targetMeetingId = activeDockContext.meetingId ?? undefined;
      const targetThreadId = activeDockThreadId;
      await callRpc<ChatMessage>('run_chat_or_recipe', {
        meetingId: targetMeetingId,
        input,
        recipeSlug,
        scope: activeDockContext.scope,
        threadId: targetThreadId,
      });
      if (targetMeetingId && useMeetingThread) {
        await refreshBootstrap(targetMeetingId);
      } else {
        const updated = await callRpc<ChatMessage[]>('get_chat_messages', {
          threadId: targetThreadId,
        });
        setGlobalMessages(updated);
        await refreshBootstrap(targetMeetingId);
      }
      await refreshChatThreads();
    } finally {
      setBusy(false);
    }
  };

  const handleSelectDockThread = async (threadId: string) => {
    const chosen = dockThreads.find((th) => th.thread_id === threadId);
    if (chosen?.meeting_id) {
      const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
        meetingId: chosen.meeting_id,
      });
      if (detail) {
        setSelectedMeeting(detail);
        setChatScope(null);
        setScopeBroadened(false);
        setDockThreadOverride(null);
        setActiveNav('meetings');
      }
      return;
    }
    const msgs = await callRpc<ChatMessage[]>('get_chat_messages', { threadId });
    setWorkspaceThreadId(threadId);
    setDockThreadOverride(threadId);
    setGlobalMessages(msgs);
    setChatScope(null);
    setScopeBroadened(true);
  };

  const handleNewDockThread = () => {
    const freshId = `chat:${Date.now()}_${Math.random().toString(36).slice(2, 7)}`;
    setWorkspaceThreadId(freshId);
    setDockThreadOverride(freshId);
    setGlobalMessages([]);
  };

  const handleDeleteDockThread = async (threadId: string) => {
    const nextThreads = await callRpc<ChatThreadSummary[]>('delete_chat_thread', {
      threadId,
    });
    setDockThreads(nextThreads);
    if (workspaceThreadId === threadId || dockThreadOverride === threadId) {
      setWorkspaceThreadId('global:workspace');
      setDockThreadOverride(null);
      const msgs = await callRpc<ChatMessage[]>('get_chat_messages', {
        threadId: 'global:workspace',
      });
      setGlobalMessages(msgs);
    }
  };

  const handleToggleSystemVoiceTyping = async () => {
    const res = await callRpc<{
      active: boolean;
      entry?: DictationEntry;
      dictations?: DictationEntry[];
    }>('toggle_voice_typing', { mode: 'system' });
    if (res.dictations) {
      setData((prev) => (prev ? { ...prev, dictations: res.dictations! } : prev));
    }
    setVoiceTypingState((prev) =>
      res.active
        ? {
            active: true,
            mode: 'system',
            status: lang === 'de' ? 'Voice Typing hört zu…' : 'Voice Typing listening…',
            text: null,
            target_app: null,
          }
        : res.entry
          ? {
              active: false,
              mode: 'system',
              status: res.entry.pasted
                ? `In ${res.entry.target_app} eingefügt`
                : 'Diktat gespeichert',
              text: res.entry.cleaned_text,
              target_app: res.entry.target_app,
            }
          : prev,
    );
  };

  if (isHoverStandalone) {
    return (
      <HoverModal
        open
        standaloneWindow
        lang={lang}
        frontSnapshot={data.snapshots[0]}
        recipes={data.recipes}
        messages={globalMessages}
        streamingText={globalStreamText}
        busy={busy}
        onClose={() => {}}
        onExecute={handleRunGlobalChat}
      />
    );
  }

  return (
    <div className={`app-shell ${navCollapsed ? 'nav-collapsed' : ''}`}>
      {/* Full-width unobscured top-edge macOS Overlay Titlebar drag bar (clear of traffic lights) */}
      <div
        id="window-top-drag-bar"
        className="window-top-drag-bar"
        data-tauri-drag-region
        onMouseDown={handleTitlebarMouseDown}
      />

      {/* Left Navigation Rail (Smoothly Collapsible to 72px Icon-Rail, aligned with macOS traffic lights) */}
      <aside className={`sidebar ${navCollapsed ? 'collapsed' : ''}`}>
        {/* Integrated macOS Overlay Titlebar Drag Strip */}
        <div
          className="sidebar-titlebar-drag"
          data-tauri-drag-region
          onMouseDown={handleTitlebarMouseDown}
        />

        <div
          className="brand-row"
          data-tauri-drag-region
          onMouseDown={handleTitlebarMouseDown}
        >
          <div className="brand-mark" title="backtext">
            <span className="brand-glyph">bt</span>
            <span className="brand-text">backtext</span>
          </div>
          <div className="brand-actions">
            <button
              type="button"
              id="toggle-main-sidebar-btn"
              className="mini-btn"
              onClick={() => setNavCollapsed((v) => !v)}
              title={
                navCollapsed
                  ? lang === 'de'
                    ? 'Hauptmenü ausklappen'
                    : 'Expand sidebar'
                  : lang === 'de'
                    ? 'Hauptmenü einklappen'
                    : 'Collapse sidebar'
              }
            >
              {navCollapsed ? <PanelLeftOpen size={12} /> : <PanelLeftClose size={12} />}
            </button>
            <button
              type="button"
              id="theme-toggle-btn"
              className="mini-btn brand-theme-btn"
              onClick={() => setTheme((prev) => (prev === 'light' ? 'dark' : 'light'))}
              title="Theme wechseln"
            >
              {theme === 'light' ? <Moon size={12} /> : <Sun size={12} />}
            </button>
          </div>
        </div>

        {/* Compact Status Dot when Sidebar is Collapsed to Icon-Rail */}
        <button
          type="button"
          className="sidebar-collapsed-status"
          onClick={() => setNavCollapsed(false)}
          title={
            status.mode === 'recording_meeting'
              ? `${t(lang, 'statusRecording')} — Klicken zum Aufklappen`
              : status.mode === 'paused'
                ? `${t(lang, 'statusPaused')} — Klicken zum Aufklappen`
                : `${t(lang, 'statusActive')} (MCP :${data.mcp_policy.http_port})`
          }
        >
          <span
            className={`status-dot ${
              status.mode === 'recording_meeting'
                ? 'recording'
                : status.mode === 'paused'
                  ? 'paused'
                  : 'active'
            }`}
          />
        </button>

        {/* Littlebird-inspired Live Context & Pause Control Pill (Fixed-width clipper prevents button squish during expand!) */}
        <div className="status-box-clip">
          <div className="status-box">
            <div className="status-indicator-row">
              <div className="status-dot-label">
                <span
                  className={`status-dot ${
                    status.mode === 'recording_meeting'
                      ? 'recording'
                      : status.mode === 'paused'
                        ? 'paused'
                        : 'active'
                  }`}
                />
                <span>
                  {status.mode === 'recording_meeting'
                    ? t(lang, 'statusRecording')
                    : status.mode === 'paused'
                      ? t(lang, 'statusPaused')
                      : t(lang, 'statusActive')}
                </span>
              </div>

              {status.mode === 'paused' ? (
                <button
                  type="button"
                  id="toggle-capture-pause-btn"
                  className="mini-btn active-choice"
                  onClick={() => handlePause(null)}
                >
                  {t(lang, 'resume')}
                </button>
              ) : (
                <button
                  type="button"
                  id="toggle-capture-pause-btn"
                  className="mini-btn"
                  onClick={() => handlePause(0)}
                >
                  Pause
                </button>
              )}
            </div>
          </div>
        </div>

        <div className="nav-section-label">{t(lang, 'navWorkspace')}</div>
        <nav className="nav-list">
          <button
            type="button"
            id="nav-today"
            title={t(lang, 'today')}
            className={`nav-item ${activeNav === 'today' ? 'selected' : ''}`}
            onClick={() => setActiveNav('today')}
          >
            <span className="nav-item-left">
              <Calendar size={15} />
              <span className="nav-label-text">{t(lang, 'today')}</span>
            </span>
          </button>

          <button
            type="button"
            id="nav-meetings"
            title={t(lang, 'meetings')}
            className={`nav-item ${activeNav === 'meetings' ? 'selected' : ''}`}
            onClick={() => setActiveNav('meetings')}
          >
            <span className="nav-item-left">
              <FileText size={15} />
              <span className="nav-label-text">{t(lang, 'meetings')}</span>
            </span>
            <span className="nav-badge">{data.meetings.length}</span>
          </button>

          <button
            type="button"
            id="nav-context"
            title={t(lang, 'context')}
            className={`nav-item ${activeNav === 'context' ? 'selected' : ''}`}
            onClick={() => setActiveNav('context')}
          >
            <span className="nav-item-left">
              <Layers size={15} />
              <span className="nav-label-text">{t(lang, 'context')}</span>
            </span>
            <span className="nav-badge">{data.episodes.length}</span>
          </button>

          <button
            type="button"
            id="nav-people"
            title={t(lang, 'people')}
            className={`nav-item ${activeNav === 'people' ? 'selected' : ''}`}
            onClick={() => setActiveNav('people')}
          >
            <span className="nav-item-left">
              <Users size={15} />
              <span className="nav-label-text">{t(lang, 'people')}</span>
            </span>
            <span className="nav-badge">{data.persons.length}</span>
          </button>
        </nav>

        <div className="nav-section-label">{t(lang, 'navSystem')}</div>
        <nav className="nav-list">
          <button
            type="button"
            id="nav-recipes"
            title={t(lang, 'recipes')}
            className={`nav-item ${activeNav === 'recipes' ? 'selected' : ''}`}
            onClick={() => {
              setRecipesInitialTab('recipes');
              setActiveNav('recipes');
            }}
          >
            <span className="nav-item-left">
              <Sparkles size={15} />
              <span className="nav-label-text">{t(lang, 'recipes')}</span>
            </span>
            <span className="nav-badge">{data.recipes.length + (data.templates?.length ?? 0)}</span>
          </button>

          <button
            type="button"
            id="nav-personalization"
            title={t(lang, 'personalization')}
            className={`nav-item ${activeNav === 'personalization' ? 'selected' : ''}`}
            onClick={() => setActiveNav('personalization')}
          >
            <span className="nav-item-left">
              <Sliders size={15} />
              <span className="nav-label-text">{t(lang, 'personalization')}</span>
            </span>
            <span className="nav-badge">{lang.toUpperCase()}</span>
          </button>
        </nav>

        <div className="sidebar-footer">
          <button
            type="button"
            id="nav-settings"
            title={
              updateInfo?.update_available
                ? `${t(lang, 'settings')} · Update v${updateInfo.latest_version} verfügbar`
                : t(lang, 'settings')
            }
            className={`nav-item sidebar-settings-btn ${activeNav === 'settings' ? 'selected' : ''}`}
            onClick={() => setActiveNav('settings')}
          >
            <span className="nav-item-left">
              <Settings size={15} />
              <span className="nav-label-text">{t(lang, 'settings')}</span>
            </span>
            {updateInfo?.update_available && (
              <span className="nav-badge" style={{ background: 'var(--accent-sage)', color: '#fff' }}>
                v{updateInfo.latest_version}
              </span>
            )}
          </button>
        </div>
      </aside>

      {/* Main View Canvas */}
      <main className={activeNav === 'meetings' ? 'workspace-main workspace-main-flush' : 'workspace-main'}>
        {activeNav === 'today' && (
          <TodayView
            lang={lang}
            currentUserName={data.profile.display_name}
            permissions={data.permissions}
            telemetry={data.telemetry}
            meetings={data.meetings}
            episodes={data.episodes}
            onStartAdhocMeeting={handleStartAdhocMeeting}
            onStartScheduledMeeting={handleStartScheduledMeeting}
            onOpenMeeting={async (id) => {
              const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
                meetingId: id,
              });
              setSelectedMeeting(detail);
              setActiveNav('meetings');
            }}
            onToggleActionItem={async (meetingId, actionId) => {
              const detail = await callRpc<MeetingDetail>('toggle_action_item', {
                meetingId,
                actionId,
              });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      meetings: prev.meetings.map((m) =>
                        m.id === meetingId ? detail.meeting : m,
                      ),
                    }
                  : prev,
              );
              if (selectedMeeting?.meeting.id === meetingId) {
                setSelectedMeeting(detail);
              }
            }}
            onOpenContext={() => setActiveNav('context')}
            onRequestPermission={async (kind) => {
              const updated = await callRpc<PermissionStatus>('request_permission', { kind });
              setData((prev) => (prev ? { ...prev, permissions: updated } : prev));
            }}
            onRefreshPermissions={refreshPermissions}
            onClearDemoData={async () => {
              await callRpc('clear_demo_data');
              await refreshBootstrap();
            }}
            onSyncCalendars={async () => {
              await callRpc('sync_calendars');
              await refreshBootstrap();
            }}
          />
        )}

        {activeNav === 'meetings' && (
          <MeetingWorkspace
            lang={lang}
            platform={data.permissions.platform}
            contentWidth={meetingContentWidth}
            meetings={data.meetings}
            templates={data.templates ?? []}
            defaultTemplateId={defaultTemplateId}
            folders={data.folders ?? []}
            persons={data.persons}
            selectedDetail={selectedMeeting}
            recordingLevel={recordingLevel}
            jumpToTranscriptSignal={jumpToTranscriptSignal}
            switchToEnhancedNonce={switchToEnhancedNonce}
            busy={busy}
            navCollapsed={navCollapsed}
            onSetNavCollapsed={setNavCollapsed}
            onSelectMeeting={async (id) => {
              const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
                meetingId: id,
              });
              setSelectedMeeting(detail);
            }}
            onStartAdhocMeeting={handleStartAdhocMeeting}
            onStartScheduledMeeting={handleStartScheduledMeeting}
            onDeleteMeeting={async (meetingId) => {
              const prevMeetings = data.meetings;
              const prevSelected = selectedMeeting;
              const remaining = prevMeetings.filter((m) => m.id !== meetingId);
              const deletingSelected = prevSelected?.meeting.id === meetingId;

              setData((prev) => (prev ? { ...prev, meetings: remaining } : prev));
              if (deletingSelected) {
                setSelectedMeeting(null);
              }

              try {
                const res = await callRpc<{ deleted: boolean; meetings: Meeting[] }>(
                  'delete_meeting',
                  { meetingId },
                );
                setData((prev) => (prev ? { ...prev, meetings: res.meetings } : prev));
                if (deletingSelected) {
                  const nextId = res.meetings[0]?.id;
                  if (nextId) {
                    const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
                      meetingId: nextId,
                    });
                    setSelectedMeeting(detail);
                  } else {
                    setSelectedMeeting(null);
                  }
                }
              } catch (err) {
                setData((prev) => (prev ? { ...prev, meetings: prevMeetings } : prev));
                if (deletingSelected) {
                  setSelectedMeeting(prevSelected);
                }
                setErrorMsg(err instanceof Error ? err.message : String(err));
              }
            }}
            onRenameMeeting={async (meetingId, title) => {
              const detail = await callRpc<MeetingDetail | null>('update_meeting_title', {
                meetingId,
                title,
              });
              if (detail) {
                setSelectedMeeting(detail);
                setData((prev) =>
                  prev
                    ? {
                        ...prev,
                        meetings: prev.meetings.map((m) =>
                          m.id === meetingId ? { ...m, title: detail.meeting.title } : m,
                        ),
                      }
                    : prev,
                );
              }
            }}
            onSimulateLiveStep={async (meetingId) => {
              setBusy(true);
              try {
                const detail = await callRpc<MeetingDetail>('simulate_live_meeting_activity', {
                  meetingId,
                });
                setSelectedMeeting(detail);
                await refreshBootstrap(meetingId);
              } finally {
                setBusy(false);
              }
            }}
            onStopMeeting={async (meetingId) => {
              setBusy(true);
              try {
                const detail = await callRpc<MeetingDetail>('stop_and_summarize_meeting', {
                  meetingId,
                });
                setSelectedMeeting(detail);
                setRecordingLevel(null);
                await refreshBootstrap(meetingId);
              } finally {
                setBusy(false);
              }
            }}
            onSaveUserNotes={async (meetingId, rawNotes) => {
              await callRpc('update_meeting_notes', { meetingId, rawNotes });
              setSelectedMeeting((prev) =>
                prev && prev.meeting.id === meetingId
                  ? { ...prev, meeting: { ...prev.meeting, raw_user_notes: rawNotes } }
                  : prev,
              );
            }}
            onSaveEnhancedNotes={async (meetingId, enhancedMarkdown) => {
              const detail = await callRpc<MeetingDetail | null>('update_meeting_enhanced_notes', {
                meetingId,
                enhancedMarkdown,
              });
              if (detail) {
                setSelectedMeeting(detail);
              }
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      meetings: prev.meetings.map((m) =>
                        m.id === meetingId ? { ...m, enhanced_markdown: enhancedMarkdown } : m,
                      ),
                    }
                  : prev,
              );
            }}
            onRestoreNoteRevision={async (meetingId, revisionId) => {
              setBusy(true);
              try {
                const detail = await callRpc<MeetingDetail | null>('restore_meeting_note_revision', {
                  meetingId,
                  revisionId,
                });
                if (detail) {
                  setSelectedMeeting(detail);
                  setData((prev) =>
                    prev
                      ? {
                          ...prev,
                          meetings: prev.meetings.map((m) =>
                            m.id === meetingId ? detail.meeting : m,
                          ),
                        }
                      : prev,
                  );
                }
              } finally {
                setBusy(false);
              }
            }}
            onEnhanceMeeting={async (meetingId) => {
              setBusy(true);
              try {
                await callRpc('enhance_meeting', { meetingId });
                await refreshBootstrap(meetingId);
              } finally {
                setBusy(false);
              }
            }}
            onSetMeetingTemplate={async (meetingId, templateId, regenerate) => {
              setBusy(true);
              try {
                const res = await callRpc<{ detail: MeetingDetail | null; meetings: Meeting[] }>(
                  'set_meeting_template',
                  { meetingId, templateId, regenerate },
                );
                if (res.detail) setSelectedMeeting(res.detail);
                setData((prev) => (prev ? { ...prev, meetings: res.meetings } : prev));
              } finally {
                setBusy(false);
              }
            }}
            onSaveTemplate={async (template) => {
              const templates = await callRpc<MeetingTemplate[]>('save_meeting_template', {
                template,
              });
              setData((prev) => (prev ? { ...prev, templates } : prev));
            }}
            onDeleteTemplate={async (id) => {
              const templates = await callRpc<MeetingTemplate[]>('delete_meeting_template', { id });
              setData((prev) => (prev ? { ...prev, templates } : prev));
            }}
            onResetTemplate={handleResetTemplate}
            onSetDefaultTemplate={handleSetDefaultTemplate}
            onOpenTemplateManager={() => {
              setRecipesInitialTab('templates');
              setActiveNav('recipes');
            }}
            onSaveFolder={async (folder) => {
              const folders = await callRpc<MeetingFolder[]>('save_meeting_folder', { folder });
              setData((prev) => (prev ? { ...prev, folders } : prev));
            }}
            onDeleteFolder={async (id) => {
              const res = await callRpc<{ folders: MeetingFolder[]; meetings: Meeting[] }>(
                'delete_meeting_folder',
                { id },
              );
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
            }}
            onSetMeetingFolders={async (meetingId, folderIds) => {
              const res = await callRpc<{
                detail: MeetingDetail | null;
                folders: MeetingFolder[];
                meetings: Meeting[];
              }>('set_meeting_folders', { meetingId, folderIds });
              if (res.detail) setSelectedMeeting(res.detail);
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
            }}
            onAddMeetingsToFolder={async (meetingIds, folderId) => {
              const res = await callRpc<{ folders: MeetingFolder[]; meetings: Meeting[] }>(
                'add_meetings_to_folder',
                { meetingIds, folderId },
              );
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
            }}
            onAddSeriesAutoFolder={async (folderId, seriesKey) => {
              const res = await callRpc<{ folders: MeetingFolder[]; meetings: Meeting[] }>(
                'add_series_auto_folder',
                { folderId, seriesKey },
              );
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
              if (selectedMeeting) {
                const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
                  meetingId: selectedMeeting.meeting.id,
                });
                if (detail) setSelectedMeeting(detail);
              }
            }}
            onStartScopedChat={(scope, label) => {
              setChatScope({ scope, label });
              setScopeBroadened(false);
              setDockMode('chat');
              setDockOpen(true);
            }}
            onToggleActionItem={async (meetingId, actionId) => {
              const detail = await callRpc<MeetingDetail>('toggle_action_item', {
                meetingId,
                actionId,
              });
              setSelectedMeeting(detail);
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      meetings: prev.meetings.map((m) =>
                        m.id === meetingId ? detail.meeting : m,
                      ),
                    }
                  : prev,
              );
            }}
            onAssignSpeaker={async (meetingId, speakerLabel, personName, email, company) => {
              const detail = await callRpc<MeetingDetail>('assign_speaker', {
                meetingId,
                speakerLabel,
                personName,
                email,
                company,
              });
              setSelectedMeeting(detail);
              await refreshBootstrap(meetingId);
            }}
            onMergeSpeakers={async (meetingId, sourceSpeakerLabel, targetSpeakerLabel) => {
              const res = await callRpc<{ detail: MeetingDetail | null; persons: Person[] }>(
                'merge_meeting_speakers',
                { meetingId, sourceSpeakerLabel, targetSpeakerLabel },
              );
              if (res.detail) {
                setSelectedMeeting(res.detail);
              }
              setData((prev) => (prev ? { ...prev, persons: res.persons } : prev));
              await refreshBootstrap(meetingId);
            }}
            onUndoSpeakerMerge={async (meetingId, mergeId) => {
              const res = await callRpc<{ detail: MeetingDetail | null; persons: Person[] }>(
                'undo_speaker_merge',
                { meetingId, mergeId },
              );
              if (res.detail) {
                setSelectedMeeting(res.detail);
              }
              setData((prev) => (prev ? { ...prev, persons: res.persons } : prev));
              await refreshBootstrap(meetingId);
            }}
            onReassignTranscriptSegments={async (meetingId, segmentIds, opts) => {
              const res = await callRpc<{ detail: MeetingDetail | null; persons: Person[] }>(
                'reassign_transcript_segments_speaker',
                {
                  meetingId,
                  segmentIds,
                  personName: opts.personName,
                  email: opts.email,
                  company: opts.company,
                  targetSpeakerLabel: opts.targetSpeakerLabel,
                },
              );
              if (res.detail) {
                setSelectedMeeting(res.detail);
              }
              setData((prev) => (prev ? { ...prev, persons: res.persons } : prev));
              await refreshBootstrap(meetingId);
            }}
            onCaptureScreenShare={async (meetingId) => {
              const res = await callRpc<{ captured: boolean; detail: MeetingDetail | null }>(
                'capture_meeting_screenshare',
                { meetingId },
              );
              if (res.detail) {
                setSelectedMeeting(res.detail);
              }
              return res.captured;
            }}
            onAddParticipant={async (meetingId, displayName, email, personId, company) => {
              const res = await callRpc<{ detail: MeetingDetail | null; persons: Person[] }>(
                'add_meeting_participant',
                { meetingId, displayName, email, personId, company },
              );
              if (res.detail) {
                setSelectedMeeting(res.detail);
              }
              setData((prev) => (prev ? { ...prev, persons: res.persons } : prev));
            }}
            onRemoveParticipant={async (meetingId, speakerLabel) => {
              const detail = await callRpc<MeetingDetail | null>('remove_meeting_participant', {
                meetingId,
                speakerLabel,
              });
              if (detail) {
                setSelectedMeeting(detail);
              }
            }}
            onOpenSettings={() => setActiveNav('settings')}
            onOpenGranolaImport={() => setGranolaImportOpen(true)}
          />
        )}

        {activeNav === 'context' && (
          <ContextTimelineView
            lang={lang}
            captureStatus={status}
            telemetry={data.telemetry}
            permissions={data.permissions}
            episodes={data.episodes}
            snapshots={data.snapshots}
            clipboard={data.clipboard}
            onRefresh={() => refreshBootstrap()}
            onOpenSettings={() => setActiveNav('settings')}
            onPurgeRecent={async (minutes) => {
              await callRpc('purge_recent_context', { minutes });
              await refreshBootstrap();
            }}
            onCaptureSample={async (appName, windowTitle, browserUrl, visibleText, clipboardText) => {
              const res = await callRpc('capture_ambient_sample', {
                appName,
                windowTitle,
                browserUrl,
                visibleText,
                clipboardText,
              });
              await refreshBootstrap();
              return res;
            }}
            onPreviewScrubber={(appName, windowTitle, browserUrl, rawText) =>
              callRpc<ScrubberPreview>('preview_privacy_filter', {
                appName,
                windowTitle,
                browserUrl,
                rawText,
              })
            }
          />
        )}

        {activeNav === 'people' && (
          <PeopleAndProjectsView
            lang={lang}
            persons={data.persons}
            meetings={data.meetings}
            onUpsertPerson={async (input) => {
              const persons = await callRpc<Person[]>('upsert_person', {
                id: input.id,
                fullName: input.fullName,
                email: input.email,
                company: input.company,
                roleNotes: input.roleNotes,
              });
              setData((prev) => (prev ? { ...prev, persons } : prev));
            }}
            onDeletePerson={async (personId) => {
              const persons = await callRpc<Person[]>('delete_person', { personId });
              setData((prev) => (prev ? { ...prev, persons } : prev));
            }}
            onResetPersonVoiceprint={async (personId) => {
              const persons = await callRpc<Person[]>('reset_person_voiceprint', { personId });
              setData((prev) => (prev ? { ...prev, persons } : prev));
            }}
            onActiveContextChange={setActiveContactContext}
            onChatWithPerson={(person) => {
              setChatScope({
                scope: { person_id: person.id },
                label: person.full_name,
              });
              setScopeBroadened(false);
              setDockMode('chat');
              setDockOpen(true);
            }}
            onChatWithCompany={(companyName, meetingIds) => {
              setChatScope({
                scope: { meeting_ids: meetingIds },
                label: companyName,
              });
              setScopeBroadened(false);
              setDockMode('chat');
              setDockOpen(true);
            }}
            onOpenMeeting={async (id) => {
              const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
                meetingId: id,
              });
              setSelectedMeeting(detail);
              setActiveNav('meetings');
            }}
          />
        )}

        {activeNav === 'recipes' && (
          <RecipesStudioView
            lang={lang}
            initialTab={recipesInitialTab}
            recipes={data.recipes}
            templates={data.templates ?? []}
            defaultTemplateId={defaultTemplateId}
            onSaveRecipe={async (recipe: Recipe) => {
              const recipes = await callRpc<Recipe[]>('save_recipe', { recipe });
              setData((prev) => (prev ? { ...prev, recipes } : prev));
            }}
            onDeleteRecipe={async (id: string) => {
              const recipes = await callRpc<Recipe[]>('delete_recipe', { id });
              setData((prev) => (prev ? { ...prev, recipes } : prev));
            }}
            onRunRecipeInToday={async (slug: string) => {
              setActiveNav('today');
              await handleRunGlobalChat(slug, slug);
            }}
            onSaveTemplate={async (template) => {
              const templates = await callRpc<MeetingTemplate[]>('save_meeting_template', {
                template,
              });
              setData((prev) => (prev ? { ...prev, templates } : prev));
            }}
            onDeleteTemplate={async (id) => {
              const templates = await callRpc<MeetingTemplate[]>('delete_meeting_template', { id });
              setData((prev) => (prev ? { ...prev, templates } : prev));
            }}
            onResetTemplate={handleResetTemplate}
            onSetDefaultTemplate={handleSetDefaultTemplate}
          />
        )}

        {activeNav === 'personalization' && (
          <PersonalizationView
            lang={lang}
            profile={data.profile}
            telemetry={data.telemetry}
            vocabulary={data.vocabulary}
            learnedPreferences={data.learned_preferences}
            onSaveProfile={async (profile: UserProfile) => {
              const saved = await callRpc<UserProfile>('save_user_profile', { profile });
              setData((prev) => (prev ? { ...prev, profile: saved } : prev));
            }}
            onEnrollSelfVoiceprint={async () => {
              const saved = await callRpc<UserProfile>('enroll_self_voiceprint', { durationSecs: 5 });
              const telemetry = await callRpc<DaemonTelemetry>('get_daemon_telemetry');
              setData((prev) => (prev ? { ...prev, profile: saved, telemetry } : prev));
            }}
            onAddVocabulary={async (term, phoneticHint, category, projectTag) => {
              const vocabulary = await callRpc<VocabularyEntry[]>('upsert_vocabulary', {
                term,
                phoneticHint,
                category,
                projectTag,
              });
              setData((prev) => (prev ? { ...prev, vocabulary } : prev));
            }}
            onDeleteVocabulary={async (id) => {
              const vocabulary = await callRpc<VocabularyEntry[]>('delete_vocabulary', { id });
              setData((prev) => (prev ? { ...prev, vocabulary } : prev));
            }}
            onToggleLearnedPref={async (id, isActive) => {
              const learned_preferences = await callRpc<LearnedPreference[]>(
                'toggle_learned_preference',
                { id, isActive },
              );
              setData((prev) => (prev ? { ...prev, learned_preferences } : prev));
            }}
            onAddLearnedPref={async (category, factText) => {
              const learned_preferences = await callRpc<LearnedPreference[]>(
                'add_learned_preference',
                { category, factText },
              );
              setData((prev) => (prev ? { ...prev, learned_preferences } : prev));
            }}
            onDeleteLearnedPref={async (id) => {
              const learned_preferences = await callRpc<LearnedPreference[]>(
                'delete_learned_preference',
                { id },
              );
              setData((prev) => (prev ? { ...prev, learned_preferences } : prev));
            }}
          />
        )}

        {activeNav === 'settings' && (
          <SettingsView
            lang={lang}
            initialTab={settingsInitialTab}
            initialSubTab={settingsInitialSubTab}
            initialNavNonce={settingsNavNonce}
            profile={data.profile}
            permissions={data.permissions}
            telemetry={data.telemetry}
            aiSettings={data.ai_settings}
            nemotronModels={data.nemotron_models ?? []}
            ollamaModels={data.ollama_models}
            calendarFeeds={data.calendar_feeds}
            dictations={data.dictations ?? []}
            voiceTypingActive={Boolean(voiceTypingState?.active)}
            updateInfo={updateInfo}
            updateProgress={updateProgress}
            mcpPolicy={data.mcp_policy}
            mcpSnippets={data.mcp_snippets}
            mcpAuditLogs={data.mcp_audit_logs}
            privacyShield={data.privacy_shield}
            onSaveProfile={async (profile: UserProfile) => {
              const saved = await callRpc<UserProfile>('save_user_profile', { profile });
              setData((prev) => (prev ? { ...prev, profile: saved } : prev));
            }}
            onSaveAiSettings={async (settings: AiProviderSettings) => {
              const ai_settings = await callRpc<AiProviderSettings>('save_ai_settings', {
                settings,
              });
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onSetApiKey={async (provider, apiKey) => {
              const ai_settings = await callRpc<AiProviderSettings>('set_api_key', {
                provider,
                apiKey,
              });
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onDeleteApiKey={async (provider) => {
              const ai_settings = await callRpc<AiProviderSettings>('delete_api_key', { provider });
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onTestProvider={(provider) =>
              callRpc<ProviderTestResult>('test_provider_connection', { provider })
            }
            onFetchProviderModels={(provider) =>
              callRpc<string[]>('list_provider_models', { provider })
            }
            onDownloadNemotronModel={async (modelId) => {
              const info = await callRpc<WhisperModelInfo>('download_nemotron_model', { modelId });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      nemotron_models: (prev.nemotron_models ?? []).map((m) =>
                        m.id === info.id ? info : m,
                      ),
                    }
                  : prev,
              );
            }}
            onSetGlobalShortcut={async (shortcut) => {
              const display = await setNativeGlobalShortcut(shortcut);
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      ai_settings: { ...prev.ai_settings, hover_shortcut: shortcut },
                      telemetry: { ...prev.telemetry, global_shortcut: display },
                    }
                  : prev,
              );
              return display;
            }}
            onSetVoiceTypingShortcut={async (shortcut) => {
              const display = await setNativeVoiceTypingShortcut(shortcut);
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      ai_settings: { ...prev.ai_settings, voice_typing_shortcut: shortcut },
                      telemetry: { ...prev.telemetry, voice_typing_shortcut: display },
                    }
                  : prev,
              );
              return display;
            }}
            onSetVoiceTypingTriggerMode={async (mode) => {
              const saved = await setNativeVoiceTypingTriggerMode(mode);
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      ai_settings: { ...prev.ai_settings, voice_typing_trigger_mode: saved },
                      telemetry: { ...prev.telemetry, voice_typing_trigger_mode: saved },
                    }
                  : prev,
              );
              return saved;
            }}
            onToggleVoiceTyping={handleToggleSystemVoiceTyping}
            onAddCalendarFeed={async (name, icsUrl) => {
              const calendar_feeds = await callRpc<CalendarFeedConfig[]>('add_calendar_feed', {
                name,
                icsUrl,
              });
              setData((prev) => (prev ? { ...prev, calendar_feeds } : prev));
              await refreshBootstrap();
            }}
            onDeleteCalendarFeed={async (id) => {
              const calendar_feeds = await callRpc<CalendarFeedConfig[]>('delete_calendar_feed', {
                id,
              });
              setData((prev) => (prev ? { ...prev, calendar_feeds } : prev));
            }}
            onSyncCalendars={async () => {
              await callRpc('sync_calendars');
              await refreshBootstrap();
            }}
            onOpenGranolaImport={() => setGranolaImportOpen(true)}
            onOpenSetupGuide={() => setSetupGuideOpen(true)}
            onToggleAutostart={async (enabled) => {
              const active = await setNativeAutostart(enabled);
              setData((prev) =>
                prev ? { ...prev, telemetry: { ...prev.telemetry, autostart_enabled: active } } : prev,
              );
            }}
            onCheckUpdates={async () => {
              const res = await callRpc<UpdateCheckResult>('check_for_updates');
              setUpdateInfo(res);
              return res;
            }}
            onInstallUpdate={async (downloadUrl, assetName) => {
              setUpdateProgress({
                stage: 'downloading',
                progress_pct: 2,
                message: 'Starte Update-Download…',
                error: null,
              });
              await callRpc('install_update', { downloadUrl, assetName });
            }}
            onRequestPermission={async (kind) => {
              const updated = await callRpc<PermissionStatus>('request_permission', { kind });
              setData((prev) => (prev ? { ...prev, permissions: updated } : prev));
            }}
            onRefreshPermissions={refreshPermissions}
            onClearDemoData={async () => {
              await callRpc('clear_demo_data');
              await refreshBootstrap();
            }}
            onSaveMcpPolicy={async (policy: McpGovernancePolicy) => {
              const saved = await callRpc<McpGovernancePolicy>('save_mcp_policy', { policy });
              setData((prev) => (prev ? { ...prev, mcp_policy: saved } : prev));
            }}
            onUpdatePrivacyShieldSettings={async (patch) => {
              const resp = await callRpc<{
                privacy_shield: PrivacyShieldState;
                privacy_rules: PrivacyRule[];
              }>('save_privacy_shield_settings', patch);
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      privacy_shield: resp.privacy_shield,
                      privacy_rules: resp.privacy_rules,
                    }
                  : prev,
              );
            }}
            onTogglePrivacyApp={async (name, bundleId, included) => {
              const resp = await callRpc<{
                privacy_shield: PrivacyShieldState;
                privacy_rules: PrivacyRule[];
              }>('set_privacy_app_included', { name, bundleId, included });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      privacy_shield: resp.privacy_shield,
                      privacy_rules: resp.privacy_rules,
                    }
                  : prev,
              );
            }}
            onTogglePrivacyWebsite={async (domain, included) => {
              const resp = await callRpc<{
                privacy_shield: PrivacyShieldState;
                privacy_rules: PrivacyRule[];
              }>('set_privacy_website_included', { domain, included });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      privacy_shield: resp.privacy_shield,
                      privacy_rules: resp.privacy_rules,
                    }
                  : prev,
              );
            }}
            onAddPrivacyApp={async (name, bundleId, included) => {
              const resp = await callRpc<{
                privacy_shield: PrivacyShieldState;
                privacy_rules: PrivacyRule[];
              }>('add_privacy_app', { name, bundleId, included });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      privacy_shield: resp.privacy_shield,
                      privacy_rules: resp.privacy_rules,
                    }
                  : prev,
              );
            }}
            onAddPrivacyWebsite={async (domain, included) => {
              const resp = await callRpc<{
                privacy_shield: PrivacyShieldState;
                privacy_rules: PrivacyRule[];
              }>('add_privacy_website', { domain, included });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      privacy_shield: resp.privacy_shield,
                      privacy_rules: resp.privacy_rules,
                    }
                  : prev,
              );
            }}
            onRemovePrivacyCustomItem={async (kind, ruleId, identifier) => {
              const resp = await callRpc<{
                privacy_shield: PrivacyShieldState;
                privacy_rules: PrivacyRule[];
              }>('remove_privacy_custom_item', { kind, ruleId, identifier });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      privacy_shield: resp.privacy_shield,
                      privacy_rules: resp.privacy_rules,
                    }
                  : prev,
              );
            }}
            onTogglePrivacyRule={async (id, isEnabled) => {
              const rules = await callRpc<PrivacyRule[]>('toggle_privacy_rule', { id, isEnabled });
              const shield = await callRpc<PrivacyShieldState>('get_privacy_shield_state');
              setData((prev) =>
                prev ? { ...prev, privacy_rules: rules, privacy_shield: shield } : prev,
              );
            }}
            onAddPrivacyRule={async (kind, pattern, description) => {
              const rules = await callRpc<PrivacyRule[]>('upsert_privacy_rule', {
                kind,
                pattern,
                description,
              });
              const shield = await callRpc<PrivacyShieldState>('get_privacy_shield_state');
              setData((prev) =>
                prev ? { ...prev, privacy_rules: rules, privacy_shield: shield } : prev,
              );
            }}
            onDeletePrivacyRule={async (id) => {
              const rules = await callRpc<PrivacyRule[]>('delete_privacy_rule', { id });
              const shield = await callRpc<PrivacyShieldState>('get_privacy_shield_state');
              setData((prev) =>
                prev ? { ...prev, privacy_rules: rules, privacy_shield: shield } : prev,
              );
            }}
          />
        )}
      </main>

      {/* Floating Bottom Voice Typing Preview Card (Web fallback for system mode only; chat dictation streams directly into the chat input!) */}
      {voiceTypingState &&
        voiceTypingState.mode !== 'chat' &&
        (voiceTypingState.active || voiceTypingState.status) &&
        !(isTauriRuntime() && voiceTypingState.mode === 'system') && (
          <div
            id="voice-typing-floating-pill"
            className={`voice-typing-pill ${voiceTypingState.active ? 'active' : ''}`}
          >
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, width: '100%' }}>
              <span className={`status-dot ${voiceTypingState.active ? 'recording' : 'active'}`} />
              <Mic size={13} style={{ flexShrink: 0 }} />
              <span style={{ fontWeight: 600, flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                {voiceTypingState.status}
              </span>
              {voiceTypingState.active && (
                <>
                  <button
                    type="button"
                    className="mini-btn"
                    onClick={() => {
                      void callRpc('cancel_dictation');
                    }}
                  >
                    {lang === 'de' ? 'Abbrechen' : 'Cancel'}
                  </button>
                  <button
                    type="button"
                    className="mini-btn active-choice"
                    style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                    onClick={handleToggleSystemVoiceTyping}
                  >
                    <Square size={10} />
                    {lang === 'de' ? 'Einfügen ↵' : 'Insert ↵'}
                  </button>
                </>
              )}
            </div>
            {voiceTypingState.text && (
              <div
                style={{
                  fontSize: 12,
                  color: 'var(--text-secondary)',
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                  borderRadius: 8,
                  padding: '5px 8px',
                  width: '100%',
                  maxHeight: 54,
                  overflowY: 'auto',
                  lineHeight: 1.4,
                }}
              >
                {voiceTypingState.text}
              </div>
            )}
            <div
              className="dictation-hud-style-bar"
              style={{ width: '100%' }}
              role="radiogroup"
              aria-label={lang === 'de' ? 'Feinschliff-Stil' : 'Polish Style'}
            >
              <span className="dictation-hud-style-label">
                <Sparkles size={11} />
                {lang === 'de' ? 'Feinschliff' : 'Polish'}
              </span>
              <div className="dictation-hud-style-pills">
                {(
                  [
                    ['off', lang === 'de' ? 'Aus' : 'Off'],
                    ['minimal', 'Minimal'],
                    ['clean', lang === 'de' ? 'Klar' : 'Clean'],
                    ['bullets', lang === 'de' ? 'Stichpunkte' : 'Bullets'],
                    ...(data.ai_settings.voice_typing_custom_prompt?.trim() ||
                    data.ai_settings.voice_typing_polish_style === 'custom'
                      ? ([['custom', lang === 'de' ? 'Eigener' : 'Custom']] as const)
                      : []),
                  ] as const
                ).map(([choice, label]) => {
                  const curMode =
                    data.ai_settings.voice_typing_polish_mode ||
                    (data.ai_settings.voice_typing_ai_polish === false ? 'off' : 'router');
                  const curStyle = data.ai_settings.voice_typing_polish_style || 'minimal';
                  const active = curMode === 'off' ? choice === 'off' : curStyle === choice;
                  return (
                    <button
                      key={choice}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className={`dictation-hud-style-pill ${active ? 'active' : ''}`}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={async () => {
                        const params =
                          choice === 'off'
                            ? { mode: 'off' }
                            : {
                                style: choice,
                                ...(curMode === 'off' ? { mode: 'router' } : {}),
                              };
                        const saved = await callRpc<AiProviderSettings>(
                          'set_voice_typing_polish',
                          params,
                        );
                        setData((prev) => (prev ? { ...prev, ai_settings: saved } : prev));
                      }}
                    >
                      {label}
                    </button>
                  );
                })}
              </div>
            </div>
          </div>
        )}

      {/* App-Wide Unified Floating Command & Chat Dock (Variant C · ⌘K) */}
      <UnifiedCommandDock
        lang={lang}
        open={dockOpen}
        onOpenChange={setDockOpen}
        mode={dockMode}
        onModeChange={setDockMode}
        scopeLabel={activeDockContext.label}
        isScoped={activeDockContext.isScoped}
        onClearScope={() => {
          setChatScope(null);
          setScopeBroadened(true);
        }}
        meetingId={activeDockContext.meetingId}
        transcript={
          activeDockContext.meetingId && selectedMeeting?.meeting.id === activeDockContext.meetingId
            ? selectedMeeting.transcript
            : undefined
        }
        onJumpToTranscript={
          activeDockContext.meetingId
            ? (segmentId) => {
                setJumpToTranscriptSignal({ segmentId, nonce: Date.now() });
              }
            : undefined
        }
        onOpenMeeting={async (id) => {
          const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
            meetingId: id,
          });
          setSelectedMeeting(detail);
          setActiveNav('meetings');
        }}
        onOpenContext={() => setActiveNav('context')}
        onApplyToNotes={
          activeDockContext.meetingId
            ? async (markdown) => {
                const mid = activeDockContext.meetingId!;
                const detail = await callRpc<MeetingDetail>('update_meeting_enhanced_notes', {
                  meetingId: mid,
                  enhancedMarkdown: markdown,
                });
                setSelectedMeeting(detail);
                setSwitchToEnhancedNonce((n) => n + 1);
                setDockOpen(false);
                await refreshBootstrap(mid);
              }
            : undefined
        }
        recipes={data.recipes}
        messages={dockMessages}
        threads={dockThreads}
        activeThreadId={activeDockThreadId}
        onSelectThread={handleSelectDockThread}
        onNewThread={handleNewDockThread}
        onDeleteThread={handleDeleteDockThread}
        streamingText={dockStreamText}
        busy={busy}
        onExecuteChat={handleRunUnifiedChat}
        onSearchMemory={(query) => callRpc<MemorySearchHit[]>('search_memory', { query })}
      />

      {/* In-window Hover Overlay Modal (for Web Preview & In-Window ⌥ Space) */}
      <HoverModal
        open={hoverOpen}
        lang={lang}
        frontSnapshot={data.snapshots[0]}
        recipes={data.recipes}
        messages={globalMessages}
        streamingText={globalStreamText}
        busy={busy}
        onClose={() => setHoverOpen(false)}
        onExecute={handleRunGlobalChat}
      />

      {/* Granola Export Importer Modal (CSV, JSON / cache-v3.json, Markdown, ZIP) */}
      <GranolaImportModal
        lang={lang}
        open={granolaImportOpen}
        folders={data.folders ?? []}
        localGranolaCacheDetected={Boolean(data.telemetry.local_granola_cache_detected)}
        importProgress={granolaImportProgress}
        onClose={() => {
          setGranolaImportOpen(false);
          setGranolaImportProgress(null);
        }}
        onImportFiles={async (files: GranolaImportFile[], targetFolderId: string | null) => {
          setGranolaImportProgress({
            stage: 'preparing',
            current_meeting: 0,
            total_meetings: 0,
            imported_meetings: 0,
            skipped_duplicates: 0,
            imported_segments: 0,
            current_title: null,
            progress_pct: 3,
            message:
              lang === 'de'
                ? `Übertrage ${files.length} Datei(en) an Import-Engine…`
                : `Sending ${files.length} file(s) to import engine…`,
          });
          try {
            const resp = await callRpc<{
              result: GranolaImportResult;
              meetings: Meeting[];
              folders: MeetingFolder[];
              persons: Person[];
            }>('import_granola_files', { files, targetFolderId });
            setData((prev) =>
              prev
                ? {
                    ...prev,
                    meetings: resp.meetings,
                    folders: resp.folders,
                    persons: resp.persons,
                  }
                : prev,
            );
            return resp.result;
          } finally {
            setGranolaImportProgress(null);
          }
        }}
        onImportLocalCache={async (targetFolderId: string | null) => {
          setGranolaImportProgress({
            stage: 'reading_cache',
            current_meeting: 0,
            total_meetings: 0,
            imported_meetings: 0,
            skipped_duplicates: 0,
            imported_segments: 0,
            current_title: null,
            progress_pct: 3,
            message:
              lang === 'de'
                ? 'Lese lokalen Granola-Cache…'
                : 'Reading local Granola cache…',
          });
          try {
            const resp = await callRpc<{
              result: GranolaImportResult;
              meetings: Meeting[];
              folders: MeetingFolder[];
              persons: Person[];
            }>('import_local_granola_cache', { targetFolderId });
            setData((prev) =>
              prev
                ? {
                    ...prev,
                    meetings: resp.meetings,
                    folders: resp.folders,
                    persons: resp.persons,
                  }
                : prev,
            );
            return resp.result;
          } finally {
            setGranolaImportProgress(null);
          }
        }}
        onOpenMeeting={async (meetingId: string) => {
          const detail = await callRpc<MeetingDetail | null>('get_meeting_detail', {
            meetingId,
          });
          setSelectedMeeting(detail);
          setActiveNav('meetings');
        }}
      />

      {/* Interactive Setup & Feature Walkthrough Guide (Non-Blocking Docked Assistant) */}
      <SetupGuide
        lang={lang}
        open={setupGuideOpen}
        data={data}
        voiceTypingActive={Boolean(voiceTypingState?.active)}
        onClose={(mode: SetupGuideCloseMode) => {
          setSetupGuideOpen(false);
          try {
            if (mode === 'dismiss') {
              localStorage.setItem(SETUP_GUIDE_DISMISSED_KEY, '1');
            } else if (mode === 'later') {
              localStorage.setItem(SETUP_GUIDE_DISMISSED_KEY, 'later');
            }
          } catch {
            // ignore storage restrictions
          }
        }}
        onNavigate={handleGuideNavigate}
        onRequestPermission={async (kind) => {
          const updated = await callRpc<PermissionStatus>('request_permission', { kind });
          setData((prev) => (prev ? { ...prev, permissions: updated } : prev));
        }}
        onRefreshPermissions={refreshPermissions}
        onToggleVoiceTyping={handleToggleSystemVoiceTyping}
        onOpenGranolaImport={() => setGranolaImportOpen(true)}
        onStartAdhocMeeting={handleStartAdhocMeeting}
      />
    </div>
  );
};
