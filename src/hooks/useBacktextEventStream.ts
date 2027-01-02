import { useEffect, useRef } from 'react';
import type React from 'react';
import type {
  ActionItem,
  BootstrapPayload,
  CaptureStatus,
  ContextTask,
  GranolaImportProgressPayload,
  MediaImportState,
  MeetingDetail,
  MeetingParticipant,
  RecordingAudioLevel,
  ScreenShareFrame,
  TranscriptSegment,
  UpdateCheckResult,
  UpdateInstallProgressPayload,
  VoiceTypingStatePayload,
  WhisperModelInfo,
} from '../types';
import {
  callRpc,
  subscribeBacktextEvents,
  subscribeMainWindowShown,
  subscribeOpenMeeting,
  subscribeOpenRoute,
} from '../lib/ipc';
import { parseVoiceEditStatus } from '../lib/voiceEditStatus';
import type { GuideNavKey } from '../components/SetupGuide';
import type { SettingsTab } from '../views/SettingsView';

const AMBIENT_REFRESH_DEBOUNCE_MS = 2500;

interface UseBacktextEventStreamOptions {
  isHoverStandalone: boolean;
  refreshBootstrap: (preferredMeetingId?: string) => Promise<void>;
  refreshAmbientBootstrap?: () => Promise<void>;
  setData: React.Dispatch<React.SetStateAction<BootstrapPayload | null>>;
  setSelectedMeeting: React.Dispatch<React.SetStateAction<MeetingDetail | null>>;
  setStreamingByThread: React.Dispatch<React.SetStateAction<Record<string, string>>>;
  setRecordingLevel: React.Dispatch<React.SetStateAction<RecordingAudioLevel | null>>;
  setVoiceTypingState: React.Dispatch<React.SetStateAction<VoiceTypingStatePayload | null>>;
  setUpdateProgress: React.Dispatch<React.SetStateAction<UpdateInstallProgressPayload | null>>;
  setGranolaImportProgress: React.Dispatch<
    React.SetStateAction<GranolaImportProgressPayload | null>
  >;
  setMediaImport?: React.Dispatch<React.SetStateAction<MediaImportState | null>>;
  setActiveNav: React.Dispatch<React.SetStateAction<GuideNavKey>>;
  setSettingsInitialTab: React.Dispatch<React.SetStateAction<SettingsTab | undefined>>;
  setUpdateInfo: React.Dispatch<React.SetStateAction<UpdateCheckResult | null>>;
  onOpenContextTasks?: () => void;
  onOpenTasksRoute?: (filter: 'suggested' | 'completed') => void;
  onRecipeSchedulesChanged?: (scheduleId?: string) => void;
  onOpenChatThread?: (threadId: string) => void;
}

export function useBacktextEventStream({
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
  setMediaImport,
  setActiveNav,
  setSettingsInitialTab,
  setUpdateInfo,
  onOpenContextTasks,
  onOpenTasksRoute,
  onRecipeSchedulesChanged,
  onOpenChatThread,
}: UseBacktextEventStreamOptions): void {
  const vtClearTimerRef = useRef<number | null>(null);
  const ambientRefreshTimerRef = useRef<number | null>(null);
  const pendingAmbientRefreshRef = useRef<boolean>(false);

  // Subscribe to live backend streaming events (Tauri EventBus / HTTP SSE)
  useEffect(() => {
    const runAmbientRefresh = () => {
      pendingAmbientRefreshRef.current = false;
      if (refreshAmbientBootstrap) {
        void refreshAmbientBootstrap();
      } else {
        void refreshBootstrap();
      }
    };

    const scheduleAmbientRefresh = () => {
      if (typeof document !== 'undefined' && document.hidden) {
        pendingAmbientRefreshRef.current = true;
        return;
      }
      if (ambientRefreshTimerRef.current !== null) return;
      ambientRefreshTimerRef.current = window.setTimeout(() => {
        ambientRefreshTimerRef.current = null;
        if (typeof document !== 'undefined' && document.hidden) {
          pendingAmbientRefreshRef.current = true;
          return;
        }
        runAmbientRefresh();
      }, AMBIENT_REFRESH_DEBOUNCE_MS);
    };

    const onVisibilityChange = () => {
      if (
        !isHoverStandalone &&
        typeof document !== 'undefined' &&
        !document.hidden &&
        pendingAmbientRefreshRef.current
      ) {
        if (ambientRefreshTimerRef.current !== null) {
          window.clearTimeout(ambientRefreshTimerRef.current);
          ambientRefreshTimerRef.current = null;
        }
        runAmbientRefresh();
      }
    };
    if (!isHoverStandalone && typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }

    // When main window is restored from menubar tray, Rust suppressed ambient/telemetry events
    // while hidden, so perform one lightweight catch-up refresh immediately.
    const unsubMainShown = isHoverStandalone
      ? () => {}
      : subscribeMainWindowShown(() => {
          if (ambientRefreshTimerRef.current !== null) {
            window.clearTimeout(ambientRefreshTimerRef.current);
            ambientRefreshTimerRef.current = null;
          }
          runAmbientRefresh();
          onRecipeSchedulesChanged?.();
        });

    const unsub = subscribeBacktextEvents((ev) => {
      // Standalone Hover overlay only needs chat streaming, voice typing, capture status,
      // and (while visible) latest ambient snapshot refresh — ignore main-window churn.
      if (isHoverStandalone) {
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
        } else if (ev.event === 'capture_status_changed') {
          const nextStatus = ev.payload as CaptureStatus;
          setData((prev) => (prev ? { ...prev, capture_status: nextStatus } : prev));
        } else if (ev.event === 'context_snapshot_captured') {
          if (typeof document === 'undefined' || !document.hidden) {
            scheduleAmbientRefresh();
          }
        }
        return;
      }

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
      } else if (
        ev.event === 'screen_share_captured' ||
        ev.event === 'screenshare_captured'
      ) {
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
        setData((prev) =>
          prev
            ? {
                ...prev,
                meetings: prev.meetings.map((m) =>
                  m.id === frame.meeting_id
                    ? { ...m, screenshare_count: m.screenshare_count + 1 }
                    : m,
                ),
              }
            : prev,
        );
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
        void callRpc('get_meeting_detail', {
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
      } else if (ev.event === 'meeting_prep_updated') {
        const p = ev.payload as { meeting_id: string; prep_brief: string };
        setSelectedMeeting((prev) =>
          prev && prev.meeting.id === p.meeting_id
            ? {
                ...prev,
                meeting: { ...prev.meeting, prep_brief: p.prep_brief },
              }
            : prev,
        );
        setData((prev) =>
          prev
            ? {
                ...prev,
                meetings: prev.meetings.map((m) =>
                  m.id === p.meeting_id ? { ...m, prep_brief: p.prep_brief } : m,
                ),
              }
            : prev,
        );
      } else if (ev.event === 'dictation_word_auto_added') {
        // While hidden, `subscribeMainWindowShown` refreshes everything on the next open.
        if (!document.hidden) void refreshBootstrap();
      } else if (ev.event === 'voice_typing_state_changed') {
        const p = ev.payload as VoiceTypingStatePayload;
        setVoiceTypingState(p);
        if (vtClearTimerRef.current !== null) {
          window.clearTimeout(vtClearTimerRef.current);
          vtClearTimerRef.current = null;
        }
        const voiceEditPhase = parseVoiceEditStatus(p)?.phase;
        if (
          !p.active &&
          !p.status.includes('Transkribiert & bereinigt') &&
          voiceEditPhase !== 'working'
        ) {
          // The reason why nothing was changed needs as long as in the HUD (`src-tauri/src/lib.rs`).
          const delayMs =
            p.status === 'Abgebrochen'
              ? 180
              : voiceEditPhase === 'unchanged' || /^(STT-Fehler|Mikrofon-|Kein aktives Mikrofon)/.test(p.status)
                ? 2600
                : 1000;
          vtClearTimerRef.current = window.setTimeout(() => {
            vtClearTimerRef.current = null;
            setVoiceTypingState((cur) => (cur && !cur.active ? null : cur));
          }, delayMs);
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
      } else if (ev.event === 'context_diagnostic_logged') {
        const entry = ev.payload as NonNullable<BootstrapPayload['context_diagnostics']>[number];
        setData((prev) => {
          if (!prev) return prev;
          const existing = prev.context_diagnostics ?? [];
          if (existing.some((x) => x.id === entry.id)) return prev;
          return {
            ...prev,
            context_diagnostics: [entry, ...existing].slice(0, 60),
          };
        });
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
      } else if (ev.event === 'media_import_progress') {
        const state = ev.payload as MediaImportState;
        setMediaImport?.(state);
        // A failed or cancelled import may have deleted its meeting; the refresh then
        // drops it from the list and clears the selection.
        if (state.stage === 'done' || state.stage === 'error' || state.stage === 'cancelled') {
          void refreshBootstrap();
        }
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
        void refreshBootstrap(payload.meeting_id);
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
        void refreshBootstrap(payload.meeting_id);
      } else if (ev.event === 'meeting_action_item_updated') {
        const payload = ev.payload as { meeting_id: string; action_item: ActionItem };
        setData((prev) =>
          prev
            ? {
                ...prev,
                meetings: prev.meetings.map((m) =>
                  m.id === payload.meeting_id
                    ? {
                        ...m,
                        action_items: m.action_items.map((a) =>
                          a.id === payload.action_item.id ? payload.action_item : a,
                        ),
                      }
                    : m,
                ),
              }
            : prev,
        );
        setSelectedMeeting((prev) =>
          prev && prev.meeting.id === payload.meeting_id
            ? {
                ...prev,
                meeting: {
                  ...prev.meeting,
                  action_items: prev.meeting.action_items.map((a) =>
                    a.id === payload.action_item.id ? payload.action_item : a,
                  ),
                },
              }
            : prev,
        );
      } else if (ev.event === 'meeting_action_item_deleted') {
        const payload = ev.payload as { meeting_id: string; action_id: string };
        setData((prev) =>
          prev
            ? {
                ...prev,
                meetings: prev.meetings.map((m) =>
                  m.id === payload.meeting_id
                    ? {
                        ...m,
                        action_items: m.action_items.filter((a) => a.id !== payload.action_id),
                      }
                    : m,
                ),
              }
            : prev,
        );
        setSelectedMeeting((prev) =>
          prev && prev.meeting.id === payload.meeting_id
            ? {
                ...prev,
                meeting: {
                  ...prev.meeting,
                  action_items: prev.meeting.action_items.filter(
                    (a) => a.id !== payload.action_id,
                  ),
                },
              }
            : prev,
        );
      } else if (ev.event === 'recipe_schedule_updated') {
        onRecipeSchedulesChanged?.((ev.payload as { schedule_id: string }).schedule_id);
      } else if (ev.event === 'context_task_updated') {
        const updated = ev.payload as ContextTask;
        setData((prev) => {
          if (!prev) return prev;
          const rest = (prev.context_tasks ?? []).filter((t) => t.id !== updated.id);
          const next = updated.status === 'dismissed' ? rest : [updated, ...rest];
          next.sort((a, b) => {
            const rank = (s: string) => (s === 'suggested' ? 0 : s === 'accepted' ? 1 : 2);
            const rd = rank(a.status) - rank(b.status);
            if (rd !== 0) return rd;
            return b.created_at.localeCompare(a.created_at);
          });
          return { ...prev, context_tasks: next };
        });
      } else if (
        ev.event === 'calendar_synced' ||
        ev.event === 'context_episode_updated' ||
        ev.event === 'context_snapshot_captured'
      ) {
        scheduleAmbientRefresh();
      }
    });
    return () => {
      if (vtClearTimerRef.current !== null) {
        window.clearTimeout(vtClearTimerRef.current);
        vtClearTimerRef.current = null;
      }
      if (ambientRefreshTimerRef.current !== null) {
        window.clearTimeout(ambientRefreshTimerRef.current);
        ambientRefreshTimerRef.current = null;
      }
      if (!isHoverStandalone && typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      unsubMainShown();
      unsub();
    };
  }, [
    isHoverStandalone,
    onRecipeSchedulesChanged,
    refreshAmbientBootstrap,
    refreshBootstrap,
    setData,
    setGranolaImportProgress,
    setMediaImport,
    setRecordingLevel,
    setSelectedMeeting,
    setStreamingByThread,
    setUpdateProgress,
    setVoiceTypingState,
  ]);

  // Clicking a native macOS notification brings backtext to the front and opens that exact meeting
  useEffect(() => {
    if (isHoverStandalone) return;
    return subscribeOpenMeeting(async (meetingId) => {
      try {
        const detail = await callRpc('get_meeting_detail', {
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
  }, [isHoverStandalone, setActiveNav, setSelectedMeeting]);

  // Clicking an update notification jumps straight to Settings -> System & Updates with live Release Notes
  useEffect(() => {
    if (isHoverStandalone) return;
    return subscribeOpenRoute(async (route) => {
      if (route === 'settings:system') {
        setSettingsInitialTab('system');
        setActiveNav('settings');
        try {
          const info = await callRpc('check_for_updates');
          setUpdateInfo(info);
        } catch {
          // ignore network errors
        }
      } else if (route === 'today:context-tasks' || route === 'tasks:suggestions') {
        setActiveNav('tasks');
        onOpenTasksRoute?.('suggested');
        onOpenContextTasks?.();
      } else if (route === 'tasks:completed') {
        setActiveNav('tasks');
        onOpenTasksRoute?.('completed');
      } else if (route.startsWith('chat:')) {
        onOpenChatThread?.(route.slice('chat:'.length));
      }
    });
  }, [
    isHoverStandalone,
    onOpenChatThread,
    onOpenContextTasks,
    onOpenTasksRoute,
    setActiveNav,
    setSettingsInitialTab,
    setUpdateInfo,
  ]);
}
