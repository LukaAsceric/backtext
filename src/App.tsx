import React, { useCallback, useEffect, useRef, useState } from 'react';
import type {
  AiProviderSettings,
  BootstrapPayload,
  CaptureStatus,
  ChatMessage,
  ChatScope,
  ChatThreadSummary,
  GranolaImportFile,
  GranolaImportProgressPayload,
  Language,
  McpGovernancePolicy,
  MeetingDetail,
  Recipe,
  RecordingAudioLevel,
  TrashItem,
  UpdateCheckResult,
  UpdateInstallProgressPayload,
  UsageStatsInfo,
  UserProfile,
  VocabularyUpsert,
  VoiceTypingStatePayload,
} from './types';
import {
  callRpc,
  handleTitlebarMouseDown,
  isTauriRuntime,
  setNativeAutostart,
  setNativeHideDockIcon,
  setNativeGlobalShortcut,
  setNativeVoiceTypingContextShortcut,
  setNativeVoiceTypingShortcut,
  setNativeVoiceTypingTriggerMode,
  setNativeWindowZoom,
  subscribeHoverShown,
} from './lib/ipc';
import {
  computeNextUiZoom,
  loadStoredUiZoom,
  resolveUiZoomKeyAction,
  saveStoredUiZoom,
} from './lib/uiZoom';
import { AppShortcuts } from './components/AppShortcuts';
import { GlobalSearch, type SearchTarget } from './components/GlobalSearch';
import { SettingsSearch } from './components/SettingsSearch';
import { TrashUndoToast } from './components/TrashUndoToast';
import type { SettingsTarget } from './lib/settingsSearch';
import { UsageStatsNotice } from './components/UsageStatsNotice';
import { AppSidebar } from './components/AppSidebar';
import { VoiceTypingWebPill } from './components/VoiceTypingWebPill';
import { useBacktextEventStream } from './hooks/useBacktextEventStream';
import { useMediaImport } from './hooks/useMediaImport';
import { TodayView } from './views/TodayView';
import { TasksView } from './views/TasksView';
import type { TaskStatusFilter } from './lib/tasksViewModel';
import { collectMeetingCompanyDomains } from './lib/peopleMatching';
import { MeetingWorkspace } from './views/MeetingWorkspace';
import { ContextTimelineView } from './views/ContextTimelineView';
import {
  PeopleAndProjectsView,
  type ActiveContactSelection,
} from './views/PeopleAndProjectsView';
import { RecipesStudioView, type RecipesStudioTab } from './views/RecipesStudioView';
import { PersonalizationView } from './views/PersonalizationView';
import { SettingsView, type SettingsTab } from './views/SettingsView';
import { HoverModal } from './components/HoverModal';
import { UnifiedCommandDock } from './components/UnifiedCommandDock';
import { DictationHud } from './components/DictationHud';
import { CheatSheetOverlay, LiveAnswerOverlay } from './components/LiveAssistOverlays';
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
  | 'tasks'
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
  if (winParam === 'assist') {
    return <LiveAnswerOverlay />;
  }
  if (winParam === 'cheatsheet') {
    return <CheatSheetOverlay />;
  }

  return <MainApp isHoverStandalone={winParam === 'hover'} />;
};

const MainApp: React.FC<{ isHoverStandalone: boolean }> = ({ isHoverStandalone }) => {
  const [data, setData] = useState<BootstrapPayload | null>(null);
  const [activeNav, setActiveNav] = useState<NavKey>('today');
  const [recipesInitialTab, setRecipesInitialTab] = useState<RecipesStudioTab>('recipes');
  const [settingsInitialTab, setSettingsInitialTab] = useState<SettingsTab | undefined>(undefined);
  const [searchOpen, setSearchOpen] = useState(false);
  const [personFocus, setPersonFocus] = useState<{ id: string; nonce: number } | null>(null);
  const [lastTrashed, setLastTrashed] = useState<TrashItem | null>(null);
  const [settingsSearchOpen, setSettingsSearchOpen] = useState(false);
  const [settingsSearchTarget, setSettingsSearchTarget] = useState<SettingsTarget | null>(null);
  const [settingsNavNonce, setSettingsNavNonce] = useState(0);
  const [tasksInitialFilter, setTasksInitialFilter] = useState<TaskStatusFilter | undefined>(
    undefined,
  );
  const [tasksNavNonce, setTasksNavNonce] = useState(0);
  const [contextTasksHighlightNonce, setContextTasksHighlightNonce] = useState(0);
  const [granolaImportOpen, setGranolaImportOpen] = useState(false);
  const [granolaImportProgress, setGranolaImportProgress] =
    useState<GranolaImportProgressPayload | null>(null);
  const [setupGuideOpen, setSetupGuideOpen] = useState(false);
  const [setupGuideAutoChecked, setSetupGuideAutoChecked] = useState(false);
  const [usageStats, setUsageStats] = useState<UsageStatsInfo | null>(null);
  const [navCollapsed, setNavCollapsed] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth <= 1080 : false,
  );
  const [selectedMeeting, setSelectedMeeting] = useState<MeetingDetail | null>(null);
  const [recordingLevel, setRecordingLevel] = useState<RecordingAudioLevel | null>(null);
  const [globalMessages, setGlobalMessages] = useState<ChatMessage[]>([]);
  const [chatScope, setChatScope] = useState<{ scope: ChatScope; label: string } | null>(null);
  const [dockOpen, setDockOpen] = useState(false);
  const [shortcutHelpOpen, setShortcutHelpOpen] = useState(false);
  const [scheduleNonce, setScheduleNonce] = useState(0);
  const bumpScheduleNonce = useCallback(() => setScheduleNonce((n) => n + 1), []);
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
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateInstallProgressPayload | null>(null);
  const [streamingByThread, setStreamingByThread] = useState<Record<string, string>>({});
  const [hoverOpen, setHoverOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [chatBusy, setChatBusy] = useState(false);
  const [enhancingMeetingId, setEnhancingMeetingId] = useState<string | null>(null);
  const [faviconMap, setFaviconMap] = useState<Record<string, string | null>>({});
  const [faviconReloadNonce, setFaviconReloadNonce] = useState(0);
  const requestedFaviconDomainsRef = useRef<Set<string>>(new Set());
  const [uiZoom, setUiZoom] = useState<number>(() => loadStoredUiZoom());
  const [zoomToastVisible, setZoomToastVisible] = useState(false);
  const zoomToastTimerRef = useRef<number | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [chatLoadError, setChatLoadError] = useState<string | null>(null);
  const [theme, setTheme] = useState<'light' | 'dark'>(() =>
    (localStorage.getItem('backtext-theme') as 'light' | 'dark') || 'light',
  );

  // Batch-load & cache real company favicons via Rust backend for external meeting partner domains
  const dataMeetings = data?.meetings;
  const dataPersons = data?.persons;
  const dataProfile = data?.profile;
  useEffect(() => {
    if (isHoverStandalone || !dataMeetings || !dataPersons || !dataProfile) return;
    const allDomains = collectMeetingCompanyDomains(dataMeetings, dataPersons, dataProfile);
    const missing = allDomains.filter((d) => !requestedFaviconDomainsRef.current.has(d));
    if (missing.length === 0) return;
    for (const d of missing) {
      requestedFaviconDomainsRef.current.add(d);
    }
    let cancelled = false;
    callRpc('get_company_favicons', { domains: missing })
      .then((res) => {
        if (cancelled || !res?.icons) return;
        setFaviconMap((prev) => ({ ...prev, ...res.icons }));
      })
      .catch(() => {
        // Fallback silently to editorial monogram badges when offline/unavailable
      });
    return () => {
      cancelled = true;
    };
  }, [isHoverStandalone, dataMeetings, dataPersons, dataProfile, faviconReloadNonce]);

  // Persist & apply UI zoom level (Cmd/Ctrl + '+', '-', '0') across main & hover windows
  useEffect(() => {
    saveStoredUiZoom(uiZoom);
    void setNativeWindowZoom(uiZoom);
  }, [uiZoom]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const action = resolveUiZoomKeyAction(e);
      if (!action) return;
      if (document.querySelector('.shortcut-recorder-live')) return;
      e.preventDefault();
      setUiZoom((prev) => {
        const next = computeNextUiZoom(prev, action);
        setZoomToastVisible(true);
        if (zoomToastTimerRef.current !== null) {
          window.clearTimeout(zoomToastTimerRef.current);
        }
        zoomToastTimerRef.current = window.setTimeout(() => {
          setZoomToastVisible(false);
          zoomToastTimerRef.current = null;
        }, 1400);
        return next;
      });
    };
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      if (zoomToastTimerRef.current !== null) {
        window.clearTimeout(zoomToastTimerRef.current);
      }
    };
  }, []);

  // Reset temporary scope overrides smoothly when switching pages or active meeting
  useEffect(() => {
    setScopeBroadened(false);
    setDockThreadOverride(null);
    if (activeNav !== 'people') {
      setActiveContactContext(null);
    }
  }, [activeNav, selectedMeeting?.meeting.id]);

  // Pause CSS animations automatically whenever the WebView document is hidden/occluded
  useEffect(() => {
    const syncVisibilityClass = () => {
      document.documentElement.classList.toggle('window-hidden', document.hidden);
    };
    syncVisibilityClass();
    document.addEventListener('visibilitychange', syncVisibilityClass);
    return () => {
      document.removeEventListener('visibilitychange', syncVisibilityClass);
      document.documentElement.classList.remove('window-hidden');
    };
  }, []);

  const handleSetUsageStatsEnabled = useCallback((enabled: boolean) => {
    callRpc('set_usage_stats_enabled', { enabled }).then(setUsageStats, () => {});
  }, []);

  const bootstrapped = Boolean(data);
  useEffect(() => {
    if (!bootstrapped || isHoverStandalone) return;
    callRpc('get_usage_stats').then(setUsageStats, () => {});
  }, [bootstrapped, isHoverStandalone]);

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
    if (isHoverStandalone) return;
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
  }, [isHoverStandalone]);

  // Silent non-blocking check for GitHub Releases shortly after startup
  useEffect(() => {
    if (isHoverStandalone) return;
    const timer = window.setTimeout(() => {
      callRpc('check_for_updates')
        .then((res) => setUpdateInfo(res))
        .catch(() => {});
    }, 5500);
    return () => window.clearTimeout(timer);
  }, [isHoverStandalone]);

  const refreshPermissions = useCallback(async () => {
    try {
      const perms = await callRpc('check_permissions');
      setData((prev) => (prev ? { ...prev, permissions: perms } : prev));
    } catch {
      // ignore transient errors
    }
  }, []);

  const refreshChatThreads = useCallback(async () => {
    try {
      const list = await callRpc('list_chat_threads', { limit: 24 });
      setDockThreads(list);
    } catch {
      // ignore
    }
  }, []);

  const selectedMeetingIdRef = useRef<string | undefined>(selectedMeeting?.meeting.id);
  const workspaceThreadIdRef = useRef<string>(workspaceThreadId);
  const allPermissionsGrantedRef = useRef<boolean>(false);
  const lastFocusPermCheckAtRef = useRef<number>(0);
  useEffect(() => {
    selectedMeetingIdRef.current = selectedMeeting?.meeting.id;
  }, [selectedMeeting?.meeting.id]);
  useEffect(() => {
    workspaceThreadIdRef.current = workspaceThreadId;
  }, [workspaceThreadId]);
  useEffect(() => {
    const p = data?.permissions;
    allPermissionsGrantedRef.current = Boolean(
      p?.accessibility_granted &&
        p?.screen_capture_granted &&
        p?.microphone_granted &&
        p?.calendar_granted,
    );
  }, [data?.permissions]);

  // Lightweight ambient refresh for background snapshot/episode/calendar updates:
  // skips redundant chat thread & heavy meeting detail (transcript + base64 screenshares) fetches.
  const refreshAmbientBootstrap = useCallback(async () => {
    try {
      const boot = await callRpc('get_bootstrap');
      setData(boot);
      setErrorMsg(null);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const refreshBootstrap = useCallback(
    async (preferredMeetingId?: string) => {
      try {
        const boot = await callRpc('get_bootstrap');
        setData(boot);
        const globalMsgs = await callRpc('get_chat_messages', {
          threadId: workspaceThreadIdRef.current,
        });
        setGlobalMessages(globalMsgs);

        // Standalone Hover overlay never displays thread lists or full meeting details
        if (!isHoverStandalone) {
          void refreshChatThreads();
          const targetId =
            preferredMeetingId ??
            selectedMeetingIdRef.current ??
            boot.meetings.find((m) => m.status === 'live')?.id ??
            boot.meetings.find((m) => m.status === 'completed')?.id ??
            boot.meetings[0]?.id;
          if (targetId) {
            const detail = await callRpc('get_meeting_detail', {
              meetingId: targetId,
            });
            setSelectedMeeting(detail);
          } else {
            setSelectedMeeting(null);
          }
        }
        setErrorMsg(null);
      } catch (err) {
        setErrorMsg(err instanceof Error ? err.message : String(err));
      }
    },
    [isHoverStandalone, refreshChatThreads],
  );

  useEffect(() => {
    void refreshBootstrap();
  }, [refreshBootstrap]);

  // Refresh standalone Hover overlay on demand right when opened (since it stays asleep while hidden)
  useEffect(() => {
    if (!isHoverStandalone) return;
    return subscribeHoverShown(() => {
      void refreshBootstrap();
    });
  }, [isHoverStandalone, refreshBootstrap]);

  // Auto-recheck macOS permissions whenever the user returns from System Settings
  // (immediate while any permission is missing; throttled to 30s once all are granted).
  useEffect(() => {
    if (isHoverStandalone) return;
    const onFocus = () => {
      const now = Date.now();
      if (allPermissionsGrantedRef.current && now - lastFocusPermCheckAtRef.current < 30_000) {
        return;
      }
      lastFocusPermCheckAtRef.current = now;
      void refreshPermissions();
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [isHoverStandalone, refreshPermissions]);

  const { setState: setMediaImport, ...mediaImport } = useMediaImport(
    !isHoverStandalone,
    refreshBootstrap,
    selectedMeetingIdRef,
  );

  // A scheduled run stores its answer when it ends: an open chat of that schedule reads it then.
  // Without an id (the window was shown again) every open schedule chat is read again.
  const handleRecipeSchedulesChanged = useCallback(
    async (scheduleId?: string) => {
      bumpScheduleNonce();
      const threadId = workspaceThreadIdRef.current;
      if (!threadId.startsWith(scheduleId ? `schedule:${scheduleId}:` : 'schedule:')) return;
      try {
        const msgs = await callRpc('get_chat_messages', { threadId });
        if (workspaceThreadIdRef.current === threadId) setGlobalMessages(msgs);
      } catch {
        // The messages shown so far stay.
      }
    },
    [bumpScheduleNonce],
  );

  useEffect(() => {
    if (!chatLoadError) return;
    const timer = window.setTimeout(() => setChatLoadError(null), 6000);
    return () => window.clearTimeout(timer);
  }, [chatLoadError]);

  useBacktextEventStream({
    setMediaImport,
    isHoverStandalone,
    refreshBootstrap,
    refreshAmbientBootstrap,
    setData,
    setSelectedMeeting,
    setStreamingByThread,
    setRecordingLevel,
    setVoiceTypingState,
    setUpdateProgress,
    setGranolaImportProgress,
    setActiveNav,
    setSettingsInitialTab,
    setUpdateInfo,
    onOpenContextTasks: () => setContextTasksHighlightNonce((n) => n + 1),
    onOpenTasksRoute: (filter) => {
      setTasksInitialFilter(filter);
      setTasksNavNonce((n) => n + 1);
    },
    onRecipeSchedulesChanged: handleRecipeSchedulesChanged,
    onOpenChatThread: (threadId) => void openChatThread(threadId),
  });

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

  // One-time jumps must not fire again when the meeting page is opened later
  useEffect(() => {
    if (activeNav === 'meetings') return;
    setJumpToTranscriptSignal(null);
    setSwitchToEnhancedNonce(0);
  }, [activeNav]);

  const clearSettingsSearchTarget = useCallback(() => setSettingsSearchTarget(null), []);

  const handleGuideNavigate = useCallback(
    (nav: GuideNavKey, settingsTab?: SettingsTab, settingSelector?: string) => {
      if (nav === 'settings') {
        if (settingsTab) setSettingsInitialTab(settingsTab);
        if (settingsTab && settingSelector) {
          setSettingsSearchTarget({ tab: settingsTab, targets: [settingSelector] });
        }
        setSettingsNavNonce((n) => n + 1);
      }
      setActiveNav(nav);
    },
    [],
  );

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

  const handlePause = async (minutes: number | null) => {
    const next = await callRpc('set_capture_pause', { minutes });
    setData((prev) => (prev ? { ...prev, capture_status: next } : prev));
  };

  const handleStartAdhocMeeting = async () => {
    setBusy(true);
    try {
      const nowLabel = new Date().toLocaleTimeString(lang === 'de' ? 'de-DE' : 'en-US', {
        hour: '2-digit',
        minute: '2-digit',
      });
      const detail = await callRpc('start_live_meeting', {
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

  const handleSearchSelect = async (target: SearchTarget) => {
    setSearchOpen(false);
    if (target.kind === 'person') {
      setPersonFocus({ id: target.personId, nonce: Date.now() });
      setActiveNav('people');
      return;
    }
    if (target.kind === 'context') {
      setActiveNav('context');
      return;
    }
    try {
      const detail = await callRpc('get_meeting_detail', { meetingId: target.meetingId });
      if (!detail) return;
      setSelectedMeeting(detail);
      setActiveNav('meetings');
      if (target.segmentId) {
        setJumpToTranscriptSignal({ segmentId: target.segmentId, nonce: Date.now() });
      } else if (detail.meeting.enhanced_markdown.trim()) {
        setSwitchToEnhancedNonce((n) => n + 1);
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  const handleUndoTrash = async (item: TrashItem) => {
    setLastTrashed(null);
    try {
      const res = await callRpc('restore_trash_item', { id: item.id });
      if (!res.restored) return;
      setData((prev) => (prev ? { ...prev, meetings: res.meetings, persons: res.persons } : prev));
      if (item.kind === 'meeting') {
        setSelectedMeeting(await callRpc('get_meeting_detail', { meetingId: item.item_id }));
      } else {
        setPersonFocus({ id: item.item_id, nonce: Date.now() });
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  // ⌘N / ⇧⌘E: both jump to an already running recording instead of starting a second one
  const openLiveMeeting = async (meetingId: string) => {
    const detail = await callRpc('get_meeting_detail', { meetingId });
    setSelectedMeeting(detail);
    setActiveNav('meetings');
  };

  const handleNewMeetingShortcut = async () => {
    if (busy) return;
    const live = data.meetings.find((m) => m.status === 'live');
    try {
      await (live ? openLiveMeeting(live.id) : handleStartAdhocMeeting());
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  const handleStopMeetingShortcut = async () => {
    // The button saves notes and switches tabs itself, so the shortcut goes through it
    const stopBtn = document.querySelector<HTMLButtonElement>('#stop-live-meeting-btn');
    if (stopBtn) {
      stopBtn.click();
      return;
    }
    const live = data.meetings.find((m) => m.status === 'live');
    if (!live) return;
    try {
      await openLiveMeeting(live.id);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  const handleStartScheduledMeeting = async (meetingId: string) => {
    setBusy(true);
    try {
      const detail = await callRpc('start_live_meeting', {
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
    const ai_settings = await callRpc('save_ai_settings', {
      settings: { ...data.ai_settings, default_meeting_template_id: templateId },
    });
    setData((prev) => (prev ? { ...prev, ai_settings } : prev));
  };

  const handleResetTemplate = async (id: string) => {
    const templates = await callRpc('reset_meeting_template', { id });
    setData((prev) => (prev ? { ...prev, templates } : prev));
  };

  const isAiRunCancelledError = (err: unknown) =>
    String(err instanceof Error ? err.message : err).includes('AI_RUN_CANCELLED');

  const handleCancelChat = async (threadId: string) => {
    setStreamingByThread((prev) => {
      if (!(threadId in prev)) return prev;
      const next = { ...prev };
      delete next[threadId];
      return next;
    });
    try {
      await callRpc('cancel_ai_run', { scope: 'chat', targetId: threadId });
    } catch {
      // Ignore if run already finished
    }
  };

  const handleCancelMeetingAi = async (meetingId: string) => {
    try {
      await callRpc('cancel_ai_run', { scope: 'meeting', targetId: meetingId });
    } catch {
      // Ignore if run already finished
    }
  };

  const handleRunGlobalChat = async (input: string, recipeSlug?: string) => {
    setChatBusy(true);
    try {
      await callRpc('run_chat_or_recipe', {
        input,
        recipeSlug,
        threadId: workspaceThreadId,
        scope: chatScope?.scope,
      });
      const updated = await callRpc('get_chat_messages', {
        threadId: workspaceThreadId,
      });
      setGlobalMessages(updated);
      await refreshChatThreads();
      await refreshBootstrap();
    } catch (err) {
      if (!isAiRunCancelledError(err)) {
        throw err;
      }
      const updated = await callRpc('get_chat_messages', {
        threadId: workspaceThreadId,
      }).catch(() => null);
      if (updated) setGlobalMessages(updated);
    } finally {
      setChatBusy(false);
    }
  };

  const handleRunUnifiedChat = async (input: string, recipeSlug?: string) => {
    setChatBusy(true);
    const targetMeetingId = activeDockContext.meetingId ?? undefined;
    const targetThreadId = activeDockThreadId;
    try {
      await callRpc('run_chat_or_recipe', {
        meetingId: targetMeetingId,
        input,
        recipeSlug,
        scope: activeDockContext.scope,
        threadId: targetThreadId,
      });
      if (targetMeetingId && useMeetingThread) {
        await refreshBootstrap(targetMeetingId);
      } else {
        const updated = await callRpc('get_chat_messages', {
          threadId: targetThreadId,
        });
        setGlobalMessages(updated);
        await refreshBootstrap(targetMeetingId);
      }
      await refreshChatThreads();
    } catch (err) {
      if (!isAiRunCancelledError(err)) {
        throw err;
      }
      if (targetMeetingId && useMeetingThread) {
        await refreshBootstrap(targetMeetingId);
      } else {
        const updated = await callRpc('get_chat_messages', {
          threadId: targetThreadId,
        }).catch(() => null);
        if (updated) setGlobalMessages(updated);
      }
    } finally {
      setChatBusy(false);
    }
  };

  const handleSelectDockThread = async (threadId: string) => {
    const chosen = dockThreads.find((th) => th.thread_id === threadId);
    if (chosen?.meeting_id) {
      const detail = await callRpc('get_meeting_detail', {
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
    const msgs = await callRpc('get_chat_messages', { threadId });
    setWorkspaceThreadId(threadId);
    setDockThreadOverride(threadId);
    setGlobalMessages(msgs);
    setChatScope(null);
    setScopeBroadened(true);
  };

  const openChatThread = async (threadId: string) => {
    try {
      await handleSelectDockThread(threadId);
      await refreshChatThreads();
      setDockOpen(true);
    } catch (err) {
      setChatLoadError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleNewDockThread = () => {
    const freshId = `chat:${Date.now()}_${Math.random().toString(36).slice(2, 7)}`;
    setWorkspaceThreadId(freshId);
    setDockThreadOverride(freshId);
    setGlobalMessages([]);
  };

  const handleDeleteDockThread = async (threadId: string) => {
    const nextThreads = await callRpc('delete_chat_thread', {
      threadId,
    });
    setDockThreads(nextThreads);
    if (workspaceThreadId === threadId || dockThreadOverride === threadId) {
      setWorkspaceThreadId('global:workspace');
      setDockThreadOverride(null);
      const msgs = await callRpc('get_chat_messages', {
        threadId: 'global:workspace',
      });
      setGlobalMessages(msgs);
    }
  };

  const handleUpsertVocabulary = async (entry: VocabularyUpsert) => {
    const vocabulary = await callRpc('upsert_vocabulary', entry);
    setData((prev) => (prev ? { ...prev, vocabulary } : prev));
  };

  const handleDeleteVocabulary = async (id: string) => {
    const vocabulary = await callRpc('delete_vocabulary', { id });
    setData((prev) => (prev ? { ...prev, vocabulary } : prev));
  };

  const handleToggleSystemVoiceTyping = async (withScreenContext = false) => {
    const res = await callRpc('toggle_voice_typing', {
      mode: 'system',
      withScreenContext,
    });
    if (res.dictations) {
      setData((prev) => (prev ? { ...prev, dictations: res.dictations! } : prev));
    }
    setVoiceTypingState((prev) =>
      res.active
        ? {
            active: true,
            mode: 'system',
            status: withScreenContext
              ? lang === 'de'
                ? 'Kontext-Diktat hört zu…'
                : 'Context Dictation listening…'
              : lang === 'de'
                ? 'Voice Typing hört zu…'
                : 'Voice Typing listening…',
            text: null,
            target_app: null,
            with_screen_context: withScreenContext,
          }
        : // The status of a voice edit arrives as an event and says more than the entry.
          res.entry && !res.entry.context?.edited_selection
          ? {
              active: false,
              mode: 'system',
              status: res.entry.pasted
                ? `In ${res.entry.target_app} eingefügt`
                : 'Diktat gespeichert',
              text: res.entry.cleaned_text,
              target_app: res.entry.target_app,
              with_screen_context: prev?.with_screen_context ?? withScreenContext,
            }
          : prev,
    );
  };

  const zoomToastEl = zoomToastVisible ? (
    <div id="ui-zoom-toast" className="ui-zoom-toast" role="status" aria-live="polite">
      {Math.round(uiZoom * 100)} %
    </div>
  ) : null;

  if (isHoverStandalone) {
    return (
      <>
        <HoverModal
          open
          standaloneWindow
          lang={lang}
          frontSnapshot={data.snapshots[0]}
          recipes={data.recipes}
          messages={globalMessages}
          streamingText={globalStreamText}
          busy={chatBusy}
          onClose={() => {}}
          onExecute={handleRunGlobalChat}
          onCancel={() => void handleCancelChat(workspaceThreadId)}
          aiSettings={data.ai_settings}
          ollamaModels={data.ollama_models}
          onSaveAiSettings={async (settings) => {
            const saved = await callRpc('save_ai_settings', { settings });
            setData((prev) => (prev ? { ...prev, ai_settings: saved } : prev));
          }}
          onFetchProviderModels={(provider) => callRpc('list_provider_models', { provider })}
        />
        {zoomToastEl}
      </>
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
      <AppSidebar
        lang={lang}
        navCollapsed={navCollapsed}
        activeNav={activeNav}
        theme={theme}
        status={status}
        mcpPort={data.mcp_policy.http_port}
        counts={{
          meetings: data.meetings.length,
          episodes: data.episodes.length,
          persons: data.persons.length,
          recipesAndTemplates:
            data.recipes.length +
            (data.templates?.length ?? 0) +
            (data.ai_settings.voice_typing_templates?.length ?? 0),
          contextTaskSuggestions: (data.context_tasks ?? []).filter(
            (t) => t.status === 'suggested',
          ).length,
        }}
        updateVersion={updateInfo?.update_available ? updateInfo.latest_version : null}
        onTitlebarMouseDown={handleTitlebarMouseDown}
        onToggleNavCollapsed={() => setNavCollapsed((v) => !v)}
        onExpandSidebar={() => setNavCollapsed(false)}
        onToggleTheme={() => setTheme((prev) => (prev === 'light' ? 'dark' : 'light'))}
        onPause={handlePause}
        onSelectNav={setActiveNav}
        onOpenRecipes={() => {
          setRecipesInitialTab('recipes');
          setActiveNav('recipes');
        }}
        onOpenSearch={() => setSearchOpen(true)}
      />

      {/* Main View Canvas */}
      <main className={activeNav === 'meetings' ? 'workspace-main workspace-main-flush' : 'workspace-main'}>
        {activeNav === 'today' && (
          <TodayView
            lang={lang}
            currentUserName={data.profile.display_name}
            userProfile={data.profile}
            persons={data.persons}
            faviconMap={faviconMap}
            permissions={data.permissions}
            telemetry={data.telemetry}
            meetings={data.meetings}
            episodes={data.episodes}
            contextTasks={data.context_tasks ?? []}
            highlightContextTasksNonce={contextTasksHighlightNonce}
            onStartAdhocMeeting={handleStartAdhocMeeting}
            onStartScheduledMeeting={handleStartScheduledMeeting}
            onOpenMeeting={async (id) => {
              const detail = await callRpc('get_meeting_detail', {
                meetingId: id,
              });
              setSelectedMeeting(detail);
              setActiveNav('meetings');
            }}
            onToggleActionItem={async (meetingId, actionId) => {
              const detail = await callRpc('toggle_action_item', {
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
            onUpdateContextTaskStatus={async (id, status) => {
              const context_tasks = await callRpc('update_context_task_status', { id, status });
              setData((prev) => (prev ? { ...prev, context_tasks } : prev));
            }}
            onDeleteContextTask={async (id) => {
              const context_tasks = await callRpc('delete_context_task', { id });
              setData((prev) => (prev ? { ...prev, context_tasks } : prev));
            }}
            onScanContextTasks={async () => {
              const res = await callRpc('scan_context_tasks_now');
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      context_tasks: res.tasks,
                      meetings: res.meetings ?? prev.meetings,
                    }
                  : prev,
              );
            }}
            onOpenContextTaskSettings={() => handleGuideNavigate('settings', 'tasks')}
            onOpenTasks={() => {
              setTasksInitialFilter('open');
              setTasksNavNonce((n) => n + 1);
              setActiveNav('tasks');
            }}
            onOpenContext={() => setActiveNav('context')}
            onRequestPermission={async (kind) => {
              const updated = await callRpc('request_permission', { kind });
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

        {activeNav === 'tasks' && (
          <TasksView
            lang={lang}
            currentUserName={data.profile.display_name}
            currentUserEmail={data.profile.email}
            meetings={data.meetings}
            contextTasks={data.context_tasks ?? []}
            initialFilter={tasksInitialFilter}
            navNonce={tasksNavNonce}
            onToggleMeetingActionItem={async (meetingId, actionId) => {
              const detail = await callRpc('toggle_action_item', {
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
            onDeleteMeetingActionItem={async (meetingId, actionId) => {
              const detail = await callRpc('delete_action_item', {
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
            onUpdateContextTaskStatus={async (id, status) => {
              const context_tasks = await callRpc('update_context_task_status', { id, status });
              setData((prev) => (prev ? { ...prev, context_tasks } : prev));
            }}
            onDeleteContextTask={async (id) => {
              const context_tasks = await callRpc('delete_context_task', { id });
              setData((prev) => (prev ? { ...prev, context_tasks } : prev));
            }}
            onCreateTask={async ({ task, dueHint, owner, projectTag }) => {
              const created = await callRpc('create_manual_task', {
                task,
                dueDate: dueHint,
                owner,
                projectTag,
              });
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      context_tasks: [
                        created,
                        ...(prev.context_tasks ?? []).filter((t) => t.id !== created.id),
                      ],
                    }
                  : prev,
              );
              return created;
            }}
            onEditTask={async (item, { task, dueHint, owner, projectTag }) => {
              if (item.contextTaskId) {
                const edited = await callRpc('edit_context_task', {
                  id: item.contextTaskId,
                  task,
                  dueHint,
                  owner,
                  projectTag,
                });
                setData((prev) =>
                  prev
                    ? {
                        ...prev,
                        context_tasks: (prev.context_tasks ?? []).map((t) =>
                          t.id === edited.id ? edited : t,
                        ),
                      }
                    : prev,
                );
              } else if (item.meetingId && item.actionId) {
                const { meetingId, actionId } = item;
                const detail = await callRpc('edit_action_item', {
                  meetingId,
                  actionId,
                  task,
                  dueHint,
                  owner,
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
              }
            }}
            onLoadContextTaskScreenshot={async (id) => {
              const res = await callRpc('get_context_task_screenshot', { id });
              return res?.image_data_url ?? null;
            }}
            onLoadDismissedContextTasks={() =>
              callRpc('list_context_tasks', { status: 'dismissed', limit: 100 })
            }
            onScanContextTasks={async () => {
              const res = await callRpc('scan_context_tasks_now');
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      context_tasks: res.tasks,
                      meetings: res.meetings ?? prev.meetings,
                    }
                  : prev,
              );
              return {
                created: res.created.length,
                completed: res.completed_count ?? 0,
              };
            }}
            onOpenMeeting={async (id) => {
              const detail = await callRpc('get_meeting_detail', {
                meetingId: id,
              });
              setSelectedMeeting(detail);
              setActiveNav('meetings');
            }}
            onOpenSettings={() => handleGuideNavigate('settings', 'tasks')}
          />
        )}

        {activeNav === 'meetings' && (
          <MeetingWorkspace
            mediaImport={{ ...mediaImport, recording: status.mode === 'recording_meeting' }}
            lang={lang}
            platform={data.permissions.platform}
            contentWidth={meetingContentWidth}
            meetings={data.meetings}
            templates={data.templates ?? []}
            defaultTemplateId={defaultTemplateId}
            folders={data.folders ?? []}
            persons={data.persons}
            userProfile={data.profile}
            faviconMap={faviconMap}
            selectedDetail={selectedMeeting}
            recordingLevel={recordingLevel}
            jumpToTranscriptSignal={jumpToTranscriptSignal}
            switchToEnhancedNonce={switchToEnhancedNonce}
            busy={busy || enhancingMeetingId === selectedMeeting?.meeting.id}
            enhancingMeetingId={enhancingMeetingId}
            onCancelMeetingAi={handleCancelMeetingAi}
            navCollapsed={navCollapsed}
            onSetNavCollapsed={setNavCollapsed}
            onSelectMeeting={async (id) => {
              const detail = await callRpc('get_meeting_detail', {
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
                const res = await callRpc(
                  'delete_meeting',
                  { meetingId },
                );
                setData((prev) => (prev ? { ...prev, meetings: res.meetings } : prev));
                setLastTrashed(res.trash_item);
                if (deletingSelected) {
                  const nextId = res.meetings[0]?.id;
                  if (nextId) {
                    const detail = await callRpc('get_meeting_detail', {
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
              const detail = await callRpc('update_meeting_title', {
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
                const detail = await callRpc('simulate_live_meeting_activity', {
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
              setEnhancingMeetingId(meetingId);
              try {
                const detail = await callRpc('stop_and_summarize_meeting', {
                  meetingId,
                });
                setSelectedMeeting(detail);
                setRecordingLevel(null);
                await refreshBootstrap(meetingId);
              } catch (err) {
                if (!isAiRunCancelledError(err)) {
                  throw err;
                }
                setRecordingLevel(null);
                await refreshBootstrap(meetingId);
              } finally {
                setEnhancingMeetingId((prev) => (prev === meetingId ? null : prev));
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
              const detail = await callRpc('update_meeting_enhanced_notes', {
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
                const detail = await callRpc('restore_meeting_note_revision', {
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
            onRefreshMeetingPrep={async (meetingId) => {
              const detail = await callRpc('refresh_meeting_prep_brief', {
                meetingId,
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
            }}
            onEnhanceMeeting={async (meetingId) => {
              setEnhancingMeetingId(meetingId);
              try {
                await callRpc('enhance_meeting', { meetingId });
                await refreshBootstrap(meetingId);
              } catch (err) {
                if (!isAiRunCancelledError(err)) {
                  throw err;
                }
                await refreshBootstrap(meetingId);
              } finally {
                setEnhancingMeetingId((prev) => (prev === meetingId ? null : prev));
              }
            }}
            onSetMeetingTemplate={async (meetingId, templateId, regenerate) => {
              if (regenerate) {
                setEnhancingMeetingId(meetingId);
              } else {
                setBusy(true);
              }
              try {
                const res = await callRpc(
                  'set_meeting_template',
                  { meetingId, templateId, regenerate },
                );
                if (res.detail) setSelectedMeeting(res.detail);
                setData((prev) => (prev ? { ...prev, meetings: res.meetings } : prev));
              } catch (err) {
                if (!isAiRunCancelledError(err)) {
                  throw err;
                }
                await refreshBootstrap(meetingId);
              } finally {
                if (regenerate) {
                  setEnhancingMeetingId((prev) => (prev === meetingId ? null : prev));
                } else {
                  setBusy(false);
                }
              }
            }}
            onSaveTemplate={async (template) => {
              const templates = await callRpc('save_meeting_template', {
                template,
              });
              setData((prev) => (prev ? { ...prev, templates } : prev));
            }}
            onDeleteTemplate={async (id) => {
              const templates = await callRpc('delete_meeting_template', { id });
              setData((prev) => (prev ? { ...prev, templates } : prev));
            }}
            onResetTemplate={handleResetTemplate}
            onSetDefaultTemplate={handleSetDefaultTemplate}
            onOpenTemplateManager={() => {
              setRecipesInitialTab('templates');
              setActiveNav('recipes');
            }}
            onSaveFolder={async (folder) => {
              const folders = await callRpc('save_meeting_folder', { folder });
              setData((prev) => (prev ? { ...prev, folders } : prev));
            }}
            onDeleteFolder={async (id) => {
              const res = await callRpc(
                'delete_meeting_folder',
                { id },
              );
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
            }}
            onSetMeetingFolders={async (meetingId, folderIds) => {
              const res = await callRpc('set_meeting_folders', { meetingId, folderIds });
              if (res.detail) setSelectedMeeting(res.detail);
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
            }}
            onAddMeetingsToFolder={async (meetingIds, folderId) => {
              const res = await callRpc(
                'add_meetings_to_folder',
                { meetingIds, folderId },
              );
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
            }}
            onAddSeriesAutoFolder={async (folderId, seriesKey) => {
              const res = await callRpc(
                'add_series_auto_folder',
                { folderId, seriesKey },
              );
              setData((prev) =>
                prev ? { ...prev, folders: res.folders, meetings: res.meetings } : prev,
              );
              if (selectedMeeting) {
                const detail = await callRpc('get_meeting_detail', {
                  meetingId: selectedMeeting.meeting.id,
                });
                if (detail) setSelectedMeeting(detail);
              }
            }}
            onStartScopedChat={(scope, label) => {
              setChatScope({ scope, label });
              setScopeBroadened(false);
              setDockOpen(true);
            }}
            onToggleActionItem={async (meetingId, actionId) => {
              const detail = await callRpc('toggle_action_item', {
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
              const detail = await callRpc('assign_speaker', {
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
              const res = await callRpc(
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
              const res = await callRpc(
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
              const res = await callRpc(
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
              const res = await callRpc(
                'capture_meeting_screenshare',
                { meetingId },
              );
              if (res.detail) {
                setSelectedMeeting(res.detail);
              }
              return res.captured;
            }}
            onDeleteScreenShare={async (meetingId, frameId) => {
              const detail = await callRpc('delete_screenshare_frame', {
                meetingId,
                frameId,
              });
              if (detail) {
                setSelectedMeeting(detail);
                setData((prev) =>
                  prev
                    ? {
                        ...prev,
                        meetings: prev.meetings.map((m) =>
                          m.id === meetingId
                            ? { ...m, screenshare_count: detail.screenshares.length }
                            : m,
                        ),
                      }
                    : prev,
                );
              }
            }}
            onAddParticipant={async (meetingId, displayName, email, personId, company) => {
              const res = await callRpc(
                'add_meeting_participant',
                { meetingId, displayName, email, personId, company },
              );
              if (res.detail) {
                setSelectedMeeting(res.detail);
              }
              setData((prev) => (prev ? { ...prev, persons: res.persons } : prev));
            }}
            onRemoveParticipant={async (meetingId, speakerLabel) => {
              const detail = await callRpc('remove_meeting_participant', {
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
            diagnostics={data.context_diagnostics ?? []}
            onRefresh={() => refreshBootstrap()}
            onOpenSettings={() => setActiveNav('settings')}
            onClearDiagnostics={async () => {
              await callRpc('clear_context_diagnostics');
              setData((prev) => (prev ? { ...prev, context_diagnostics: [] } : prev));
            }}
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
              callRpc('preview_privacy_filter', {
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
            key={personFocus?.nonce}
            initialPersonId={personFocus?.id}
            lang={lang}
            persons={data.persons}
            meetings={data.meetings}
            onUpsertPerson={async (input) => {
              const persons = await callRpc('upsert_person', {
                id: input.id,
                fullName: input.fullName,
                email: input.email,
                company: input.company,
                roleNotes: input.roleNotes,
              });
              setData((prev) => (prev ? { ...prev, persons } : prev));
            }}
            onDeletePerson={async (personId) => {
              const res = await callRpc('delete_person', { personId });
              setData((prev) => (prev ? { ...prev, persons: res.persons } : prev));
              setLastTrashed(res.trash_item);
            }}
            onResetPersonVoiceprint={async (personId) => {
              const persons = await callRpc('reset_person_voiceprint', { personId });
              setData((prev) => (prev ? { ...prev, persons } : prev));
            }}
            onActiveContextChange={setActiveContactContext}
            onChatWithPerson={(person) => {
              setChatScope({
                scope: { person_id: person.id },
                label: person.full_name,
              });
              setScopeBroadened(false);
              setDockOpen(true);
            }}
            onChatWithCompany={(companyName, meetingIds) => {
              setChatScope({
                scope: { meeting_ids: meetingIds },
                label: companyName,
              });
              setScopeBroadened(false);
              setDockOpen(true);
            }}
            onOpenMeeting={async (id) => {
              const detail = await callRpc('get_meeting_detail', {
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
            aiSettings={data.ai_settings}
            onSaveAiSettings={async (settings) => {
              const saved = await callRpc('save_ai_settings', { settings });
              setData((prev) => (prev ? { ...prev, ai_settings: saved } : prev));
            }}
            onSaveRecipe={async (recipe: Recipe) => {
              const recipes = await callRpc('save_recipe', { recipe });
              setData((prev) => (prev ? { ...prev, recipes } : prev));
            }}
            onDeleteRecipe={async (id: string) => {
              const recipes = await callRpc('delete_recipe', { id });
              setData((prev) => (prev ? { ...prev, recipes } : prev));
            }}
            onRunRecipeInToday={async (slug: string) => {
              setActiveNav('today');
              await handleRunGlobalChat(slug, slug);
            }}
            scheduleRefreshNonce={scheduleNonce}
            onOpenChatThread={(threadId) => void openChatThread(threadId)}
            onSaveTemplate={async (template) => {
              const templates = await callRpc('save_meeting_template', {
                template,
              });
              setData((prev) => (prev ? { ...prev, templates } : prev));
            }}
            onDeleteTemplate={async (id) => {
              const templates = await callRpc('delete_meeting_template', { id });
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
              const saved = await callRpc('save_user_profile', { profile });
              setData((prev) => (prev ? { ...prev, profile: saved } : prev));
            }}
            onEnrollSelfVoiceprint={async () => {
              const saved = await callRpc('enroll_self_voiceprint', { durationSecs: 5 });
              const telemetry = await callRpc('get_daemon_telemetry');
              setData((prev) => (prev ? { ...prev, profile: saved, telemetry } : prev));
            }}
            onUpsertVocabulary={handleUpsertVocabulary}
            onDeleteVocabulary={handleDeleteVocabulary}
            onToggleLearnedPref={async (id, isActive) => {
              const learned_preferences = await callRpc(
                'toggle_learned_preference',
                { id, isActive },
              );
              setData((prev) => (prev ? { ...prev, learned_preferences } : prev));
            }}
            onAddLearnedPref={async (category, factText) => {
              const learned_preferences = await callRpc(
                'add_learned_preference',
                { category, factText },
              );
              setData((prev) => (prev ? { ...prev, learned_preferences } : prev));
            }}
            onDeleteLearnedPref={async (id) => {
              const learned_preferences = await callRpc(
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
            searchTarget={settingsSearchTarget}
            onSearchTargetShown={clearSettingsSearchTarget}
            onOpenSearch={() => setSettingsSearchOpen(true)}
            onTrashRestored={({ meetings, persons }) =>
              setData((prev) => (prev ? { ...prev, meetings, persons } : prev))
            }
            onCompanyLogosChanged={() => {
              requestedFaviconDomainsRef.current.clear();
              setFaviconMap({});
              setFaviconReloadNonce((n) => n + 1);
            }}
            initialNavNonce={settingsNavNonce}
            profile={data.profile}
            permissions={data.permissions}
            telemetry={data.telemetry}
            aiSettings={data.ai_settings}
            nemotronModels={data.nemotron_models ?? []}
            ollamaModels={data.ollama_models}
            calendarFeeds={data.calendar_feeds}
            dictations={data.dictations ?? []}
            vocabulary={data.vocabulary}
            onUpsertVocabulary={handleUpsertVocabulary}
            onDeleteVocabulary={handleDeleteVocabulary}
            voiceTypingActive={Boolean(voiceTypingState?.active)}
            updateInfo={updateInfo}
            updateProgress={updateProgress}
            mcpPolicy={data.mcp_policy}
            mcpSnippets={data.mcp_snippets}
            mcpAuditLogs={data.mcp_audit_logs}
            privacyShield={data.privacy_shield}
            onSaveProfile={async (profile: UserProfile) => {
              const saved = await callRpc('save_user_profile', { profile });
              setData((prev) => (prev ? { ...prev, profile: saved } : prev));
            }}
            onSaveAiSettings={async (settings: AiProviderSettings) => {
              const ai_settings = await callRpc('save_ai_settings', {
                settings,
              });
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onSetApiKey={async (provider, apiKey) => {
              const ai_settings = await callRpc('set_api_key', {
                provider,
                apiKey,
              });
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onDeleteApiKey={async (provider) => {
              const ai_settings = await callRpc('delete_api_key', { provider });
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onUpsertCustomLlmEndpoint={async (endpoint) => {
              const ai_settings = await callRpc('upsert_custom_llm_endpoint', endpoint);
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onDeleteCustomLlmEndpoint={async (id) => {
              const ai_settings = await callRpc('delete_custom_llm_endpoint', { id });
              setData((prev) => (prev ? { ...prev, ai_settings } : prev));
            }}
            onTestProvider={(provider) =>
              callRpc('test_provider_connection', { provider })
            }
            onFetchProviderModels={(provider) =>
              callRpc('list_provider_models', { provider })
            }
            onDownloadNemotronModel={async (modelId) => {
              const info = await callRpc('download_nemotron_model', { modelId });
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
            onDeleteNemotronModel={async (modelId) => {
              const models = await callRpc('delete_nemotron_model', { modelId });
              const fallbackId =
                models.find((m) => m.installed)?.id ?? 'cohere-transcribe-2-q8_0';
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      nemotron_models: models,
                      ai_settings:
                        prev.ai_settings.nemotron_model_id === modelId
                          ? { ...prev.ai_settings, nemotron_model_id: fallbackId }
                          : prev.ai_settings,
                    }
                  : prev,
              );
              return models;
            }}
            onRefreshSttCatalog={async () => {
              const models = await callRpc('refresh_stt_model_catalog', {});
              setData((prev) => (prev ? { ...prev, nemotron_models: models } : prev));
              return models;
            }}
            onAddCustomGgufModel={async (payload) => {
              const res = await callRpc('add_custom_gguf_model', payload);
              setData((prev) => (prev ? { ...prev, nemotron_models: res.models } : prev));
              return res.model;
            }}
            onRemoveCustomGgufModel={async (modelId) => {
              const models = await callRpc('remove_custom_gguf_model', { modelId });
              const fallbackId =
                models.find((m) => m.installed)?.id ?? 'cohere-transcribe-2-q8_0';
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      nemotron_models: models,
                      ai_settings:
                        prev.ai_settings.nemotron_model_id === modelId
                          ? { ...prev.ai_settings, nemotron_model_id: fallbackId }
                          : prev.ai_settings,
                    }
                  : prev,
              );
              return models;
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
            onSetVoiceTypingContextShortcut={async (shortcut) => {
              const display = await setNativeVoiceTypingContextShortcut(shortcut);
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      ai_settings: { ...prev.ai_settings, voice_typing_context_shortcut: shortcut },
                      telemetry: { ...prev.telemetry, voice_typing_context_shortcut: display },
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
            onToggleVoiceTyping={() => handleToggleSystemVoiceTyping(false)}
            onToggleContextVoiceTyping={() => handleToggleSystemVoiceTyping(true)}
            onAddCalendarFeed={async (name, icsUrl) => {
              const calendar_feeds = await callRpc('add_calendar_feed', {
                name,
                icsUrl,
              });
              setData((prev) => (prev ? { ...prev, calendar_feeds } : prev));
              await refreshBootstrap();
            }}
            onDeleteCalendarFeed={async (id) => {
              const calendar_feeds = await callRpc('delete_calendar_feed', {
                id,
              });
              setData((prev) => (prev ? { ...prev, calendar_feeds } : prev));
            }}
            onSyncCalendars={async () => {
              await callRpc('sync_calendars');
              await refreshBootstrap();
            }}
            onScanContextTasks={async () => {
              const res = await callRpc('scan_context_tasks_now');
              setData((prev) =>
                prev
                  ? {
                      ...prev,
                      context_tasks: res.tasks,
                      meetings: res.meetings ?? prev.meetings,
                    }
                  : prev,
              );
              return {
                created: res.created.length,
                completed: res.completed_count ?? 0,
              };
            }}
            onOpenGranolaImport={() => setGranolaImportOpen(true)}
            onOpenSetupGuide={() => setSetupGuideOpen(true)}
            onOpenShortcutHelp={() => setShortcutHelpOpen(true)}
            onOpenPolishTemplates={() => {
              setRecipesInitialTab('polish');
              setActiveNav('recipes');
            }}
            onToggleAutostart={async (enabled) => {
              const active = await setNativeAutostart(enabled);
              setData((prev) =>
                prev ? { ...prev, telemetry: { ...prev.telemetry, autostart_enabled: active } } : prev,
              );
            }}
            usageStats={usageStats}
            onSetUsageStatsEnabled={handleSetUsageStatsEnabled}
            onToggleHideDockIcon={async (hidden) => {
              const active = await setNativeHideDockIcon(hidden);
              setData((prev) =>
                prev ? { ...prev, telemetry: { ...prev.telemetry, hide_dock_icon: active } } : prev,
              );
            }}
            onCheckUpdates={async () => {
              const res = await callRpc('check_for_updates');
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
              const updated = await callRpc('request_permission', { kind });
              setData((prev) => (prev ? { ...prev, permissions: updated } : prev));
            }}
            onRefreshPermissions={refreshPermissions}
            onClearDemoData={async () => {
              await callRpc('clear_demo_data');
              await refreshBootstrap();
            }}
            onSaveMcpPolicy={async (policy: McpGovernancePolicy) => {
              const saved = await callRpc('save_mcp_policy', { policy });
              setData((prev) => (prev ? { ...prev, mcp_policy: saved } : prev));
            }}
            onUpdatePrivacyShieldSettings={async (patch) => {
              const resp = await callRpc('save_privacy_shield_settings', patch);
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
              const resp = await callRpc('set_privacy_app_included', { name, bundleId, included });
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
              const resp = await callRpc('set_privacy_website_included', { domain, included });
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
              const resp = await callRpc('add_privacy_app', { name, bundleId, included });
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
              const resp = await callRpc('add_privacy_website', { domain, included });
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
              const resp = await callRpc('remove_privacy_custom_item', { kind, ruleId, identifier });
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
              const rules = await callRpc('toggle_privacy_rule', { id, isEnabled });
              const shield = await callRpc('get_privacy_shield_state');
              setData((prev) =>
                prev ? { ...prev, privacy_rules: rules, privacy_shield: shield } : prev,
              );
            }}
            onAddPrivacyRule={async (kind, pattern, description) => {
              const rules = await callRpc('upsert_privacy_rule', {
                kind,
                pattern,
                description,
              });
              const shield = await callRpc('get_privacy_shield_state');
              setData((prev) =>
                prev ? { ...prev, privacy_rules: rules, privacy_shield: shield } : prev,
              );
            }}
            onDeletePrivacyRule={async (id) => {
              const rules = await callRpc('delete_privacy_rule', { id });
              const shield = await callRpc('get_privacy_shield_state');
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
          <VoiceTypingWebPill
            lang={lang}
            voiceTypingState={voiceTypingState}
            aiSettings={data.ai_settings}
            onCancel={() => {
              void callRpc('cancel_dictation');
            }}
            onInsert={handleToggleSystemVoiceTyping}
            onSelectPolish={async (params) => {
              const saved = await callRpc('set_voice_typing_polish', params);
              setData((prev) => (prev ? { ...prev, ai_settings: saved } : prev));
            }}
          />
        )}

      {/* App-Wide Unified Floating Command & Chat Dock (Variant C · ⌘K) */}
      <UnifiedCommandDock
        lang={lang}
        open={dockOpen}
        onOpenChange={setDockOpen}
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
          const detail = await callRpc('get_meeting_detail', {
            meetingId: id,
          });
          setSelectedMeeting(detail);
          setActiveNav('meetings');
        }}
        onApplyToNotes={
          activeDockContext.meetingId
            ? async (markdown) => {
                const mid = activeDockContext.meetingId!;
                const detail = await callRpc('update_meeting_enhanced_notes', {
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
        busy={chatBusy}
        onExecuteChat={handleRunUnifiedChat}
        onCancelChat={() => void handleCancelChat(activeDockThreadId)}
        aiSettings={data.ai_settings}
        ollamaModels={data.ollama_models}
        onSaveAiSettings={async (settings) => {
          const saved = await callRpc('save_ai_settings', { settings });
          setData((prev) => (prev ? { ...prev, ai_settings: saved } : prev));
        }}
        onFetchProviderModels={(provider) => callRpc('list_provider_models', { provider })}
      />

      {/* In-app keyboard shortcuts + overview (? / ⌘/) */}
      <AppShortcuts
        lang={lang}
        helpOpen={shortcutHelpOpen}
        onHelpOpenChange={setShortcutHelpOpen}
        onNavigate={(nav) => {
          if (nav === 'recipes') setRecipesInitialTab('recipes');
          setActiveNav(nav);
        }}
        onNewMeeting={() => void handleNewMeetingShortcut()}
        onStopMeeting={() => void handleStopMeetingShortcut()}
        onToggleSidebar={() => setNavCollapsed((v) => !v)}
        onSearchSettings={() => setSettingsSearchOpen(true)}
        onSearchAll={() => setSearchOpen(true)}
        onLeaveChat={() => setDockOpen(false)}
      />

      {searchOpen && (
        <GlobalSearch
          lang={lang}
          meetings={data.meetings}
          persons={data.persons}
          onClose={() => setSearchOpen(false)}
          onSelect={(target) => void handleSearchSelect(target)}
        />
      )}

      {/* Hidden in the settings, where the trash itself can restore or delete the item */}
      {lastTrashed && activeNav !== 'settings' && (
        <TrashUndoToast
          lang={lang}
          item={lastTrashed}
          onUndo={(item) => void handleUndoTrash(item)}
          onDismiss={() => setLastTrashed(null)}
        />
      )}

      {settingsSearchOpen && (
        <SettingsSearch
          lang={lang}
          onClose={() => setSettingsSearchOpen(false)}
          onSelect={(entry) => {
            setSettingsSearchOpen(false);
            setSettingsSearchTarget(entry);
            setActiveNav('settings');
          }}
        />
      )}

      {/* In-window Hover Overlay Modal (for Web Preview & In-Window ⌥ Space) */}
      <HoverModal
        open={hoverOpen}
        lang={lang}
        frontSnapshot={data.snapshots[0]}
        recipes={data.recipes}
        messages={globalMessages}
        streamingText={globalStreamText}
        busy={chatBusy}
        onClose={() => setHoverOpen(false)}
        onExecute={handleRunGlobalChat}
        onCancel={() => void handleCancelChat(workspaceThreadId)}
        aiSettings={data.ai_settings}
        ollamaModels={data.ollama_models}
        onSaveAiSettings={async (settings) => {
          const saved = await callRpc('save_ai_settings', { settings });
          setData((prev) => (prev ? { ...prev, ai_settings: saved } : prev));
        }}
        onFetchProviderModels={(provider) => callRpc('list_provider_models', { provider })}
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
            const resp = await callRpc('import_granola_files', { files, targetFolderId });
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
            const resp = await callRpc('import_local_granola_cache', { targetFolderId });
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
          const detail = await callRpc('get_meeting_detail', {
            meetingId,
          });
          setSelectedMeeting(detail);
          setActiveNav('meetings');
        }}
      />

      {setupGuideAutoChecked &&
        !setupGuideOpen &&
        usageStats?.available &&
        !usageStats.notice_shown && (
          <UsageStatsNotice lang={lang} stats={usageStats} onDecide={handleSetUsageStatsEnabled} />
        )}

      {/* Interactive Setup & Feature Walkthrough Guide (Non-Blocking Docked Assistant) */}
      <SetupGuide
        lang={lang}
        open={setupGuideOpen}
        data={data}
        usageStats={usageStats}
        onSetUsageStatsEnabled={handleSetUsageStatsEnabled}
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
          const updated = await callRpc('request_permission', { kind });
          setData((prev) => (prev ? { ...prev, permissions: updated } : prev));
        }}
        onRefreshPermissions={refreshPermissions}
        onToggleVoiceTyping={handleToggleSystemVoiceTyping}
        onOpenGranolaImport={() => setGranolaImportOpen(true)}
        onStartAdhocMeeting={handleStartAdhocMeeting}
      />

      {zoomToastEl}
      {chatLoadError && (
        <div id="chat-load-error" className="ui-zoom-toast" role="alert">
          {lang === 'de' ? 'Chat nicht geladen' : 'Chat not loaded'}: {chatLoadError}
        </div>
      )}
    </div>
  );
};
