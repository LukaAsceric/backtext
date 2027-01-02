import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Mic,
  Square,
  Sparkles,
  Users,
  Monitor,
  CheckSquare,
  Plus,
  PanelLeft,
  Trash2,
  AlertCircle,
  Settings as SettingsIcon,
  Radio,
  X,
  Search,
  Folder,
  FolderPlus,
  MessageSquare,
  Pencil,
  Eye,
  SplitSquareVertical,
  History,
  ArrowUpRight,
  Repeat,
  LayoutTemplate,
  ListChecks,
  Maximize2,
  Minimize2,
  RotateCcw,
  RefreshCw,
  Upload,
  Merge,
  Camera,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Loader2,
} from 'lucide-react';
import type {
  ChatScope,
  Language,
  Meeting,
  MeetingDetail,
  MeetingFolder,
  MeetingNoteRevision,
  MeetingTemplate,
  Person,
  RecordingAudioLevel,
  UserProfile,
} from '../types';
import { formatDurationMs, sourceBadgeLabel, t } from '../lib/i18n';
import { LLM_PROVIDER_LABELS } from '../lib/llmProviders';
import { resolveMeetingCompanies } from '../lib/peopleMatching';
import { CompanyLogoBadge } from '../components/CompanyLogoBadge';
import { FormattedMarkdown } from '../components/FormattedMarkdown';
import { RichNotepad } from '../components/RichNotepad';
import { PersonCombobox } from '../components/PersonCombobox';
import { MeetingExportMenu } from '../components/MeetingExportMenu';
import { CheatSheetTab } from '../components/CheatSheetTab';
import type { MeetingTabKey } from '../lib/appShortcuts';
import { useMeetingTextMatches } from '../hooks/useTextSearch';
import { MeetingMoreMenu, type MeetingMenuItem } from '../components/MeetingMoreMenu';
import { handleTitlebarMouseDown } from '../lib/ipc';
import { buildNotesExport, buildTranscriptExport } from '../lib/meetingExport';
import { MediaImportButton } from '../components/MediaImportButton';
import { MediaImportProgress } from '../components/MediaImportProgress';
import { isImportRunning, type MediaImportControls } from '../hooks/useMediaImport';

export interface MeetingTemplateDraft {
  id?: string;
  name_de: string;
  name_en?: string;
  description_de: string;
  description_en?: string;
  icon_key?: string;
  sections_prompt: string;
}

interface MeetingWorkspaceProps {
  lang: Language;
  platform: string;
  contentWidth: 'standard' | 'wide' | 'full';
  meetings: Meeting[];
  templates: MeetingTemplate[];
  defaultTemplateId: string;
  folders: MeetingFolder[];
  persons: Person[];
  userProfile?: Pick<UserProfile, 'email' | 'organization'> | null;
  faviconMap?: Record<string, string | null>;
  selectedDetail: MeetingDetail | null;
  recordingLevel: RecordingAudioLevel | null;
  jumpToTranscriptSignal?: { segmentId: string; nonce: number } | null;
  switchToEnhancedNonce?: number;
  busy: boolean;
  enhancingMeetingId?: string | null;
  onCancelMeetingAi?: (meetingId: string) => void;
  navCollapsed: boolean;
  onSetNavCollapsed: (collapsed: boolean) => void;
  onSelectMeeting: (id: string) => Promise<void>;
  onStartAdhocMeeting: () => Promise<void>;
  onStartScheduledMeeting: (meetingId: string) => Promise<void>;
  onDeleteMeeting: (meetingId: string) => Promise<void>;
  onRenameMeeting: (meetingId: string, title: string) => Promise<void>;
  onSimulateLiveStep: (meetingId: string) => Promise<void>;
  onStopMeeting: (meetingId: string) => Promise<void>;
  onSaveUserNotes: (meetingId: string, notes: string) => Promise<void>;
  onSaveEnhancedNotes: (meetingId: string, enhancedMarkdown: string) => Promise<void>;
  onRestoreNoteRevision: (meetingId: string, revisionId: string) => Promise<void>;
  onEnhanceMeeting: (meetingId: string) => Promise<void>;
  onRefreshMeetingPrep?: (meetingId: string) => Promise<void>;
  onSetMeetingTemplate: (meetingId: string, templateId: string, regenerate: boolean) => Promise<void>;
  onSaveTemplate: (tpl: MeetingTemplateDraft) => Promise<void>;
  onDeleteTemplate: (id: string) => Promise<void>;
  onResetTemplate: (id: string) => Promise<void>;
  onSetDefaultTemplate: (id: string) => Promise<void>;
  onOpenTemplateManager: () => void;
  onSaveFolder: (folder: { id?: string; name: string; color: string; description?: string }) => Promise<void>;
  onDeleteFolder: (id: string) => Promise<void>;
  onSetMeetingFolders: (meetingId: string, folderIds: string[]) => Promise<void>;
  onAddMeetingsToFolder: (meetingIds: string[], folderId: string) => Promise<void>;
  onAddSeriesAutoFolder: (folderId: string, seriesKey: string) => Promise<void>;
  onStartScopedChat: (scope: ChatScope, label: string) => void;
  onToggleActionItem: (meetingId: string, actionId: string) => Promise<void>;
  onAssignSpeaker: (
    meetingId: string,
    speakerLabel: string,
    personName: string,
    email?: string,
    company?: string,
  ) => Promise<void>;
  onMergeSpeakers: (
    meetingId: string,
    sourceSpeakerLabel: string,
    targetSpeakerLabel: string,
  ) => Promise<void>;
  onUndoSpeakerMerge?: (meetingId: string, mergeId: string) => Promise<void>;
  onReassignTranscriptSegments?: (
    meetingId: string,
    segmentIds: string[],
    opts: {
      personName?: string;
      email?: string;
      company?: string;
      targetSpeakerLabel?: string;
    },
  ) => Promise<void>;
  onCaptureScreenShare?: (meetingId: string) => Promise<boolean>;
  onDeleteScreenShare?: (meetingId: string, frameId: string) => Promise<void>;
  onAddParticipant: (
    meetingId: string,
    displayName: string,
    email?: string,
    personId?: string,
    company?: string,
  ) => Promise<void>;
  onRemoveParticipant: (meetingId: string, speakerLabel: string) => Promise<void>;
  onOpenSettings: () => void;
  onOpenGranolaImport?: () => void;
  mediaImport?: MediaImportControls;
}

const FOLDER_COLORS = ['#2F6B53', '#B85838', '#B87C2E', '#4F6D8A', '#7A5488'];

function formatRevisionProvider(raw: string, lang: Language): string {
  const clean = (raw || '').trim();
  if (!clean) return lang === 'de' ? 'Unbekanntes Modell' : 'Unknown Model';
  if (clean === 'local_hybrid_synthesizer') {
    return lang === 'de' ? 'Lokale Offline-Synthese' : 'Local Offline Synthesis';
  }
  if (clean === 'local_rewrite_fallback') {
    return lang === 'de' ? 'Lokale Überarbeitung' : 'Local Rewrite';
  }
  if (clean === 'Manuelle Bearbeitung') {
    return lang === 'de' ? 'Manuelle Bearbeitung' : 'Manual Edit';
  }
  if (clean === 'Bestehende Version') {
    return lang === 'de' ? 'Vorherige Fassung' : 'Previous Version';
  }
  const colonIdx = clean.indexOf(':');
  if (colonIdx > 0) {
    const provider = clean.slice(0, colonIdx).toLowerCase();
    const model = clean.slice(colonIdx + 1);
    const providerMap: Record<string, string> = {
      anthropic: 'Anthropic',
      openai: 'OpenAI',
      gemini: 'Google Gemini',
      openrouter: 'OpenRouter',
      primalabs: 'PrimaLabs',
      ollama: 'Ollama',
      claude_cli: 'Claude Code',
      codex_cli: 'ChatGPT / Codex',
      antigravity_cli: 'Antigravity',
    };
    const label = providerMap[provider] ?? LLM_PROVIDER_LABELS[provider] ?? provider;
    return model ? `${label} · ${model}` : label;
  }
  return clean;
}

function formatRevisionTrigger(kind: string, lang: Language): string {
  switch (kind) {
    case 'rewrite':
      return lang === 'de' ? 'KI-Rewrite' : 'AI Rewrite';
    case 'manual_edit':
      return lang === 'de' ? 'Bearbeitet' : 'Edited';
    case 'restore':
      return lang === 'de' ? 'Wiederhergestellt' : 'Restored';
    case 'import':
      return 'Import';
    default:
      return lang === 'de' ? 'KI-Synthese' : 'AI Summary';
  }
}

function formatRevisionTimestamp(iso: string, lang: Language): string {
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  return dt.toLocaleString(lang === 'de' ? 'de-DE' : 'en-US', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function chronologicalBucket(
  m: Meeting,
  lang: Language,
): { key: string; label: string; order: number } {
  if (m.status === 'live') {
    return { key: 'live', label: lang === 'de' ? 'Live' : 'Live', order: 0 };
  }
  const dt = new Date(m.started_at);
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfYesterday = startOfToday - 86_400_000;
  const startOfWeek = startOfToday - 6 * 86_400_000;
  const ts = dt.getTime();

  if (ts >= startOfToday) {
    return { key: 'today', label: lang === 'de' ? 'Heute' : 'Today', order: 1 };
  }
  if (ts >= startOfYesterday) {
    return { key: 'yesterday', label: lang === 'de' ? 'Gestern' : 'Yesterday', order: 2 };
  }
  if (ts >= startOfWeek) {
    return { key: 'week', label: lang === 'de' ? 'Diese Woche' : 'This Week', order: 3 };
  }
  return { key: 'older', label: lang === 'de' ? 'Älter' : 'Older', order: 4 };
}

function formatHumanDuration(durationMs: number, lang: Language): string {
  const totalSecs = Math.max(1, Math.round(durationMs / 1000));
  if (totalSecs < 60) {
    return lang === 'de' ? `${totalSecs} Sek.` : `${totalSecs}s`;
  }
  const totalMins = Math.round(totalSecs / 60);
  if (totalMins < 60) {
    return lang === 'de' ? `${totalMins} Min.` : `${totalMins} min`;
  }
  const hours = Math.floor(totalMins / 60);
  const remMins = totalMins % 60;
  if (remMins === 0) {
    return lang === 'de' ? `${hours} Std.` : `${hours}h`;
  }
  return lang === 'de' ? `${hours} Std. ${remMins} Min.` : `${hours}h ${remMins}m`;
}

function formatMeetingListDuration(
  m: Meeting,
  lang: Language,
  recordingLevel: RecordingAudioLevel | null,
): string {
  if (m.status === 'live') {
    if (recordingLevel && recordingLevel.meeting_id === m.id && recordingLevel.elapsed_secs > 0) {
      return formatHumanDuration(recordingLevel.elapsed_secs * 1000, lang);
    }
    const startedMs = Date.parse(m.started_at);
    if (!Number.isNaN(startedMs)) {
      const elapsed = Date.now() - startedMs;
      if (elapsed >= 1_000 && elapsed < 24 * 60 * 60 * 1000) {
        return formatHumanDuration(elapsed, lang);
      }
    }
    return lang === 'de' ? 'Läuft' : 'Live';
  }

  let durMs = typeof m.duration_ms === 'number' && m.duration_ms > 0 ? m.duration_ms : 0;
  if (durMs <= 0 && m.ended_at) {
    const startMs = Date.parse(m.started_at);
    const endMs = Date.parse(m.ended_at);
    if (!Number.isNaN(startMs) && !Number.isNaN(endMs) && endMs > startMs) {
      const diff = endMs - startMs;
      if (diff < 24 * 60 * 60 * 1000) {
        durMs = diff;
      }
    }
  }

  if (m.status === 'scheduled') {
    const base = lang === 'de' ? 'Geplant' : 'Scheduled';
    return durMs > 0 ? `${base} · ${formatHumanDuration(durMs, lang)}` : base;
  }

  return durMs > 0 ? formatHumanDuration(durMs, lang) : '';
}

export const MeetingWorkspace: React.FC<MeetingWorkspaceProps> = ({
  lang,
  platform,
  contentWidth,
  meetings,
  templates,
  defaultTemplateId,
  folders,
  persons,
  userProfile = null,
  faviconMap = {},
  selectedDetail,
  recordingLevel,
  jumpToTranscriptSignal,
  switchToEnhancedNonce,
  busy,
  enhancingMeetingId = null,
  onCancelMeetingAi,
  navCollapsed,
  onSetNavCollapsed,
  onSelectMeeting,
  onStartAdhocMeeting,
  onStartScheduledMeeting,
  onDeleteMeeting,
  onRenameMeeting,
  onSimulateLiveStep,
  onStopMeeting,
  onSaveUserNotes,
  onSaveEnhancedNotes,
  onRestoreNoteRevision,
  onEnhanceMeeting,
  onRefreshMeetingPrep,
  onSetMeetingTemplate,
  onSaveTemplate,
  onDeleteTemplate,
  onResetTemplate,
  onSetDefaultTemplate,
  onOpenTemplateManager,
  onSaveFolder,
  onDeleteFolder,
  onSetMeetingFolders,
  onAddMeetingsToFolder,
  onAddSeriesAutoFolder,
  onStartScopedChat,
  onToggleActionItem,
  onAssignSpeaker,
  onMergeSpeakers,
  onUndoSpeakerMerge,
  onReassignTranscriptSegments,
  onCaptureScreenShare,
  onDeleteScreenShare,
  onAddParticipant,
  onRemoveParticipant,
  onOpenSettings,
  onOpenGranolaImport,
  mediaImport,
}) => {
  const current = selectedDetail?.meeting ?? null;
  const isLive = current?.status === 'live';
  const isEnhancingCurrent = Boolean(current && enhancingMeetingId === current.id);
  const [enhancingSecs, setEnhancingSecs] = useState(0);

  useEffect(() => {
    if (!isEnhancingCurrent) {
      setEnhancingSecs(0);
      return;
    }
    setEnhancingSecs(0);
    const id = window.setInterval(() => {
      setEnhancingSecs((s) => s + 1);
    }, 1000);
    return () => window.clearInterval(id);
  }, [isEnhancingCurrent, current?.id]);

  const [isNarrow, setIsNarrow] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth <= 1060 : false,
  );
  const [sidebarOpen, setSidebarOpen] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth > 1060 && !isLive : true,
  );
  const [activeTab, setActiveTab] = useState<MeetingTabKey>('notes');
  const [draftNotes, setDraftNotes] = useState('');
  const [draftEnhanced, setDraftEnhanced] = useState('');
  const [editingEnhanced, setEditingEnhanced] = useState(false);
  const [showRawCompare, setShowRawCompare] = useState(false);
  const [showRevisions, setShowRevisions] = useState(false);
  const [previewRevisionId, setPreviewRevisionId] = useState<string | null>(null);
  const [draftTitle, setDraftTitle] = useState('');
  const [saveState, setSaveState] = useState<'idle' | 'saving' | 'saved'>('idle');
  const [enhancedSaveState, setEnhancedSaveState] = useState<'idle' | 'saving' | 'saved'>('idle');
  const [refreshingPrep, setRefreshingPrep] = useState(false);
  const [mergingSpeakerLabel, setMergingSpeakerLabel] = useState<string | null>(null);
  const [undoingMergeId, setUndoingMergeId] = useState<string | null>(null);
  const [capturingScreen, setCapturingScreen] = useState(false);
  const [deletingFrameId, setDeletingFrameId] = useState<string | null>(null);
  const [lightboxFrameId, setLightboxFrameId] = useState<string | null>(null);

  const noteRevisions: MeetingNoteRevision[] = useMemo(
    () => selectedDetail?.note_revisions ?? [],
    [selectedDetail?.note_revisions],
  );
  const speakerMerges = selectedDetail?.speaker_merges ?? [];
  const previewRevision = useMemo(
    () => (previewRevisionId ? noteRevisions.find((r) => r.id === previewRevisionId) ?? null : null),
    [noteRevisions, previewRevisionId],
  );

  // Sidebar search, folder filter & multi-select state
  const [searchQuery, setSearchQuery] = useState('');
  const textMatches = useMeetingTextMatches(searchQuery);
  const [activeFolderId, setActiveFolderId] = useState<string | null>(null);
  const [showNewFolderForm, setShowNewFolderForm] = useState(false);
  const [newFolderName, setNewFolderName] = useState('');
  const [newFolderColor, setNewFolderColor] = useState(FOLDER_COLORS[0]);
  const [multiSelectMode, setMultiSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [bulkFolderId, setBulkFolderId] = useState('');

  // Popovers & Modals
  const [showPeoplePopover, setShowPeoplePopover] = useState(false);
  const [showFolderPopover, setShowFolderPopover] = useState(false);
  const [showSeriesCard, setShowSeriesCard] = useState(false);
  const [templateModalOpen, setTemplateModalOpen] = useState(false);
  const [tplDraft, setTplDraft] = useState<MeetingTemplateDraft>({
    name_de: '',
    description_de: '',
    sections_prompt:
      '### Kurzüberblick\n### Kernpunkte\n### Entscheidungen & Action Items',
  });

  const [editingTranscriptTurnKey, setEditingTranscriptTurnKey] = useState<string | null>(null);
  const [transcriptEditScope, setTranscriptEditScope] = useState<'speaker' | 'turn'>('speaker');
  const [highlightedSegmentId, setHighlightedSegmentId] = useState<string | null>(null);

  const saveTimerRef = useRef<number | null>(null);
  const enhancedSaveTimerRef = useRef<number | null>(null);
  const highlightTimerRef = useRef<number | null>(null);
  const lastMeetingIdRef = useRef<string | null>(null);
  const autoFocusedLiveIdRef = useRef<string | null>(null);

  // Track narrow/half-screen viewports so the meeting list automatically becomes a slide-over drawer
  useEffect(() => {
    const onResize = () => {
      const narrow = window.innerWidth <= 1060;
      setIsNarrow((prev) => {
        if (prev !== narrow) {
          setSidebarOpen(!narrow && !isLive);
        }
        return narrow;
      });
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, [isLive]);

  // Meeting Focus Mode: automatically collapse BOTH main navigation & meeting list when a live meeting starts
  useEffect(() => {
    if (isLive && current?.id && autoFocusedLiveIdRef.current !== current.id) {
      autoFocusedLiveIdRef.current = current.id;
      setSidebarOpen(false);
      onSetNavCollapsed(true);
    }
  }, [isLive, current?.id, onSetNavCollapsed]);

  const isFocusMode = !sidebarOpen && navCollapsed;

  const toggleFocusMode = () => {
    if (isFocusMode) {
      onSetNavCollapsed(false);
      setSidebarOpen(!isNarrow);
    } else {
      onSetNavCollapsed(true);
      setSidebarOpen(false);
    }
  };

  // Sync editor state and pick the most helpful default tab when switching meetings
  useEffect(() => {
    if (!current) return;
    if (lastMeetingIdRef.current !== current.id) {
      lastMeetingIdRef.current = current.id;
      setDraftNotes(current.raw_user_notes ?? '');
      setDraftEnhanced(current.enhanced_markdown ?? '');
      setEditingEnhanced(false);
      setShowRevisions(false);
      setPreviewRevisionId(null);
      setDraftTitle(current.title ?? '');
      setShowPeoplePopover(false);
      setShowFolderPopover(false);
      setEditingTranscriptTurnKey(null);
      setHighlightedSegmentId(null);
      setLightboxFrameId(null);
      setSaveState('idle');
      setEnhancedSaveState('idle');
      if (current.status === 'live') {
        setActiveTab('notes');
      } else if (current.enhanced_markdown) {
        setActiveTab('enhanced');
      } else {
        setActiveTab('notes');
      }
    }
  }, [current]);

  const screenshareImages = useMemo(
    () => (selectedDetail?.screenshares ?? []).filter((f) => Boolean(f.image_data_url)),
    [selectedDetail?.screenshares],
  );
  const activeLightboxIndex = useMemo(
    () =>
      lightboxFrameId ? screenshareImages.findIndex((f) => f.id === lightboxFrameId) : -1,
    [lightboxFrameId, screenshareImages],
  );
  const activeLightboxFrame =
    activeLightboxIndex >= 0 ? screenshareImages[activeLightboxIndex] : null;

  useEffect(() => {
    if (!activeLightboxFrame || screenshareImages.length === 0) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setLightboxFrameId(null);
      } else if (e.key === 'ArrowRight' && screenshareImages.length > 1) {
        e.preventDefault();
        const nextIdx = (activeLightboxIndex + 1) % screenshareImages.length;
        setLightboxFrameId(screenshareImages[nextIdx].id);
      } else if (e.key === 'ArrowLeft' && screenshareImages.length > 1) {
        e.preventDefault();
        const prevIdx =
          (activeLightboxIndex - 1 + screenshareImages.length) % screenshareImages.length;
        setLightboxFrameId(screenshareImages[prevIdx].id);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [activeLightboxFrame, activeLightboxIndex, screenshareImages]);

  // Close the template modal on Escape
  useEffect(() => {
    if (!templateModalOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      e.preventDefault();
      setTemplateModalOpen(false);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [templateModalOpen]);

  const handleDeleteScreenShare = async (frameId: string) => {
    if (!current || !onDeleteScreenShare || deletingFrameId) return;
    let nextLightboxId = lightboxFrameId;
    if (lightboxFrameId === frameId) {
      const idx = screenshareImages.findIndex((f) => f.id === frameId);
      const remaining = screenshareImages.filter((f) => f.id !== frameId);
      if (remaining.length === 0) {
        nextLightboxId = null;
      } else {
        nextLightboxId = remaining[Math.min(idx >= 0 ? idx : 0, remaining.length - 1)].id;
      }
    }
    setDeletingFrameId(frameId);
    try {
      await onDeleteScreenShare(current.id, frameId);
      if (lightboxFrameId === frameId) {
        setLightboxFrameId(nextLightboxId);
      }
    } finally {
      setDeletingFrameId(null);
    }
  };

  const currentId = current?.id;
  const currentEnhanced = current?.enhanced_markdown;
  const currentTitle = current?.title;

  // Keep enhanced draft synced when updated externally (e.g., via /rewrite or template regeneration)
  useEffect(() => {
    if (
      currentId &&
      typeof currentEnhanced === 'string' &&
      document.activeElement?.id !== 'enhanced-notes-editor'
    ) {
      setDraftEnhanced((prev) => (prev === currentEnhanced ? prev : currentEnhanced));
    }
  }, [currentId, currentEnhanced]);

  // Keep title synced if renamed externally
  useEffect(() => {
    if (
      currentId &&
      typeof currentTitle === 'string' &&
      document.activeElement?.id !== 'meeting-title-input'
    ) {
      setDraftTitle((prev) => (prev === currentTitle ? prev : currentTitle));
    }
  }, [currentId, currentTitle]);

  const scheduleAutoSave = (meetingId: string, nextText: string) => {
    setSaveState('saving');
    if (saveTimerRef.current) {
      window.clearTimeout(saveTimerRef.current);
    }
    saveTimerRef.current = window.setTimeout(async () => {
      try {
        await onSaveUserNotes(meetingId, nextText);
        setSaveState('saved');
      } catch {
        setSaveState('idle');
      }
    }, 650);
  };

  const scheduleEnhancedAutoSave = (meetingId: string, nextMd: string) => {
    setEnhancedSaveState('saving');
    if (enhancedSaveTimerRef.current) {
      window.clearTimeout(enhancedSaveTimerRef.current);
    }
    enhancedSaveTimerRef.current = window.setTimeout(async () => {
      try {
        await onSaveEnhancedNotes(meetingId, nextMd);
        setEnhancedSaveState('saved');
      } catch {
        setEnhancedSaveState('idle');
      }
    }, 650);
  };

  useEffect(() => {
    return () => {
      if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
      if (enhancedSaveTimerRef.current) window.clearTimeout(enhancedSaveTimerRef.current);
      if (highlightTimerRef.current) window.clearTimeout(highlightTimerRef.current);
    };
  }, []);

  // Scroll & highlight the exact transcript segment when a Granola-style [MM:SS] citation is clicked
  const handleJumpToTranscript = (segmentId: string) => {
    setActiveTab('transcript');
    setHighlightedSegmentId(segmentId);
    if (highlightTimerRef.current) {
      window.clearTimeout(highlightTimerRef.current);
    }
    window.setTimeout(() => {
      const el = document.getElementById(`transcript-seg-${segmentId}`);
      if (el) {
        el.scrollIntoView({ behavior: 'smooth', block: 'center' });
      }
    }, 60);
    highlightTimerRef.current = window.setTimeout(() => {
      setHighlightedSegmentId((prev) => (prev === segmentId ? null : prev));
    }, 3400);
  };

  useEffect(() => {
    if (jumpToTranscriptSignal?.segmentId) {
      handleJumpToTranscript(jumpToTranscriptSignal.segmentId);
    }
  }, [jumpToTranscriptSignal?.segmentId, jumpToTranscriptSignal?.nonce]);

  useEffect(() => {
    if (switchToEnhancedNonce && switchToEnhancedNonce > 0) {
      setActiveTab('enhanced');
    }
  }, [switchToEnhancedNonce]);

  // Filtered + chronologically grouped meetings for sidebar
  const groupedMeetings = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const filtered = meetings.filter((m) => {
      if (activeFolderId && !(m.folder_ids ?? []).includes(activeFolderId)) {
        return false;
      }
      if (!q) return true;
      const inTitle = m.title.toLowerCase().includes(q);
      const inSummary = (m.executive_summary ?? '').toLowerCase().includes(q);
      const inNotes = (m.raw_user_notes ?? '').toLowerCase().includes(q);
      const inParticipants = m.participants.some((p) =>
        p.display_name.toLowerCase().includes(q),
      );
      return (
        inTitle || inSummary || inNotes || inParticipants || textMatches.has(m.id)
      );
    });

    const buckets = new Map<string, { label: string; order: number; items: Meeting[] }>();
    for (const m of filtered) {
      const b = chronologicalBucket(m, lang);
      const existing = buckets.get(b.key);
      if (existing) {
        existing.items.push(m);
      } else {
        buckets.set(b.key, { label: b.label, order: b.order, items: [m] });
      }
    }
    return Array.from(buckets.values()).sort((a, b) => a.order - b.order);
  }, [meetings, searchQuery, activeFolderId, lang, textMatches]);

  // Previous meeting in the same recurring series (Feature 2.9)
  const previousInSeries = useMemo(() => {
    if (!current?.series_key) return null;
    const currentTs = new Date(current.started_at).getTime();
    const sameSeries = meetings
      .filter(
        (m) =>
          m.id !== current.id &&
          m.series_key &&
          m.series_key === current.series_key &&
          new Date(m.started_at).getTime() < currentTs,
      )
      .sort((a, b) => new Date(b.started_at).getTime() - new Date(a.started_at).getTime());
    return sameSeries[0] ?? null;
  }, [meetings, current]);

  // Person IDs already linked in this meeting (excluded from the "Add participant" combobox)
  const existingParticipantPersonIds = useMemo(() => {
    if (!current) return [];
    return current.participants
      .map((p) => p.person_id)
      .filter((id): id is string => Boolean(id));
  }, [current]);

  const activeFolder = useMemo(
    () => folders.find((f) => f.id === activeFolderId) ?? null,
    [folders, activeFolderId],
  );

  const currentFolderIds = useMemo(
    () => current?.folder_ids ?? [],
    [current?.folder_ids],
  );
  const currentFolders = useMemo(
    () => folders.filter((f) => currentFolderIds.includes(f.id)),
    [folders, currentFolderIds],
  );

  const activeRecLevel =
    isLive && recordingLevel && recordingLevel.meeting_id === current?.id ? recordingLevel : null;

  const hasExistingTranscript = Boolean(
    selectedDetail && (selectedDetail.transcript.length > 0 || (current?.transcript_count ?? 0) > 0),
  );

  // Bei geplanten Meetings steht in den KI-Notizen höchstens die Vorbereitung.
  const hasAiNotes = Boolean(
    current && current.status !== 'scheduled' && current.enhanced_markdown.trim(),
  );

  const startOrResumeRecording = async () => {
    if (!current) return;
    await onStartScheduledMeeting(current.id);
    if (activeTab === 'enhanced') setActiveTab('notes');
  };

  const enhanceNotes = async () => {
    if (!current) return;
    setActiveTab('enhanced');
    await onEnhanceMeeting(current.id);
  };

  const openTemplateModal = () => {
    setTplDraft({
      name_de: '',
      description_de: '',
      sections_prompt:
        '### Kontext & Ziel\n### Wichtigste Entscheidungen\n### Risiken & Blocker\n### Action Items',
    });
    setTemplateModalOpen(true);
  };

  // Ansichten, die zu den KI-Notizen gehören: aus einem anderen Tab immer einblenden.
  const toggleEnhancedPanel = (visible: boolean, setVisible: (next: boolean) => void) => {
    const next = activeTab !== 'enhanced' || !visible;
    setActiveTab('enhanced');
    setVisible(next);
  };

  const moreMenuItems: MeetingMenuItem[] = [];
  if (!isLive && hasExistingTranscript) {
    moreMenuItems.push({
      id: 'start-or-resume-recording-btn',
      label: t(lang, 'resumeRecording'),
      icon: <Mic size={14} />,
      disabled: busy || isEnhancingCurrent,
      onSelect: () => void startOrResumeRecording(),
    });
  }
  if (!isLive && (hasAiNotes || !hasExistingTranscript)) {
    moreMenuItems.push({
      id: 'reenhance-meeting-btn',
      label: hasAiNotes
        ? lang === 'de'
          ? 'KI-Notizen neu erstellen'
          : 'Regenerate AI notes'
        : t(lang, 'reEnhance'),
      icon: <Sparkles size={14} />,
      disabled: busy || isEnhancingCurrent,
      onSelect: () => void enhanceNotes(),
    });
  }
  const notesItems: MeetingMenuItem[] = [];
  if (noteRevisions.length > 0) {
    notesItems.push({
      id: 'toggle-revisions-btn',
      label:
        lang === 'de'
          ? `Frühere Versionen (${noteRevisions.length})`
          : `Earlier versions (${noteRevisions.length})`,
      icon: <History size={14} />,
      checked: activeTab === 'enhanced' && showRevisions,
      onSelect: () =>
        toggleEnhancedPanel(showRevisions, (next) => {
          setShowRevisions(next);
          if (!next) setPreviewRevisionId(null);
        }),
    });
  }
  if (current?.raw_user_notes.trim()) {
    notesItems.push({
      id: 'toggle-raw-compare-btn',
      label: lang === 'de' ? 'Eigene Notizen einblenden' : 'Show my notes',
      icon: <SplitSquareVertical size={14} />,
      checked: activeTab === 'enhanced' && showRawCompare,
      onSelect: () => toggleEnhancedPanel(showRawCompare, setShowRawCompare),
    });
  }
  notesItems.push({
    id: 'open-template-modal-btn',
    label: lang === 'de' ? 'Vorlagen verwalten' : 'Manage templates',
    icon: <LayoutTemplate size={14} />,
    onSelect: openTemplateModal,
  });
  const viewItem: MeetingMenuItem = {
    id: 'meeting-focus-mode-btn',
    label: lang === 'de' ? 'Fokus-Modus' : 'Focus mode',
    icon: <Maximize2 size={14} />,
    checked: isFocusMode,
    onSelect: toggleFocusMode,
  };
  // Im schmalen Fenster sind Menü und Liste ohnehin eingeklappt.
  for (const group of isNarrow ? [notesItems] : [notesItems, [viewItem]]) {
    group.forEach((item, i) =>
      moreMenuItems.push({ ...item, separated: i === 0 && moreMenuItems.length > 0 }),
    );
  }

  const priorDurationMs = useMemo(
    () => selectedDetail?.transcript.reduce((max, s) => Math.max(max, s.end_ms), 0) ?? 0,
    [selectedDetail?.transcript],
  );

  const elapsedDisplay = activeRecLevel
    ? formatDurationMs(activeRecLevel.elapsed_secs * 1000)
    : formatDurationMs(priorDurationMs);

  const toggleSelectedId = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  return (
    <div className="granola-shell">
      <div
        className={`granola-layout ${!sidebarOpen || isNarrow ? 'sidebar-collapsed' : ''}`}
      >
        {sidebarOpen && isNarrow && (
          <div
            className="granola-drawer-backdrop"
            onClick={() => setSidebarOpen(false)}
          />
        )}
        {/* Collapsible Meeting List with Search, Folders, Grouping & Multi-Select */}
        {sidebarOpen && (
          <aside className={`granola-list-pane ${isNarrow ? 'overlay-drawer' : ''}`}>
            <div
              className="granola-list-header"
              data-tauri-drag-region
              onMouseDown={handleTitlebarMouseDown}
            >
              <span style={{ fontWeight: 600, fontSize: 13 }}>
                {lang === 'de' ? 'Meetings' : 'Meetings'}
              </span>
              <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                {isNarrow && (
                  <button
                    type="button"
                    className="mini-btn"
                    title={lang === 'de' ? 'Schließen' : 'Close'}
                    onClick={() => setSidebarOpen(false)}
                  >
                    <X size={12} />
                  </button>
                )}
                {onOpenGranolaImport && (
                  <button
                    type="button"
                    id="open-granola-import-btn"
                    className="mini-btn"
                    title={
                      lang === 'de'
                        ? 'Granola-Export importieren (.csv, .json, .md, .zip)'
                        : 'Import Granola export (.csv, .json, .md, .zip)'
                    }
                    onClick={onOpenGranolaImport}
                  >
                    <Upload size={12} />
                  </button>
                )}
                {mediaImport && (
                  <MediaImportButton
                    lang={lang}
                    disabled={mediaImport.recording || isImportRunning(mediaImport.state)}
                    onImport={mediaImport.onImport}
                  />
                )}
                <button
                  type="button"
                  id="toggle-multiselect-btn"
                  className={`mini-btn ${multiSelectMode ? 'active-choice' : ''}`}
                  title={
                    lang === 'de'
                      ? 'Mehrfachauswahl für Ordner & Multi-Meeting-Chat'
                      : 'Multi-select for folders & multi-meeting chat'
                  }
                  onClick={() => {
                    setMultiSelectMode((v) => !v);
                    setSelectedIds([]);
                  }}
                >
                  <ListChecks size={12} />
                </button>
                <button
                  type="button"
                  id="new-meeting-btn"
                  className="btn btn-recording"
                  style={{ padding: '5px 10px', fontSize: 12 }}
                  onClick={onStartAdhocMeeting}
                >
                  <Plus size={13} />
                  {lang === 'de' ? 'Neu' : 'New'}
                </button>
              </div>
            </div>

            {mediaImport && (
              <MediaImportProgress
                lang={lang}
                state={mediaImport.state}
                onCancel={mediaImport.onCancel}
                onDismiss={mediaImport.onDismiss}
              />
            )}

            {/* Live Meeting Search */}
            <div className="sidebar-search-box">
              <Search size={12} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
              <input
                id="meeting-search-input"
                className="sidebar-search-input"
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder={lang === 'de' ? 'Meetings durchsuchen…' : 'Search meetings…'}
              />
              {searchQuery && (
                <button
                  type="button"
                  className="icon-ghost-btn"
                  style={{ opacity: 1 }}
                  onClick={() => setSearchQuery('')}
                >
                  <X size={11} />
                </button>
              )}
            </div>

            {/* Folder Filter Strip + Quick Folder Creator */}
            <div className="folder-filter-strip">
              <button
                type="button"
                id="folder-filter-all"
                className={`folder-pill ${activeFolderId === null ? 'active' : ''}`}
                onClick={() => setActiveFolderId(null)}
              >
                {lang === 'de' ? 'Alle' : 'All'}
                <span className="mono-ts">{meetings.length}</span>
              </button>
              {folders.map((fld) => (
                <div
                  key={fld.id}
                  className={`folder-pill-wrap ${activeFolderId === fld.id ? 'active' : ''}`}
                >
                  <button
                    type="button"
                    className={`folder-pill ${activeFolderId === fld.id ? 'active' : ''}`}
                    onClick={() =>
                      setActiveFolderId((prev) => (prev === fld.id ? null : fld.id))
                    }
                    title={fld.description || fld.name}
                  >
                    <span className="folder-dot" style={{ background: fld.color }} />
                    <span>{fld.name}</span>
                    <span className="mono-ts">{fld.meeting_count}</span>
                  </button>
                  {activeFolderId === fld.id && (
                    <button
                      type="button"
                      id={`chat-folder-btn-${fld.id}`}
                      className="folder-chat-trigger"
                      title={
                        lang === 'de'
                          ? `Mit allen Meetings im Ordner „${fld.name}“ chatten`
                          : `Chat with all meetings in "${fld.name}"`
                      }
                      onClick={() =>
                        onStartScopedChat(
                          { folder_id: fld.id },
                          `${lang === 'de' ? 'Ordner' : 'Folder'}: ${fld.name}`,
                        )
                      }
                    >
                      <MessageSquare size={10} />
                    </button>
                  )}
                </div>
              ))}
              <button
                type="button"
                id="new-folder-toggle-btn"
                className="folder-pill folder-pill-add"
                onClick={() => setShowNewFolderForm((v) => !v)}
                title={lang === 'de' ? 'Neuen Ordner anlegen' : 'Create folder'}
              >
                <FolderPlus size={11} />
              </button>
            </div>

            {showNewFolderForm && (
              <form
                className="new-folder-inline"
                onSubmit={async (e) => {
                  e.preventDefault();
                  if (!newFolderName.trim()) return;
                  await onSaveFolder({ name: newFolderName.trim(), color: newFolderColor });
                  setNewFolderName('');
                  setShowNewFolderForm(false);
                }}
              >
                <input
                  id="new-folder-name-input"
                  className="input-field"
                  style={{ padding: '4px 8px', fontSize: 12 }}
                  value={newFolderName}
                  onChange={(e) => setNewFolderName(e.target.value)}
                  placeholder={lang === 'de' ? 'Ordnername…' : 'Folder name…'}
                  autoFocus
                />
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginTop: 6 }}>
                  <div style={{ display: 'flex', gap: 5 }}>
                    {FOLDER_COLORS.map((c) => (
                      <button
                        key={c}
                        type="button"
                        onClick={() => setNewFolderColor(c)}
                        style={{
                          width: 14,
                          height: 14,
                          borderRadius: 99,
                          background: c,
                          border: newFolderColor === c ? '2px solid var(--text-primary)' : 'none',
                          cursor: 'pointer',
                        }}
                      />
                    ))}
                  </div>
                  <div style={{ display: 'flex', gap: 4 }}>
                    <button type="submit" id="save-new-folder-btn" className="mini-btn active-choice">
                      {lang === 'de' ? 'Anlegen' : 'Create'}
                    </button>
                    <button
                      type="button"
                      className="mini-btn"
                      onClick={() => setShowNewFolderForm(false)}
                    >
                      <X size={10} />
                    </button>
                  </div>
                </div>
              </form>
            )}

            {/* Active Folder Action Banner */}
            {activeFolder && (
              <div className="active-folder-banner">
                <span style={{ fontSize: 11.5, color: 'var(--text-secondary)', display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                  <Folder size={11} style={{ color: activeFolder.color }} />
                  <strong>{activeFolder.name}</strong>
                </span>
                <div style={{ display: 'flex', gap: 4 }}>
                  <button
                    type="button"
                    id="active-folder-chat-btn"
                    className="mini-btn active-choice"
                    style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                    onClick={() =>
                      onStartScopedChat(
                        { folder_id: activeFolder.id },
                        `${lang === 'de' ? 'Ordner' : 'Folder'}: ${activeFolder.name}`,
                      )
                    }
                  >
                    <MessageSquare size={10} />
                    {lang === 'de' ? 'Ordner-Chat' : 'Folder Chat'}
                  </button>
                  <button
                    type="button"
                    className="mini-btn"
                    title={lang === 'de' ? 'Ordner löschen' : 'Delete folder'}
                    onClick={async () => {
                      await onDeleteFolder(activeFolder.id);
                      setActiveFolderId(null);
                    }}
                  >
                    <Trash2 size={10} />
                  </button>
                </div>
              </div>
            )}

            {/* Bulk Action Bar when multi-selecting meetings */}
            {multiSelectMode && selectedIds.length > 0 && (
              <div className="bulk-select-bar" id="bulk-meeting-actions">
                <div style={{ fontSize: 11.5, fontWeight: 600 }}>
                  {selectedIds.length} {lang === 'de' ? 'ausgewählt' : 'selected'}
                </div>
                <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    id="bulk-chat-meetings-btn"
                    className="btn btn-primary"
                    style={{ padding: '4px 9px', fontSize: 11.5 }}
                    onClick={() => {
                      onStartScopedChat(
                        { meeting_ids: selectedIds },
                        `${selectedIds.length} ${lang === 'de' ? 'ausgewählte Meetings' : 'selected meetings'}`,
                      );
                    }}
                  >
                    <MessageSquare size={11} />
                    {lang === 'de' ? 'Chatten' : 'Chat'}
                  </button>
                  {folders.length > 0 && (
                    <select
                      className="select-field"
                      style={{ padding: '3px 6px', fontSize: 11.5, width: 'auto' }}
                      value={bulkFolderId}
                      onChange={async (e) => {
                        const fid = e.target.value;
                        if (!fid) return;
                        setBulkFolderId('');
                        await onAddMeetingsToFolder(selectedIds, fid);
                        setSelectedIds([]);
                        setMultiSelectMode(false);
                      }}
                    >
                      <option value="">{lang === 'de' ? '+ In Ordner…' : '+ Add to folder…'}</option>
                      {folders.map((f) => (
                        <option key={f.id} value={f.id}>
                          {f.name}
                        </option>
                      ))}
                    </select>
                  )}
                </div>
              </div>
            )}

            <div className="granola-list-scroll">
              {groupedMeetings.length === 0 && (
                <div style={{ padding: 12, fontSize: 12.5, color: 'var(--text-tertiary)' }}>
                  {searchQuery || activeFolderId
                    ? lang === 'de'
                      ? 'Keine Meetings für diesen Filter gefunden.'
                      : 'No meetings match this filter.'
                    : lang === 'de'
                      ? 'Noch keine Meetings. Klicke oben auf „Neu“, um sofort aufzunehmen.'
                      : 'No meetings yet. Click New to start recording.'}
                </div>
              )}

              {groupedMeetings.map((group) => (
                <div key={group.label} className="meeting-date-group">
                  <div className="meeting-group-label">{group.label}</div>
                  {group.items.map((m) => {
                    const isChecked = selectedIds.includes(m.id);
                    const mFolders = folders.filter((f) => (m.folder_ids ?? []).includes(f.id));
                    const mCompanies = resolveMeetingCompanies(m, persons, userProfile);
                    return (
                      <div
                        key={m.id}
                        className={`meeting-list-card ${current?.id === m.id ? 'active' : ''}`}
                        style={{ position: 'relative' }}
                        onClick={() => {
                          if (multiSelectMode) {
                            toggleSelectedId(m.id);
                          } else {
                            onSelectMeeting(m.id);
                            if (isNarrow) setSidebarOpen(false);
                          }
                        }}
                        role="button"
                        tabIndex={0}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' || e.key === ' ') {
                            e.preventDefault();
                            if (multiSelectMode) toggleSelectedId(m.id);
                            else {
                              onSelectMeeting(m.id);
                              if (isNarrow) setSidebarOpen(false);
                            }
                          }
                        }}
                      >
                        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', width: '100%', gap: 6 }}>
                          <div style={{ display: 'flex', alignItems: 'center', gap: 6, minWidth: 0 }}>
                            {multiSelectMode && (
                              <input
                                type="checkbox"
                                checked={isChecked}
                                onChange={() => toggleSelectedId(m.id)}
                                onClick={(e) => e.stopPropagation()}
                              />
                            )}
                            <span
                              style={{
                                fontWeight: 600,
                                fontSize: 13,
                                overflow: 'hidden',
                                textOverflow: 'ellipsis',
                                whiteSpace: 'nowrap',
                              }}
                            >
                              {m.title}
                            </span>
                          </div>
                          <div style={{ display: 'flex', alignItems: 'center', gap: 4, flexShrink: 0 }}>
                            {m.status === 'live' && <span className="pill pill-terracotta">LIVE</span>}
                            <button
                              type="button"
                              className="icon-ghost-btn"
                              title={lang === 'de' ? 'Meeting löschen' : 'Delete meeting'}
                              onClick={(e) => {
                                e.stopPropagation();
                                onDeleteMeeting(m.id);
                              }}
                            >
                              <Trash2 size={12} />
                            </button>
                          </div>
                        </div>
                        {mCompanies.length > 0 && (
                          <div className="meeting-list-companies">
                            {mCompanies.slice(0, 2).map((company, idx) => (
                              <CompanyLogoBadge
                                key={company.key}
                                company={company}
                                iconDataUrl={company.domain ? faviconMap[company.domain] : null}
                                size={15}
                                showName={idx === 0}
                              />
                            ))}
                            {mCompanies.length > 2 && (
                              <span
                                className="meeting-company-overflow"
                                title={mCompanies
                                  .slice(2)
                                  .map((c) => c.name)
                                  .join(', ')}
                              >
                                +{mCompanies.length - 2}
                              </span>
                            )}
                          </div>
                        )}
                        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', fontSize: 11.5, color: 'var(--text-tertiary)' }}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                            {new Date(m.started_at).toLocaleDateString(lang === 'de' ? 'de-DE' : 'en-US', {
                              day: '2-digit',
                              month: 'short',
                              hour: '2-digit',
                              minute: '2-digit',
                            })}
                            {mFolders.map((f) => (
                              <span
                                key={f.id}
                                className="folder-dot"
                                style={{ background: f.color }}
                                title={f.name}
                              />
                            ))}
                          </span>
                          <span>
                            {formatMeetingListDuration(m, lang, recordingLevel)}
                          </span>
                        </div>
                      </div>
                    );
                  })}
                </div>
              ))}
            </div>
          </aside>
        )}

        {/* Calm Granola-Style Focused Document Canvas */}
        {current && selectedDetail ? (
          <section className="granola-canvas" data-content-width={contentWidth}>
            {/* Minimal Document Top Bar */}
            <div
              className="granola-topbar"
              data-tauri-drag-region
              onMouseDown={handleTitlebarMouseDown}
            >
              <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  id="toggle-meeting-list-btn"
                  className="mini-btn meeting-icon-btn"
                  title={sidebarOpen ? 'Meeting-Liste ausblenden' : 'Meeting-Liste einblenden'}
                  onClick={() => setSidebarOpen((v) => !v)}
                >
                  <PanelLeft size={13} />
                  {!sidebarOpen && (lang === 'de' ? 'Liste' : 'List')}
                </button>

                {isFocusMode && !isNarrow && (
                  <button
                    type="button"
                    id="meeting-exit-focus-btn"
                    className="mini-btn meeting-icon-btn active-choice"
                    title={
                      lang === 'de'
                        ? 'Fokus beenden (Menü und Liste wieder anzeigen)'
                        : 'Exit focus (show navigation and list again)'
                    }
                    onClick={toggleFocusMode}
                  >
                    <Minimize2 size={12} />
                    {lang === 'de' ? 'Fokus beenden' : 'Exit focus'}
                  </button>
                )}

                {/* View switcher */}
                <div className="tab-strip">
                  <button
                    type="button"
                    id="meeting-tab-notes"
                    className={`tab-btn ${activeTab === 'notes' ? 'active' : ''}`}
                    onClick={() => setActiveTab('notes')}
                  >
                    {t(lang, 'notepadTab')}
                  </button>
                  <button
                    type="button"
                    id="meeting-tab-enhanced"
                    className={`tab-btn ${activeTab === 'enhanced' ? 'active' : ''}`}
                    onClick={() => setActiveTab('enhanced')}
                    style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                  >
                    {isEnhancingCurrent && (
                      <Loader2
                        size={11}
                        className="spin-icon"
                        style={{ color: 'var(--accent-sage)' }}
                        aria-hidden="true"
                      />
                    )}
                    {t(lang, 'enhancedTab')}
                  </button>
                  <button
                    type="button"
                    id="meeting-tab-transcript"
                    className={`tab-btn ${activeTab === 'transcript' ? 'active' : ''}`}
                    onClick={() => setActiveTab('transcript')}
                  >
                    {t(lang, 'transcriptTab')} ({selectedDetail.transcript.length})
                  </button>
                  <button
                    type="button"
                    id="meeting-tab-slides"
                    className={`tab-btn ${activeTab === 'slides' ? 'active' : ''}`}
                    onClick={() => setActiveTab('slides')}
                  >
                    {t(lang, 'slidesTab')} ({selectedDetail.screenshares.length})
                  </button>
                  <button
                    type="button"
                    id="meeting-tab-cheatsheet"
                    className={`tab-btn ${activeTab === 'cheatsheet' ? 'active' : ''}`}
                    onClick={() => setActiveTab('cheatsheet')}
                  >
                    {t(lang, 'cheatSheetTab')}
                  </button>
                </div>
              </div>

              {/* Right Recording & AI Summary Controls */}
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                {isEnhancingCurrent ? (
                  <>
                    <div
                      id="meeting-enhancing-indicator"
                      className="meeting-enhancing-pill"
                      role="status"
                      aria-live="polite"
                    >
                      <Loader2 size={12} className="spin-icon" />
                      <span>
                        {lang === 'de' ? 'KI-Notizen werden erstellt…' : 'Generating AI notes…'}
                      </span>
                      {enhancingSecs > 0 && (
                        <span className="mono-ts">{enhancingSecs}s</span>
                      )}
                    </div>
                    {onCancelMeetingAi && (
                      <button
                        type="button"
                        id="stop-meeting-ai-btn"
                        className="btn btn-stop-ai"
                        style={{ padding: '5px 10px', fontSize: 12 }}
                        onClick={() => onCancelMeetingAi(current.id)}
                        title={lang === 'de' ? 'KI-Zusammenfassung anhalten' : 'Stop AI summary'}
                      >
                        <Square size={11} fill="currentColor" />
                        {lang === 'de' ? 'Anhalten' : 'Stop'}
                      </button>
                    )}
                  </>
                ) : isLive ? (
                  <>
                    <div className="live-meter-pill" title={activeRecLevel?.stt_status || (lang === 'de' ? 'Aufnahme läuft' : 'Recording')}>
                      <span className="status-dot recording" />
                      <span className="mono-ts" style={{ color: 'var(--text-primary)', fontWeight: 600 }}>
                        {elapsedDisplay}
                      </span>
                      <div className="audio-bars" aria-label="Audio Level">
                        <span
                          className="audio-bar mic"
                          style={{
                            height: `${Math.max(22, Math.round((activeRecLevel?.mic_level ?? 0.15) * 100))}%`,
                          }}
                        />
                        <span
                          className="audio-bar sys"
                          style={{
                            height: `${Math.max(18, Math.round((activeRecLevel?.system_level ?? 0.1) * 100))}%`,
                          }}
                        />
                      </div>
                    </div>

                    {platform === 'macos-simulator' && (
                      <button
                        type="button"
                        id="simulate-live-step-btn"
                        className="mini-btn"
                        disabled={busy}
                        onClick={() => onSimulateLiveStep(current.id)}
                      >
                        <Radio size={11} style={{ marginRight: 4, verticalAlign: 'middle' }} />
                        {t(lang, 'simulateStep')}
                      </button>
                    )}

                    <button
                      type="button"
                      id="stop-live-meeting-btn"
                      className="btn btn-recording"
                      style={{ padding: '6px 12px', fontSize: 12.5 }}
                      disabled={busy}
                      onClick={async () => {
                        setActiveTab('enhanced');
                        await onStopMeeting(current.id);
                      }}
                    >
                      <Square size={12} />
                      {t(lang, 'stopAndSummarize')}
                    </button>
                  </>
                ) : !hasExistingTranscript ? (
                  <button
                    type="button"
                    id="start-or-resume-recording-btn"
                    className="btn btn-recording"
                    style={{ padding: '6px 12px', fontSize: 12.5, whiteSpace: 'nowrap' }}
                    disabled={busy}
                    onClick={() => void startOrResumeRecording()}
                  >
                    <Mic size={13} />
                    {t(lang, 'startBotFree')}
                  </button>
                ) : !hasAiNotes ? (
                  <button
                    type="button"
                    id="reenhance-meeting-btn"
                    className="btn btn-primary"
                    style={{ padding: '6px 12px', fontSize: 12.5, whiteSpace: 'nowrap' }}
                    disabled={busy}
                    onClick={() => void enhanceNotes()}
                  >
                    <Sparkles size={13} />
                    {t(lang, 'reEnhance')}
                  </button>
                ) : null}
                <MeetingMoreMenu lang={lang} items={moreMenuItems} />
              </div>
            </div>

            {/* Subtle STT / Audio Warning Banner */}
            {isLive && activeRecLevel && (activeRecLevel.warning || !activeRecLevel.stt_ready) && (
              <div className="granola-notice-bar">
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12.2 }}>
                  <AlertCircle size={14} style={{ flexShrink: 0, color: 'var(--accent-ochre)' }} />
                  <span>{activeRecLevel.warning || activeRecLevel.stt_status}</span>
                </div>
                <button
                  type="button"
                  className="mini-btn"
                  onClick={onOpenSettings}
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 4, flexShrink: 0 }}
                >
                  <SettingsIcon size={11} />
                  {lang === 'de' ? 'Einstellungen' : 'Settings'}
                </button>
              </div>
            )}

            {/* Minimal Editorial Title & Quiet Metadata Row */}
            <div className="granola-doc-header">
              <div className="granola-title-grow" data-value={draftTitle}>
                <textarea
                  id="meeting-title-input"
                  className="granola-title-input"
                  rows={1}
                  value={draftTitle}
                  onChange={(e) => setDraftTitle(e.target.value.replace(/\s*\n\s*/g, ' '))}
                  onBlur={() => {
                    if (draftTitle.trim() && draftTitle.trim() !== current.title) {
                      onRenameMeeting(current.id, draftTitle.trim());
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      e.currentTarget.blur();
                    }
                  }}
                  aria-label={lang === 'de' ? 'Meeting-Titel' : 'Meeting title'}
                  placeholder={lang === 'de' ? 'Meeting-Titel…' : 'Meeting title…'}
                />
              </div>

              <div className="granola-meta-row">
                <span className="mono-ts">
                  {new Date(current.started_at).toLocaleString(lang === 'de' ? 'de-DE' : 'en-US', {
                    weekday: 'short',
                    day: '2-digit',
                    month: 'short',
                    hour: '2-digit',
                    minute: '2-digit',
                  })}
                </span>
                <span>·</span>
                <button
                  type="button"
                  id="toggle-participants-btn"
                  className={`mini-btn ${showPeoplePopover ? 'active-choice' : ''}`}
                  onClick={() => {
                    setShowPeoplePopover((v) => !v);
                    setShowFolderPopover(false);
                  }}
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                >
                  <Users size={11} />
                  {current.participants.length}{' '}
                  {lang === 'de' ? 'Teilnehmer' : 'Participants'}
                </button>

                {/* Folder Assignment Trigger & Pills */}
                <button
                  type="button"
                  id="toggle-folders-btn"
                  className={`mini-btn ${showFolderPopover ? 'active-choice' : ''}`}
                  onClick={() => {
                    setShowFolderPopover((v) => !v);
                    setShowPeoplePopover(false);
                  }}
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                >
                  <Folder size={11} />
                  {currentFolders.length > 0
                    ? currentFolders.map((f) => f.name).join(', ')
                    : lang === 'de'
                      ? '+ Ordner'
                      : '+ Folder'}
                </button>

                {current.detected_app &&
                  !current.detected_app.toLowerCase().includes('dual-audio') &&
                  !current.detected_app.toLowerCase().includes('mikrofon + system') && (
                    <>
                      <span>·</span>
                      <span className="mono-ts">{current.detected_app}</span>
                    </>
                  )}
                {activeTab === 'notes' && (
                  <span className="mono-ts" style={{ marginLeft: 'auto' }}>
                    {saveState === 'saving'
                      ? lang === 'de'
                        ? 'Speichert…'
                        : 'Saving…'
                      : saveState === 'saved'
                        ? lang === 'de'
                          ? 'Gespeichert'
                          : 'Saved'
                        : ''}
                  </span>
                )}
                {activeTab === 'enhanced' && editingEnhanced && (
                  <span className="mono-ts" style={{ marginLeft: 'auto', whiteSpace: 'nowrap' }}>
                    {enhancedSaveState === 'saving'
                      ? lang === 'de'
                        ? 'Speichert…'
                        : 'Saving…'
                      : enhancedSaveState === 'saved'
                        ? lang === 'de'
                          ? 'Gespeichert'
                          : 'Saved'
                        : ''}
                  </span>
                )}
              </div>

              {/* Folder Assignment + Recurring Series Auto-Add Popover */}
              {showFolderPopover && (
                <div className="granola-people-popover" id="meeting-folders-popover">
                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
                    <span style={{ fontSize: 12, fontWeight: 600, color: 'var(--text-secondary)' }}>
                      {lang === 'de'
                        ? 'Meeting-Ordner & Serien-Regeln'
                        : 'Meeting Folders & Recurring Series Rules'}
                    </span>
                    <button
                      type="button"
                      className="icon-ghost-btn"
                      style={{ opacity: 1 }}
                      onClick={() => setShowFolderPopover(false)}
                    >
                      <X size={13} />
                    </button>
                  </div>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                    {folders.map((fld) => {
                      const assigned = currentFolderIds.includes(fld.id);
                      const autoLinked =
                        Boolean(current.series_key) &&
                        fld.auto_series_keys.some(
                          (k) => k.toLowerCase() === current.series_key?.toLowerCase(),
                        );
                      return (
                        <div
                          key={fld.id}
                          style={{
                            display: 'flex',
                            justifyContent: 'space-between',
                            alignItems: 'center',
                            gap: 8,
                            fontSize: 12.5,
                          }}
                        >
                          <label style={{ display: 'inline-flex', alignItems: 'center', gap: 7, cursor: 'pointer' }}>
                            <input
                              type="checkbox"
                              checked={assigned}
                              onChange={async (e) => {
                                const nextIds = e.target.checked
                                  ? [...currentFolderIds, fld.id]
                                  : currentFolderIds.filter((id) => id !== fld.id);
                                await onSetMeetingFolders(current.id, nextIds);
                              }}
                            />
                            <span className="folder-dot" style={{ background: fld.color }} />
                            <span>{fld.name}</span>
                          </label>
                          {current.series_key && (
                            <button
                              type="button"
                              className={`mini-btn ${autoLinked ? 'active-choice' : ''}`}
                              style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                              disabled={autoLinked}
                              onClick={() => onAddSeriesAutoFolder(fld.id, current.series_key!)}
                              title={
                                lang === 'de'
                                  ? 'Alle bisherigen & zukünftigen Termine dieser Serie automatisch in diesen Ordner legen'
                                  : 'Auto-add past & future meetings in this recurring series'
                              }
                            >
                              <Repeat size={10} />
                              {autoLinked
                                ? lang === 'de'
                                  ? 'Serie aktiv'
                                  : 'Series auto'
                                : lang === 'de'
                                  ? 'Serie automatisch'
                                  : 'Auto-add series'}
                            </button>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {/* Clean Meeting Participant & Speaker Assignment Popover */}
              {showPeoplePopover && (
                <div className="granola-people-popover" id="participants-manager-panel">
                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                      marginBottom: 10,
                    }}
                  >
                    <span style={{ fontSize: 12.2, fontWeight: 600, color: 'var(--text-secondary)' }}>
                      {lang === 'de'
                        ? 'Sprecher & Teilnehmer zuordnen'
                        : 'Assign Speakers & Participants'}
                    </span>
                    <button
                      type="button"
                      className="icon-ghost-btn"
                      style={{ opacity: 1 }}
                      onClick={() => setShowPeoplePopover(false)}
                    >
                      <X size={13} />
                    </button>
                  </div>

                  {current.participants.filter((p) => !p.is_self).length >= 2 && (
                    <div
                      style={{
                        fontSize: 11.5,
                        color: 'var(--text-tertiary)',
                        marginBottom: 8,
                        lineHeight: 1.45,
                      }}
                    >
                      {lang === 'de'
                        ? 'Tipp: Gleiche Person mehrfach erkannt? Weise beiden denselben Namen zu oder klicke auf das Zusammenführen-Symbol — das Stimmprofil lernt automatisch mit.'
                        : 'Tip: Same person split into multiple speakers? Assign the same name to both or click the Merge button — their voiceprint learns automatically.'}
                    </div>
                  )}

                  <div className="speaker-assign-list">
                    {current.participants.map((p) => {
                      const isUnidentified =
                        !p.is_self && p.identification_source === 'unidentified_cluster';
                      const talkHint = p.talk_time_ms >= 1000 ? formatDurationMs(p.talk_time_ms) : null;
                      const mergeTargets = current.participants.filter(
                        (other) => other.speaker_label !== p.speaker_label,
                      );
                      const isMergingThis = mergingSpeakerLabel === p.speaker_label;
                      return (
                        <div
                          key={p.speaker_label}
                          className="speaker-assign-row"
                          title={`${sourceBadgeLabel(p.identification_source, lang)} (${Math.round(p.confidence * 100)}%)${p.email ? ` · ${p.email}` : ''}`}
                        >
                          <div className="speaker-assign-meta">
                            <span className={`pill ${p.is_self ? 'pill-sage' : isUnidentified ? 'pill-ochre' : 'pill-neutral'}`}>
                              {p.is_self
                                ? lang === 'de'
                                  ? 'Ich'
                                  : 'Me'
                                : isUnidentified
                                  ? p.display_name
                                  : sourceBadgeLabel(p.identification_source, lang)}
                            </span>
                            {talkHint && <span className="mono-ts">{talkHint}</span>}
                          </div>

                          {p.is_self ? (
                            <div className="speaker-assign-self-name">
                              <strong>{p.display_name}</strong>
                              <span className="mono-ts">
                                {lang === 'de' ? 'Mikrofon' : 'Microphone'}
                              </span>
                            </div>
                          ) : (
                            <div style={{ display: 'flex', flexDirection: 'column', gap: 6, flex: 1, minWidth: 0 }}>
                              <div className="speaker-assign-control">
                                <PersonCombobox
                                  id={`speaker-assign-combo-${p.speaker_label}`}
                                  lang={lang}
                                  compact
                                  persons={persons}
                                  currentName={isUnidentified ? '' : p.display_name}
                                  currentPersonId={p.person_id}
                                  placeholder={
                                    isUnidentified
                                      ? lang === 'de'
                                        ? `${p.display_name} einer Person zuordnen…`
                                        : `Assign ${p.display_name} to a person…`
                                      : lang === 'de'
                                        ? 'Person suchen oder neu anlegen…'
                                        : 'Search or create person…'
                                  }
                                  createActionLabel={
                                    lang === 'de' ? 'Neu anlegen & Stimme lernen' : 'Create & learn voice'
                                  }
                                  onSelect={async (sel) => {
                                    setMergingSpeakerLabel(null);
                                    await onAssignSpeaker(
                                      current.id,
                                      p.speaker_label,
                                      sel.fullName,
                                      sel.email,
                                      sel.company,
                                    );
                                  }}
                                />
                                {mergeTargets.length > 0 && (
                                  <button
                                    type="button"
                                    id={`merge-speaker-btn-${p.speaker_label}`}
                                    className={`icon-ghost-btn ${isMergingThis ? 'active' : ''}`}
                                    style={{
                                      opacity: isMergingThis ? 1 : 0.78,
                                      flexShrink: 0,
                                      color: isMergingThis ? 'var(--accent-sage)' : undefined,
                                    }}
                                    title={
                                      lang === 'de'
                                        ? 'Mit anderem Sprecher zusammenführen'
                                        : 'Merge with another speaker'
                                    }
                                    onClick={() =>
                                      setMergingSpeakerLabel((prev) =>
                                        prev === p.speaker_label ? null : p.speaker_label,
                                      )
                                    }
                                  >
                                    <Merge size={13} />
                                  </button>
                                )}
                                <button
                                  type="button"
                                  className="icon-ghost-btn"
                                  style={{ opacity: 0.72, flexShrink: 0 }}
                                  title={lang === 'de' ? 'Aus Meeting entfernen' : 'Remove from meeting'}
                                  onClick={() => onRemoveParticipant(current.id, p.speaker_label)}
                                >
                                  <X size={13} />
                                </button>
                              </div>

                              {isMergingThis && mergeTargets.length > 0 && (
                                <div
                                  style={{
                                    display: 'flex',
                                    flexWrap: 'wrap',
                                    alignItems: 'center',
                                    gap: 5,
                                    padding: '6px 8px',
                                    borderRadius: 6,
                                    background: 'var(--bg-surface-subtle)',
                                    border: '1px solid var(--border-subtle)',
                                  }}
                                >
                                  <span style={{ fontSize: 11.5, color: 'var(--text-tertiary)', marginRight: 2 }}>
                                    {lang === 'de' ? 'Zusammenführen mit:' : 'Merge into:'}
                                  </span>
                                  {mergeTargets.map((target) => (
                                    <button
                                      key={target.speaker_label}
                                      type="button"
                                      className="mini-btn"
                                      style={{ fontSize: 11.5, padding: '3px 8px' }}
                                      onClick={async () => {
                                        setMergingSpeakerLabel(null);
                                        await onMergeSpeakers(
                                          current.id,
                                          p.speaker_label,
                                          target.speaker_label,
                                        );
                                      }}
                                    >
                                      {target.display_name}
                                    </button>
                                  ))}
                                </div>
                              )}
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>

                  {speakerMerges.length > 0 && onUndoSpeakerMerge && (
                    <div className="speaker-merge-undo-box" id="speaker-merge-undo-list">
                      <div className="speaker-merge-undo-title">
                        {lang === 'de'
                          ? 'Zusammenführungen rückgängig machen'
                          : 'Undo speaker merges'}
                      </div>
                      {speakerMerges.map((mrg) => (
                        <div key={mrg.id} className="speaker-merge-undo-row">
                          <span
                            className="speaker-merge-undo-label"
                            title={`${mrg.source_display_name} → ${mrg.target_display_name}`}
                          >
                            <strong>{mrg.source_display_name}</strong> →{' '}
                            <strong>{mrg.target_display_name}</strong>
                            {mrg.segment_count > 0 && (
                              <span className="mono-ts" style={{ marginLeft: 5 }}>
                                ({mrg.segment_count})
                              </span>
                            )}
                          </span>
                          <button
                            type="button"
                            id={`undo-speaker-merge-btn-${mrg.id}`}
                            className="mini-btn"
                            style={{ display: 'inline-flex', alignItems: 'center', gap: 4, flexShrink: 0 }}
                            disabled={undoingMergeId === mrg.id}
                            onClick={async () => {
                              setUndoingMergeId(mrg.id);
                              try {
                                await onUndoSpeakerMerge(current.id, mrg.id);
                              } finally {
                                setUndoingMergeId(null);
                              }
                            }}
                          >
                            <RotateCcw size={11} />
                            {undoingMergeId === mrg.id
                              ? lang === 'de'
                                ? 'Stelle wieder her…'
                                : 'Restoring…'
                              : lang === 'de'
                                ? 'Rückgängig'
                                : 'Undo'}
                          </button>
                        </div>
                      ))}
                    </div>
                  )}

                  {/* Single Searchable & Creatable Combobox to Add Another Participant */}
                  <div
                    style={{
                      marginTop: 10,
                      paddingTop: 10,
                      borderTop: '1px solid var(--border-subtle)',
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 5,
                    }}
                  >
                    <label
                      htmlFor="add-participant-combobox"
                      style={{ fontSize: 11.5, fontWeight: 600, color: 'var(--text-tertiary)' }}
                    >
                      {lang === 'de'
                        ? 'Teilnehmer hinzufügen (Kontakt suchen oder Namen / E-Mail anlegen)'
                        : 'Add participant (search contacts or type name / email)'}
                    </label>
                    <PersonCombobox
                      id="add-participant-combobox"
                      lang={lang}
                      compact
                      clearOnSelect
                      persons={persons}
                      excludePersonIds={existingParticipantPersonIds}
                      placeholder={
                        lang === 'de'
                          ? 'Kontakt suchen oder z. B. anna.meier@firma.de eingeben…'
                          : 'Search contact or type e.g. anna.meier@company.com…'
                      }
                      createActionLabel={lang === 'de' ? 'Neu anlegen & hinzufügen' : 'Create & add'}
                      onSelect={async (sel) => {
                        await onAddParticipant(
                          current.id,
                          sel.fullName,
                          sel.email,
                          sel.personId,
                          sel.company,
                        );
                      }}
                    />
                  </div>
                </div>
              )}

              {/* Recurring Series Context Card (Feature 2.9) */}
              {previousInSeries && (
                <div className="series-context-card" id="previous-series-meeting-card">
                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                    <button
                      type="button"
                      aria-expanded={showSeriesCard}
                      onClick={() => setShowSeriesCard((v) => !v)}
                      style={{
                        background: 'transparent',
                        border: 'none',
                        padding: 0,
                        color: 'inherit',
                        cursor: 'pointer',
                        display: 'inline-flex',
                        alignItems: 'center',
                        gap: 6,
                        fontSize: 12,
                        fontWeight: 600,
                      }}
                    >
                      {showSeriesCard ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                      <span>
                        {lang === 'de'
                          ? 'Vorheriges Meeting dieser Serie:'
                          : 'Previous meeting in this series:'}
                      </span>
                      <span className="mono-ts">
                        {new Date(previousInSeries.started_at).toLocaleDateString(
                          lang === 'de' ? 'de-DE' : 'en-US',
                          { day: '2-digit', month: 'short' },
                        )}
                      </span>
                    </button>
                    <button
                      type="button"
                      id="jump-prev-series-btn"
                      className="mini-btn"
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                      onClick={() => onSelectMeeting(previousInSeries.id)}
                    >
                      {lang === 'de' ? 'Öffnen' : 'Open'}
                      <ArrowUpRight size={11} />
                    </button>
                  </div>
                  {showSeriesCard && (
                    <div style={{ fontSize: 12.4, color: 'var(--text-secondary)', marginTop: 6 }}>
                      {previousInSeries.executive_summary ||
                        previousInSeries.raw_user_notes.slice(0, 180)}
                      {previousInSeries.action_items.filter((a) => !a.completed).length > 0 && (
                        <div style={{ marginTop: 5, display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                          {previousInSeries.action_items
                            .filter((a) => !a.completed)
                            .slice(0, 2)
                            .map((a) => (
                              <span key={a.id} className="pill pill-ochre">
                                {lang === 'de' ? 'Offen:' : 'Open:'} {a.owner} —{' '}
                                {a.task.length > 56 ? `${a.task.slice(0, 56).trim()}…` : a.task}
                              </span>
                            ))}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              )}
            </div>

            {/* Main Distraction-Free Canvas Body */}
            <div className="granola-body">
              {activeTab === 'notes' && (
                <RichNotepad
                  id="meeting-rough-notes-editor"
                  meetingId={current.id}
                  lang={lang}
                  value={draftNotes}
                  onChange={(next) => {
                    setDraftNotes(next);
                    scheduleAutoSave(current.id, next);
                  }}
                  onBlur={(finalMd) => {
                    if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
                    onSaveUserNotes(current.id, finalMd);
                    setSaveState('saved');
                  }}
                  placeholder={
                    lang === 'de'
                      ? 'Notiere einfach deine Stichpunkte während des Gesprächs…\n\nbacktext erkennt Listen automatisch, unterstützt Bilder per ⌘V / Drag & Drop und verdichtet deine Notizen danach mit Transkript & Screen-Captures.'
                      : 'Jot rough thoughts freely during the call…\n\nbacktext auto-formats lists, supports pasted/dropped images, and enhances your notes with transcript & screen capture facts afterward.'
                  }
                />
              )}

              {activeTab === 'enhanced' && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 14, minWidth: 0 }}>
                  {/* Template Switcher + Direct Edit + Compare Raw Notes Toolbar (Features 1.1 & 1.2) */}
                  <div className="enhanced-toolbar">
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                      <LayoutTemplate size={13} style={{ color: 'var(--text-tertiary)' }} />
                      <select
                        id="meeting-template-select"
                        aria-label={lang === 'de' ? 'Vorlage für KI-Notizen' : 'AI notes template'}
                        className="select-field"
                        style={{ width: 'auto', padding: '4px 9px', fontSize: 12.2 }}
                        value={current.template_id || 'general'}
                        disabled={busy || isEnhancingCurrent}
                        onChange={async (e) => {
                          const nextTpl = e.target.value;
                          await onSetMeetingTemplate(
                            current.id,
                            nextTpl,
                            Boolean(current.enhanced_markdown || selectedDetail.transcript.length > 0),
                          );
                        }}
                      >
                        {templates.map((tpl) => (
                          <option key={tpl.id} value={tpl.id}>
                            {lang === 'de' ? tpl.name_de : tpl.name_en}
                            {tpl.is_builtin ? '' : ' ★'}
                          </option>
                        ))}
                      </select>
                    </div>

                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                      {current.enhanced_markdown.trim() && (
                        <MeetingExportMenu
                          lang={lang}
                          buildDocument={() => buildNotesExport(selectedDetail, lang)}
                        />
                      )}
                      <button
                        type="button"
                        id="edit-enhanced-notes-btn"
                        className={`mini-btn ${editingEnhanced ? 'active-choice' : ''}`}
                        onMouseDown={(e) => {
                          // Prevent textarea onBlur from firing before click completes
                          if (editingEnhanced) e.preventDefault();
                        }}
                        onClick={async () => {
                          if (editingEnhanced) {
                            if (enhancedSaveTimerRef.current) {
                              window.clearTimeout(enhancedSaveTimerRef.current);
                            }
                            setEditingEnhanced(false);
                            await onSaveEnhancedNotes(current.id, draftEnhanced);
                            setEnhancedSaveState('saved');
                          } else {
                            setPreviewRevisionId(null);
                            setDraftEnhanced(current.enhanced_markdown ?? '');
                            setEditingEnhanced(true);
                          }
                        }}
                        style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                      >
                        {editingEnhanced ? <Eye size={11} /> : <Pencil size={11} />}
                        {editingEnhanced
                          ? lang === 'de'
                            ? 'Fertig'
                            : 'Done'
                          : lang === 'de'
                            ? 'Bearbeiten'
                            : 'Edit'}
                      </button>
                    </div>
                  </div>

                  {/* Collapsible AI Notes Version History Panel */}
                  {showRevisions && noteRevisions.length > 0 && (
                    <div id="note-revisions-panel" className="note-revisions-panel">
                      <div className="note-revisions-header">
                        <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
                          <History size={13} style={{ color: 'var(--accent-sage)' }} />
                          <strong style={{ fontSize: 12.6 }}>
                            {lang === 'de' ? 'KI-Notizen-Revisionen' : 'AI Notes Revisions'}
                          </strong>
                          <span className="mono-ts">({noteRevisions.length})</span>
                        </div>
                        <button
                          type="button"
                          className="mini-btn"
                          onClick={() => {
                            setShowRevisions(false);
                            setPreviewRevisionId(null);
                          }}
                          style={{ padding: '2px 6px' }}
                          aria-label={lang === 'de' ? 'Schließen' : 'Close'}
                        >
                          <X size={12} />
                        </button>
                      </div>

                      <div className="note-revisions-list">
                        {noteRevisions.map((rev, idx) => {
                          const isCurrent = idx === 0;
                          const isPreviewing = previewRevisionId === rev.id;
                          return (
                            <div
                              key={rev.id}
                              data-revision-version={rev.version_number}
                              className={`note-revision-row ${isCurrent ? 'is-current' : ''} ${
                                isPreviewing ? 'is-previewing' : ''
                              }`}
                            >
                              <div className="note-revision-main">
                                <div className="note-revision-top">
                                  <span
                                    className={`pill ${isCurrent ? 'pill-sage' : 'pill-neutral'}`}
                                    style={{ fontSize: 11.5, padding: '1px 7px' }}
                                  >
                                    v{rev.version_number}
                                  </span>
                                  <span className="pill pill-neutral" style={{ fontSize: 11.5, padding: '1px 7px' }}>
                                    {formatRevisionTrigger(rev.trigger_kind, lang)}
                                  </span>
                                  <span className="note-revision-model">
                                    {formatRevisionProvider(rev.provider_model, lang)}
                                  </span>
                                </div>
                                <div className="note-revision-sub">
                                  <span>{formatRevisionTimestamp(rev.created_at, lang)}</span>
                                  {rev.trigger_note && <span>· {rev.trigger_note}</span>}
                                </div>
                              </div>

                              <div className="note-revision-actions">
                                {isCurrent ? (
                                  previewRevisionId ? (
                                    <button
                                      type="button"
                                      className="mini-btn"
                                      onClick={() => setPreviewRevisionId(null)}
                                    >
                                      {lang === 'de' ? 'Aktuelle anzeigen' : 'View current'}
                                    </button>
                                  ) : (
                                    <span className="pill pill-sage" style={{ fontSize: 11.5 }}>
                                      {lang === 'de' ? 'Aktuell' : 'Current'}
                                    </span>
                                  )
                                ) : (
                                  <>
                                    <button
                                      type="button"
                                      id={`preview-revision-btn-${rev.version_number}`}
                                      className={`mini-btn ${isPreviewing ? 'active-choice' : ''}`}
                                      onClick={() => {
                                        setEditingEnhanced(false);
                                        setPreviewRevisionId(isPreviewing ? null : rev.id);
                                      }}
                                      style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                                    >
                                      <Eye size={11} />
                                      {isPreviewing
                                        ? lang === 'de'
                                          ? 'Aktiv'
                                          : 'Viewing'
                                        : lang === 'de'
                                          ? 'Vorschau'
                                          : 'Preview'}
                                    </button>
                                    <button
                                      type="button"
                                      id={`restore-revision-btn-${rev.version_number}`}
                                      className="mini-btn"
                                      disabled={busy}
                                      onClick={async () => {
                                        await onRestoreNoteRevision(current.id, rev.id);
                                        setPreviewRevisionId(null);
                                        setEditingEnhanced(false);
                                      }}
                                      style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                                    >
                                      <RotateCcw size={11} />
                                      {lang === 'de' ? 'Wiederherstellen' : 'Restore'}
                                    </button>
                                  </>
                                )}
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  )}

                  {/* Active Preview Banner when inspecting an older revision */}
                  {previewRevision && !editingEnhanced && (
                    <div id="note-revision-preview-banner" className="note-revision-preview-banner">
                      <div style={{ display: 'flex', alignItems: 'center', gap: 7, flexWrap: 'wrap', minWidth: 0 }}>
                        <Eye size={13} style={{ color: 'var(--accent-sage)', flexShrink: 0 }} />
                        <strong>
                          {lang === 'de'
                            ? `Vorschau: Version v${previewRevision.version_number}`
                            : `Preview: Version v${previewRevision.version_number}`}
                        </strong>
                        <span className="note-revision-model">
                          {formatRevisionProvider(previewRevision.provider_model, lang)}
                        </span>
                        <span className="mono-ts">
                          · {formatRevisionTimestamp(previewRevision.created_at, lang)}
                        </span>
                      </div>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
                        <button
                          type="button"
                          id="preview-banner-restore-btn"
                          className="btn btn-primary"
                          style={{ padding: '4px 9px', fontSize: 11.6 }}
                          disabled={busy}
                          onClick={async () => {
                            await onRestoreNoteRevision(current.id, previewRevision.id);
                            setPreviewRevisionId(null);
                          }}
                        >
                          <RotateCcw size={11} />
                          {lang === 'de' ? 'Wiederherstellen' : 'Restore'}
                        </button>
                        <button
                          type="button"
                          className="mini-btn"
                          onClick={() => setPreviewRevisionId(null)}
                        >
                          {lang === 'de' ? 'Schließen' : 'Close'}
                        </button>
                      </div>
                    </div>
                  )}

                  {/* Optional Side/Top Compare Box for User's Own Rough Bullets */}
                  {showRawCompare && current.raw_user_notes.trim().length > 0 && (
                    <div className="raw-notes-compare-box">
                      <div style={{ fontSize: 11.5, fontWeight: 600, color: 'var(--text-tertiary)', marginBottom: 6 }}>
                        {lang === 'de' ? 'Deine eigenen Stichpunkte' : 'Your Rough Notes'}
                      </div>
                      <FormattedMarkdown text={current.raw_user_notes} />
                    </div>
                  )}

                  {editingEnhanced ? (
                    <textarea
                      id="enhanced-notes-editor"
                      className="granola-notepad-textarea"
                      style={{ minHeight: 340 }}
                      value={draftEnhanced}
                      onChange={(e) => {
                        const next = e.target.value;
                        setDraftEnhanced(next);
                        scheduleEnhancedAutoSave(current.id, next);
                      }}
                      onBlur={() => {
                        if (enhancedSaveTimerRef.current) {
                          window.clearTimeout(enhancedSaveTimerRef.current);
                        }
                        onSaveEnhancedNotes(current.id, draftEnhanced);
                        setEnhancedSaveState('saved');
                      }}
                      placeholder={
                        lang === 'de'
                          ? 'Bearbeite deine KI-Notizen direkt in Markdown… [MM:SS] Zeitstempel bleiben klickbar.'
                          : 'Edit your AI notes directly in Markdown… [MM:SS] citations stay clickable.'
                      }
                    />
                  ) : (
                    <div>
                      {(current.status === 'scheduled' || !current.enhanced_markdown.trim()) &&
                        (current.prep_brief || current.calendar_description) && (
                          <div
                            id="meeting-prep-header"
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              justifyContent: 'space-between',
                              gap: 8,
                              marginBottom: 8,
                              paddingBottom: 6,
                              borderBottom: '1px solid var(--border-subtle)',
                            }}
                          >
                            <span
                              style={{
                                display: 'inline-flex',
                                alignItems: 'center',
                                gap: 6,
                                fontSize: 12,
                                fontWeight: 600,
                                color: 'var(--text-secondary)',
                              }}
                            >
                              <Sparkles size={13} style={{ color: 'var(--accent-ochre)' }} />
                              {lang === 'de' ? 'Meeting-Vorbereitung' : 'Meeting Prep'}
                            </span>
                            {onRefreshMeetingPrep && (
                              <button
                                type="button"
                                id="refresh-meeting-prep-btn"
                                className="mini-btn"
                                disabled={refreshingPrep || busy}
                                onClick={async () => {
                                  setRefreshingPrep(true);
                                  try {
                                    await onRefreshMeetingPrep(current.id);
                                  } finally {
                                    setRefreshingPrep(false);
                                  }
                                }}
                              >
                                <RefreshCw size={11} />
                                {refreshingPrep
                                  ? lang === 'de'
                                    ? 'Aktualisiere…'
                                    : 'Refreshing…'
                                  : lang === 'de'
                                    ? 'Aktualisieren'
                                    : 'Refresh'}
                              </button>
                            )}
                          </div>
                        )}
                      <div className="granola-enhanced-sheet">
                        {isEnhancingCurrent ? (
                          <div
                            id="meeting-summary-skeleton"
                            className="meeting-summary-skeleton"
                            role="status"
                            aria-live="polite"
                          >
                            <div className="meeting-summary-skeleton-header">
                              <div className="meeting-summary-skeleton-status">
                                <Loader2 size={15} className="spin-icon" style={{ color: 'var(--accent-sage)' }} />
                                <div>
                                  <div className="meeting-summary-skeleton-title">
                                    {lang === 'de'
                                      ? 'KI-Zusammenfassung wird erstellt…'
                                      : 'Generating AI summary…'}
                                    {enhancingSecs > 0 && (
                                      <span className="mono-ts" style={{ marginLeft: 8 }}>
                                        {enhancingSecs}s
                                      </span>
                                    )}
                                  </div>
                                  <div className="meeting-summary-skeleton-sub">
                                    {enhancingSecs >= 5
                                      ? lang === 'de'
                                        ? 'Verdichtet Transkript, eigene Stichpunkte & Screen-Captures in dein Template…'
                                        : 'Synthesizing transcript, rough notes & screen captures into your template…'
                                      : lang === 'de'
                                        ? 'Analysiert Gesprächsverlauf, Teilnehmer & Kontext…'
                                        : 'Analyzing conversation, participants & context…'}
                                  </div>
                                </div>
                              </div>
                              {onCancelMeetingAi && (
                                <button
                                  type="button"
                                  id="meeting-skeleton-stop-btn"
                                  className="chat-stop-inline-btn"
                                  onClick={() => onCancelMeetingAi(current.id)}
                                >
                                  <Square size={10} fill="currentColor" />
                                  <span>{lang === 'de' ? 'Anhalten' : 'Stop'}</span>
                                </button>
                              )}
                            </div>

                            <div className="skeleton-doc-body" aria-hidden="true">
                              <div className="skeleton-bar skeleton-h2" style={{ width: '44%' }} />
                              <div className="skeleton-bar skeleton-line" style={{ width: '96%' }} />
                              <div className="skeleton-bar skeleton-line" style={{ width: '84%' }} />

                              <div className="skeleton-section">
                                <div className="skeleton-bar skeleton-h3" style={{ width: '32%' }} />
                                <div className="skeleton-bullet-row">
                                  <span className="skeleton-dot" />
                                  <div className="skeleton-bar skeleton-line" style={{ width: '88%' }} />
                                </div>
                                <div className="skeleton-bullet-row">
                                  <span className="skeleton-dot" />
                                  <div className="skeleton-bar skeleton-line" style={{ width: '76%' }} />
                                </div>
                                <div className="skeleton-bullet-row">
                                  <span className="skeleton-dot" />
                                  <div className="skeleton-bar skeleton-line" style={{ width: '82%' }} />
                                </div>
                              </div>

                              <div className="skeleton-section">
                                <div className="skeleton-bar skeleton-h3" style={{ width: '28%' }} />
                                <div className="skeleton-action-card">
                                  <span className="skeleton-checkbox" />
                                  <div className="skeleton-bar skeleton-line" style={{ width: '68%' }} />
                                </div>
                                <div className="skeleton-action-card">
                                  <span className="skeleton-checkbox" />
                                  <div className="skeleton-bar skeleton-line" style={{ width: '54%' }} />
                                </div>
                              </div>
                            </div>
                          </div>
                        ) : (
                          <FormattedMarkdown
                            text={
                              previewRevision?.enhanced_markdown ||
                              current.enhanced_markdown ||
                              current.prep_brief ||
                              (lang === 'de'
                                ? 'Noch keine KI-Notizen generiert. Klicke oben auf **Beenden** oder **Mit KI verdichten**.'
                                : 'No AI notes generated yet. Click **Finish** or **Enhance with AI** above.')
                            }
                            transcript={selectedDetail.transcript}
                            onJumpToTranscript={handleJumpToTranscript}
                          />
                        )}
                      </div>
                    </div>
                  )}

                  {current.action_items.length > 0 && (
                    <div>
                      <div className="section-heading">
                        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                          <CheckSquare size={14} />
                          {t(lang, 'actionItems')} ({current.action_items.length})
                        </span>
                      </div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                        {current.action_items.map((act) => (
                          <label
                            key={act.id}
                            className={`action-item-row ${act.completed ? 'completed' : ''}`}
                          >
                            <input
                              type="checkbox"
                              checked={act.completed}
                              onChange={() => onToggleActionItem(current.id, act.id)}
                              style={{ marginTop: 3 }}
                            />
                            <span style={{ textDecoration: act.completed ? 'line-through' : 'none' }}>
                              <strong>{act.owner}:</strong> {act.task}{' '}
                              {act.due_hint && <span className="mono-ts">({act.due_hint})</span>}
                            </span>
                          </label>
                        ))}
                      </div>
                    </div>
                  )}
                </div>
              )}

              {activeTab === 'transcript' && (
                <div className="transcript-list">
                  {selectedDetail.transcript.length > 0 && (
                    <MeetingExportMenu
                      lang={lang}
                      buildDocument={() => buildTranscriptExport(selectedDetail, lang)}
                    />
                  )}
                  {speakerMerges.length > 0 && onUndoSpeakerMerge && (
                    <div
                      className="speaker-merge-undo-box"
                      id="transcript-merge-undo-bar"
                      style={{ marginTop: 0, marginBottom: 10 }}
                    >
                      <div className="speaker-merge-undo-title">
                        {lang === 'de'
                          ? 'Zusammengeführte Sprecher (1-Klick-Rückgängig inkl. Stimmprofil)'
                          : 'Merged speakers (1-click undo incl. voiceprint)'}
                      </div>
                      {speakerMerges.map((mrg) => (
                        <div key={mrg.id} className="speaker-merge-undo-row">
                          <span className="speaker-merge-undo-label">
                            <strong>{mrg.source_display_name}</strong> →{' '}
                            <strong>{mrg.target_display_name}</strong>
                            {mrg.segment_count > 0 && (
                              <span className="mono-ts" style={{ marginLeft: 5 }}>
                                ({mrg.segment_count}{' '}
                                {lang === 'de'
                                  ? mrg.segment_count === 1
                                    ? 'Abschnitt'
                                    : 'Abschnitte'
                                  : mrg.segment_count === 1
                                    ? 'segment'
                                    : 'segments'}
                                )
                              </span>
                            )}
                          </span>
                          <button
                            type="button"
                            className="mini-btn"
                            style={{ display: 'inline-flex', alignItems: 'center', gap: 4, flexShrink: 0 }}
                            disabled={undoingMergeId === mrg.id}
                            onClick={async () => {
                              setUndoingMergeId(mrg.id);
                              try {
                                await onUndoSpeakerMerge(current.id, mrg.id);
                              } finally {
                                setUndoingMergeId(null);
                              }
                            }}
                          >
                            <RotateCcw size={11} />
                            {undoingMergeId === mrg.id
                              ? lang === 'de'
                                ? 'Stelle wieder her…'
                                : 'Restoring…'
                              : lang === 'de'
                                ? 'Rückgängig'
                                : 'Undo'}
                          </button>
                        </div>
                      ))}
                    </div>
                  )}
                  {selectedDetail.transcript.length === 0 && (
                    <div style={{ color: 'var(--text-secondary)', fontSize: 13.5, padding: '18px 4px' }}>
                      {isLive
                        ? lang === 'de'
                          ? 'Aufnahme läuft — gesprochene Abschnitte erscheinen hier automatisch bei jeder Sprechpause.'
                          : 'Recording active — spoken segments appear here automatically on each speech pause.'
                        : lang === 'de'
                          ? 'Noch keine Transkript-Segmente für dieses Meeting.'
                          : 'No transcript segments for this meeting yet.'}
                    </div>
                  )}
                  {(() => {
                    type SpeakerTurn = {
                      key: string;
                      speaker_label: string;
                      speaker_name: string;
                      channel: 'microphone' | 'system';
                      start_ms: number;
                      end_ms: number;
                      segments: typeof selectedDetail.transcript;
                    };
                    const turns: SpeakerTurn[] = [];
                    for (const seg of selectedDetail.transcript) {
                      const prev = turns[turns.length - 1];
                      const gapMs = prev ? Math.max(0, seg.start_ms - prev.end_ms) : 0;
                      if (
                        prev &&
                        prev.speaker_label === seg.speaker_label &&
                        prev.channel === seg.channel &&
                        gapMs <= 45_000
                      ) {
                        prev.segments.push(seg);
                        prev.end_ms = Math.max(prev.end_ms, seg.end_ms);
                      } else {
                        turns.push({
                          key: seg.id,
                          speaker_label: seg.speaker_label,
                          speaker_name: seg.speaker_name,
                          channel: seg.channel,
                          start_ms: seg.start_ms,
                          end_ms: seg.end_ms,
                          segments: [seg],
                        });
                      }
                    }

                    const formatDisplayText = (raw: string) =>
                      raw
                        .replace(/\s+([,.;:!?…])/g, '$1')
                        .replace(/\s{2,}/g, ' ')
                        .trim();

                    return turns.map((turn) => {
                      const turnHasHighlight = turn.segments.some(
                        (s) => s.id === highlightedSegmentId,
                      );
                      const isMicTurn = turn.channel === 'microphone';
                      const canEditWholeSpeaker = !isMicTurn && turn.speaker_label !== 'SELF';
                      const canEditSingleTurn = Boolean(onReassignTranscriptSegments);
                      const canClickSpeaker = canEditWholeSpeaker || canEditSingleTurn;
                      const effectiveScope: 'speaker' | 'turn' =
                        canEditWholeSpeaker ? transcriptEditScope : 'turn';
                      return (
                        <div
                          key={turn.key}
                          className={`transcript-row ${turnHasHighlight ? 'highlighted' : ''}`}
                        >
                          <div className="transcript-meta">
                            <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', flex: 1, minWidth: 0 }}>
                              {editingTranscriptTurnKey === turn.key && canClickSpeaker ? (
                                <div className="transcript-reassign-box">
                                  <div className="transcript-reassign-scope-bar">
                                    {canEditWholeSpeaker && canEditSingleTurn ? (
                                      <div className="transcript-reassign-scope-pills" role="radiogroup">
                                        <button
                                          type="button"
                                          id={`transcript-scope-speaker-${turn.key}`}
                                          className={`dictation-hud-style-pill ${effectiveScope === 'speaker' ? 'active' : ''}`}
                                          onClick={() => setTranscriptEditScope('speaker')}
                                        >
                                          {lang === 'de' ? 'Gesamter Sprecher' : 'All turns'}
                                        </button>
                                        <button
                                          type="button"
                                          id={`transcript-scope-turn-${turn.key}`}
                                          className={`dictation-hud-style-pill ${effectiveScope === 'turn' ? 'active' : ''}`}
                                          onClick={() => setTranscriptEditScope('turn')}
                                        >
                                          {lang === 'de' ? 'Nur dieser Abschnitt' : 'Only this section'}
                                        </button>
                                      </div>
                                    ) : (
                                      <span className="transcript-reassign-hint" style={{ fontWeight: 600 }}>
                                        {lang === 'de' ? 'Nur diesen Abschnitt zuordnen' : 'Reassign only this section'}
                                      </span>
                                    )}

                                    {effectiveScope === 'turn' &&
                                      turn.speaker_label !== 'SELF' &&
                                      onReassignTranscriptSegments && (
                                        <button
                                          type="button"
                                          id={`transcript-reassign-self-${turn.key}`}
                                          className="mini-btn"
                                          style={{ fontSize: 11.5, padding: '2px 7px' }}
                                          onClick={async () => {
                                            setEditingTranscriptTurnKey(null);
                                            await onReassignTranscriptSegments(
                                              current.id,
                                              turn.segments.map((s) => s.id),
                                              { targetSpeakerLabel: 'SELF' },
                                            );
                                          }}
                                        >
                                          {lang === 'de' ? '→ Ich' : '→ Me'}
                                        </button>
                                      )}
                                  </div>

                                  <PersonCombobox
                                    id={`transcript-speaker-combo-${turn.key}`}
                                    lang={lang}
                                    compact
                                    autoFocus
                                    persons={persons}
                                    currentName={effectiveScope === 'speaker' ? turn.speaker_name : ''}
                                    placeholder={
                                      lang === 'de'
                                        ? 'Person suchen oder neu anlegen…'
                                        : 'Search or create person…'
                                    }
                                    createActionLabel={
                                      effectiveScope === 'turn'
                                        ? lang === 'de'
                                          ? 'Neu anlegen & nur Abschnitt zuordnen'
                                          : 'Create & assign section only'
                                        : lang === 'de'
                                          ? 'Neu anlegen & Stimme lernen'
                                          : 'Create & learn voice'
                                    }
                                    onSelect={async (sel) => {
                                      setEditingTranscriptTurnKey(null);
                                      if (effectiveScope === 'turn' && onReassignTranscriptSegments) {
                                        await onReassignTranscriptSegments(
                                          current.id,
                                          turn.segments.map((s) => s.id),
                                          {
                                            personName: sel.fullName,
                                            email: sel.email,
                                            company: sel.company,
                                          },
                                        );
                                      } else {
                                        await onAssignSpeaker(
                                          current.id,
                                          turn.speaker_label,
                                          sel.fullName,
                                          sel.email,
                                          sel.company,
                                        );
                                      }
                                    }}
                                    onCancel={() => setEditingTranscriptTurnKey(null)}
                                  />

                                  {effectiveScope === 'turn' && (
                                    <div className="transcript-reassign-hint">
                                      {lang === 'de'
                                        ? 'Ändert nur diesen Abschnitt — Stimmprofile bleiben unverändert.'
                                        : 'Updates only this section — stored voiceprints stay untouched.'}
                                    </div>
                                  )}
                                </div>
                              ) : (
                                <button
                                  type="button"
                                  className="mini-btn"
                                  style={{
                                    fontWeight: 600,
                                    color: 'var(--text-primary)',
                                    display: 'inline-flex',
                                    alignItems: 'center',
                                    gap: 5,
                                    cursor: canClickSpeaker ? 'pointer' : 'default',
                                  }}
                                  title={
                                    !canClickSpeaker
                                      ? undefined
                                      : lang === 'de'
                                        ? 'Klicken, um Sprecher oder nur diesen Abschnitt zuzuordnen'
                                        : 'Click to assign speaker or reassign only this section'
                                  }
                                  onClick={() => {
                                    if (canClickSpeaker) {
                                      setTranscriptEditScope(canEditWholeSpeaker ? 'speaker' : 'turn');
                                      setEditingTranscriptTurnKey(turn.key);
                                    }
                                  }}
                                >
                                  <span>{turn.speaker_name}</span>
                                  {canClickSpeaker && (
                                    <Pencil size={10} style={{ opacity: 0.55 }} />
                                  )}
                                </button>
                              )}
                              <span
                                className={`pill ${
                                  turn.channel === 'microphone' ? 'pill-sage' : 'pill-neutral'
                                }`}
                              >
                                <Mic size={10} />
                                {turn.channel === 'microphone' ? 'Ich' : 'System-Audio'}
                              </span>
                            </div>
                            <span className="mono-ts">
                              {formatDurationMs(turn.start_ms)} – {formatDurationMs(turn.end_ms)}
                            </span>
                          </div>
                          <div className="transcript-turn-body">
                            {turn.segments.map((seg, idx) => {
                              const prevSeg = idx > 0 ? turn.segments[idx - 1] : null;
                              const longPauseBreak =
                                prevSeg !== null && seg.start_ms - prevSeg.end_ms >= 9_000;
                              const cleanText = formatDisplayText(seg.text);
                              return (
                                <React.Fragment key={seg.id}>
                                  {longPauseBreak ? (
                                    <span className="transcript-turn-break" aria-hidden="true" />
                                  ) : idx > 0 ? (
                                    ' '
                                  ) : null}
                                  <span
                                    id={`transcript-seg-${seg.id}`}
                                    className={`transcript-turn-span ${
                                      highlightedSegmentId === seg.id ? 'highlighted' : ''
                                    }`}
                                  >
                                    {cleanText}
                                  </span>
                                </React.Fragment>
                              );
                            })}
                          </div>
                        </div>
                      );
                    });
                  })()}
                </div>
              )}

              {activeTab === 'cheatsheet' && (
                <CheatSheetTab key={current.id} lang={lang} meetingId={current.id} />
              )}

              {activeTab === 'slides' && (
                <div>
                  {isLive && onCaptureScreenShare && (
                    <div
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        gap: 10,
                        marginBottom: 12,
                      }}
                    >
                      <span style={{ fontSize: 12.2, color: 'var(--text-tertiary)' }}>
                        {lang === 'de'
                          ? 'Aktiv geteilte Bildschirme (eigene oder fremde Freigabe) werden automatisch bei Änderungen erfasst.'
                          : 'Actively shared screens (yours or a presenter’s) are captured automatically when content changes.'}
                      </span>
                      <button
                        type="button"
                        id="capture-screenshare-now-btn"
                        className="mini-btn"
                        disabled={capturingScreen}
                        style={{ display: 'inline-flex', alignItems: 'center', gap: 5, flexShrink: 0 }}
                        onClick={async () => {
                          setCapturingScreen(true);
                          try {
                            await onCaptureScreenShare(current.id);
                          } finally {
                            setCapturingScreen(false);
                          }
                        }}
                      >
                        <Camera size={12} />
                        {capturingScreen
                          ? lang === 'de'
                            ? 'Erfasse…'
                            : 'Capturing…'
                          : lang === 'de'
                            ? 'Jetzt erfassen'
                            : 'Capture now'}
                      </button>
                    </div>
                  )}
                  {selectedDetail.screenshares.length === 0 ? (
                    <div style={{ color: 'var(--text-secondary)', fontSize: 13.5, padding: '18px 4px', lineHeight: 1.5 }}>
                      {lang === 'de'
                        ? 'Noch keine geteilten Bildschirme für dieses Meeting erfasst. Sobald du oder jemand anderes im Call einen Bildschirm teilt, erscheinen die Aufnahmen hier.'
                        : 'No shared screens captured for this meeting yet. Once you or someone else shares a screen in the call, snapshots appear here.'}
                    </div>
                  ) : (
                    <div className="slides-grid">
                      {selectedDetail.screenshares.map((frame) => (
                        <div key={frame.id} className="slide-card">
                          {frame.image_data_url && (
                            <button
                              type="button"
                              className="slide-card-img-btn"
                              aria-label={
                                lang === 'de'
                                  ? `${frame.slide_title} vergrößern`
                                  : `Enlarge ${frame.slide_title}`
                              }
                              onClick={() => setLightboxFrameId(frame.id)}
                            >
                              <img src={frame.image_data_url} alt={frame.slide_title} />
                              <span className="slide-card-zoom-hint" aria-hidden="true">
                                <Maximize2 size={13} />
                              </span>
                            </button>
                          )}
                          <div className="slide-card-body">
                            <div style={{ display: 'flex', justifyContent: 'space-between', gap: 8 }}>
                              <strong style={{ fontSize: 13 }}>{frame.slide_title}</strong>
                              <span className="mono-ts">@{formatDurationMs(frame.captured_at_ms)}</span>
                            </div>
                            <div className="slide-card-footer">
                              <div className="mono-ts slide-card-source">
                                <Monitor size={11} style={{ verticalAlign: 'middle', marginRight: 4 }} />
                                {frame.presenter_name ?? 'Screen-Capture'}
                              </div>
                              {onDeleteScreenShare && (
                                <button
                                  type="button"
                                  id={`delete-screenshare-${frame.id}`}
                                  className="slide-card-delete-btn"
                                  disabled={deletingFrameId === frame.id}
                                  title={lang === 'de' ? 'Screenshot löschen' : 'Delete screenshot'}
                                  aria-label={
                                    lang === 'de'
                                      ? `${frame.slide_title} löschen`
                                      : `Delete ${frame.slide_title}`
                                  }
                                  onClick={() => void handleDeleteScreenShare(frame.id)}
                                >
                                  <Trash2 size={13} />
                                </button>
                              )}
                            </div>
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              )}
            </div>
          </section>
        ) : (
          <section
            className="granola-canvas"
            style={{ alignItems: 'center', justifyContent: 'center', gap: 12, padding: 48 }}
          >
            <div style={{ fontFamily: 'var(--font-editorial)', fontSize: 22, fontWeight: 600 }}>
              {lang === 'de' ? 'Bereit für dein nächstes Meeting' : 'Ready for your next meeting'}
            </div>
            <p style={{ margin: 0, color: 'var(--text-secondary)', fontSize: 13.5 }}>
              {lang === 'de'
                ? 'Starte eine neue Aufnahme, mache entspannt deine Notizen und frag jederzeit die KI.'
                : 'Start a new recording, jot notes calmly, and ask AI anytime.'}
            </p>
            <button type="button" className="btn btn-recording" onClick={onStartAdhocMeeting}>
              <Mic size={14} />
              {t(lang, 'newAdhocMeeting')}
            </button>
          </section>
        )}
      </div>

      {/* Custom & Built-In Meeting Template Studio Modal */}
      {templateModalOpen && (
        <div
          className="hover-backdrop"
          onClick={() => setTemplateModalOpen(false)}
          role="dialog"
          aria-modal="true"
        >
          <div
            className="template-modal-card"
            onClick={(e) => e.stopPropagation()}
            id="meeting-template-modal"
          >
            <div className="section-heading" style={{ marginBottom: 8 }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                <LayoutTemplate size={15} style={{ color: 'var(--accent-sage)' }} />
                {tplDraft.id
                  ? lang === 'de'
                    ? `Template bearbeiten: ${tplDraft.name_de}`
                    : `Edit Template: ${tplDraft.name_de}`
                  : lang === 'de'
                    ? 'Meeting-Templates verwalten'
                    : 'Manage Meeting Templates'}
              </span>
              <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                <button
                  type="button"
                  id="open-template-studio-link"
                  className="mini-btn"
                  onClick={() => {
                    setTemplateModalOpen(false);
                    onOpenTemplateManager();
                  }}
                >
                  {lang === 'de' ? 'Im Studio öffnen →' : 'Open Studio →'}
                </button>
                <button
                  type="button"
                  className="mini-btn"
                  onClick={() => setTemplateModalOpen(false)}
                >
                  <X size={12} />
                </button>
              </div>
            </div>

            <form
              style={{ display: 'flex', flexDirection: 'column', gap: 10 }}
              onSubmit={async (e) => {
                e.preventDefault();
                if (!tplDraft.name_de.trim()) return;
                await onSaveTemplate(tplDraft);
                setTplDraft({
                  name_de: '',
                  description_de: '',
                  sections_prompt:
                    '### Kurzüberblick\n### Kernpunkte\n### Entscheidungen & Action Items',
                });
              }}
            >
              <label style={{ fontSize: 12, fontWeight: 600 }}>
                {lang === 'de' ? 'Template-Name *' : 'Template Name *'}
                <input
                  id="custom-template-name-input"
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={tplDraft.name_de}
                  onChange={(e) => setTplDraft({ ...tplDraft, name_de: e.target.value })}
                  placeholder={lang === 'de' ? 'z. B. Kunden-QBR oder Sprint-Review' : 'e.g. Customer QBR'}
                  required
                />
              </label>
              <label style={{ fontSize: 12, fontWeight: 600 }}>
                {lang === 'de' ? 'Kurzbeschreibung' : 'Short Description'}
                <input
                  id="custom-template-desc-input"
                  className="input-field"
                  style={{ marginTop: 4 }}
                  value={tplDraft.description_de}
                  onChange={(e) => setTplDraft({ ...tplDraft, description_de: e.target.value })}
                  placeholder={
                    lang === 'de'
                      ? 'Wofür soll dieses Template verwendet werden?'
                      : 'When should this template be used?'
                  }
                />
              </label>
              <label style={{ fontSize: 12, fontWeight: 600 }}>
                {lang === 'de' ? 'Struktur & Abschnitts-Anweisungen (Prompt)' : 'Sections & Instructions'}
                <textarea
                  id="custom-template-prompt-input"
                  className="textarea-field"
                  style={{ marginTop: 4, minHeight: 110, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                  value={tplDraft.sections_prompt}
                  onChange={(e) => setTplDraft({ ...tplDraft, sections_prompt: e.target.value })}
                />
              </label>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="submit"
                  id="save-custom-template-btn"
                  className="btn btn-primary"
                  disabled={!tplDraft.name_de.trim()}
                >
                  {tplDraft.id
                    ? lang === 'de'
                      ? 'Änderungen speichern'
                      : 'Save Changes'
                    : lang === 'de'
                      ? 'Template speichern'
                      : 'Save Template'}
                </button>
                {tplDraft.id && (
                  <button
                    type="button"
                    className="btn"
                    onClick={() =>
                      setTplDraft({
                        name_de: '',
                        description_de: '',
                        sections_prompt:
                          '### Kurzüberblick\n### Kernpunkte\n### Entscheidungen & Action Items',
                      })
                    }
                  >
                    {lang === 'de' ? 'Neu anlegen' : 'New Template'}
                  </button>
                )}
                <button
                  type="button"
                  className="btn"
                  onClick={() => setTemplateModalOpen(false)}
                >
                  {lang === 'de' ? 'Schließen' : 'Close'}
                </button>
              </div>
            </form>

            <div style={{ marginTop: 14, paddingTop: 12, borderTop: '1px solid var(--border-subtle)' }}>
              <div style={{ fontSize: 11.5, fontWeight: 600, color: 'var(--text-tertiary)', marginBottom: 6 }}>
                {lang === 'de' ? 'Verfügbare Templates (alle bearbeitbar)' : 'Available Templates (all editable)'} ({templates.length})
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6, maxHeight: 190, overflowY: 'auto' }}>
                {templates.map((tpl) => {
                  const isDef = defaultTemplateId === tpl.id;
                  return (
                    <div
                      key={tpl.id}
                      className="transcript-row"
                      style={{ flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center', padding: '7px 10px' }}
                    >
                      <div style={{ minWidth: 0 }}>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                          <strong style={{ fontSize: 12.5 }}>
                            {lang === 'de' ? tpl.name_de : tpl.name_en}
                          </strong>
                          {isDef && <span className="pill pill-sage">Standard</span>}
                        </div>
                        <div style={{ fontSize: 11.5, color: 'var(--text-tertiary)' }}>
                          {lang === 'de' ? tpl.description_de : tpl.description_en}
                        </div>
                      </div>
                      <div style={{ display: 'flex', gap: 5, alignItems: 'center', flexShrink: 0 }}>
                        <button
                          type="button"
                          className="mini-btn"
                          onClick={() =>
                            setTplDraft({
                              id: tpl.id,
                              name_de: tpl.name_de,
                              name_en: tpl.name_en,
                              description_de: tpl.description_de,
                              description_en: tpl.description_en,
                              icon_key: tpl.icon_key,
                              sections_prompt: tpl.sections_prompt,
                            })
                          }
                          title={lang === 'de' ? 'Bearbeiten' : 'Edit'}
                        >
                          <Pencil size={11} />
                        </button>
                        {!isDef && (
                          <button
                            type="button"
                            className="mini-btn"
                            onClick={() => onSetDefaultTemplate(tpl.id)}
                          >
                            {lang === 'de' ? 'Standard' : 'Default'}
                          </button>
                        )}
                        {tpl.is_builtin ? (
                          <button
                            type="button"
                            className="mini-btn"
                            onClick={() => onResetTemplate(tpl.id)}
                            title={lang === 'de' ? 'Auf Standard zurücksetzen' : 'Reset'}
                          >
                            <RotateCcw size={11} />
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="mini-btn"
                            onClick={() => onDeleteTemplate(tpl.id)}
                            title={lang === 'de' ? 'Löschen' : 'Delete'}
                          >
                            <Trash2 size={11} />
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        </div>
      )}

      {activeLightboxFrame && activeLightboxFrame.image_data_url && (
        <div
          id="screenshare-lightbox"
          className="lightbox-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label={activeLightboxFrame.slide_title}
          onClick={() => setLightboxFrameId(null)}
        >
          <div className="lightbox-dialog" onClick={(e) => e.stopPropagation()}>
            <div className="lightbox-header">
              <div className="lightbox-meta">
                <strong>{activeLightboxFrame.slide_title}</strong>
                <span className="mono-ts">
                  @{formatDurationMs(activeLightboxFrame.captured_at_ms)} ·{' '}
                  {activeLightboxFrame.presenter_name ?? 'Screen-Capture'}
                  {screenshareImages.length > 1
                    ? ` · ${activeLightboxIndex + 1} / ${screenshareImages.length}`
                    : ''}
                </span>
              </div>
              <div className="lightbox-actions">
                {onDeleteScreenShare && (
                  <button
                    type="button"
                    id="screenshare-lightbox-delete-btn"
                    className="mini-btn"
                    disabled={deletingFrameId === activeLightboxFrame.id}
                    title={lang === 'de' ? 'Screenshot löschen' : 'Delete screenshot'}
                    aria-label={lang === 'de' ? 'Screenshot löschen' : 'Delete screenshot'}
                    onClick={() => void handleDeleteScreenShare(activeLightboxFrame.id)}
                  >
                    <Trash2 size={14} />
                  </button>
                )}
                <button
                  type="button"
                  id="screenshare-lightbox-close-btn"
                  className="mini-btn"
                  aria-label={lang === 'de' ? 'Schließen' : 'Close'}
                  onClick={() => setLightboxFrameId(null)}
                >
                  <X size={14} />
                </button>
              </div>
            </div>
            <div className="lightbox-stage">
              {screenshareImages.length > 1 && (
                <button
                  type="button"
                  id="screenshare-lightbox-prev-btn"
                  className="lightbox-nav-btn lightbox-nav-prev"
                  aria-label={lang === 'de' ? 'Vorheriges Bild' : 'Previous image'}
                  onClick={() => {
                    const prevIdx =
                      (activeLightboxIndex - 1 + screenshareImages.length) %
                      screenshareImages.length;
                    setLightboxFrameId(screenshareImages[prevIdx].id);
                  }}
                >
                  <ChevronLeft size={18} />
                </button>
              )}
              <img
                src={activeLightboxFrame.image_data_url}
                alt={activeLightboxFrame.slide_title}
              />
              {screenshareImages.length > 1 && (
                <button
                  type="button"
                  id="screenshare-lightbox-next-btn"
                  className="lightbox-nav-btn lightbox-nav-next"
                  aria-label={lang === 'de' ? 'Nächstes Bild' : 'Next image'}
                  onClick={() => {
                    const nextIdx = (activeLightboxIndex + 1) % screenshareImages.length;
                    setLightboxFrameId(screenshareImages[nextIdx].id);
                  }}
                >
                  <ChevronRight size={18} />
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
