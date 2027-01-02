import React from 'react';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { BacktextRealtimeEvent } from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const {
  subscribeBacktextEventsMock,
  subscribeMainWindowShownMock,
  subscribeOpenMeetingMock,
  subscribeOpenRouteMock,
  callRpcMock,
} = vi.hoisted(() => ({
  subscribeBacktextEventsMock: vi.fn<(cb: (ev: BacktextRealtimeEvent) => void) => () => void>(
    () => () => {},
  ),
  subscribeMainWindowShownMock: vi.fn<(cb: () => void) => () => void>(() => () => {}),
  subscribeOpenMeetingMock: vi.fn<(cb: (meetingId: string) => void) => () => void>(
    () => () => {},
  ),
  subscribeOpenRouteMock: vi.fn<(cb: (route: string) => void) => () => void>(() => () => {}),
  callRpcMock: vi.fn(),
}));

vi.mock('../lib/ipc', () => ({
  callRpc: callRpcMock,
  subscribeBacktextEvents: subscribeBacktextEventsMock,
  subscribeMainWindowShown: subscribeMainWindowShownMock,
  subscribeOpenMeeting: subscribeOpenMeetingMock,
  subscribeOpenRoute: subscribeOpenRouteMock,
}));

import { useBacktextEventStream } from '../hooks/useBacktextEventStream';

interface HarnessProps {
  isHoverStandalone: boolean;
  refreshBootstrap: (preferredMeetingId?: string) => Promise<void>;
  refreshAmbientBootstrap: () => Promise<void>;
  setData: React.Dispatch<React.SetStateAction<never>>;
  setStreamingByThread: React.Dispatch<React.SetStateAction<Record<string, string>>>;
  setVoiceTypingState?: () => void;
}

const EventStreamHarness: React.FC<HarnessProps> = ({
  isHoverStandalone,
  refreshBootstrap,
  refreshAmbientBootstrap,
  setData,
  setStreamingByThread,
  setVoiceTypingState = vi.fn(),
}) => {
  useBacktextEventStream({
    isHoverStandalone,
    refreshBootstrap,
    refreshAmbientBootstrap,
    setData: setData as never,
    setSelectedMeeting: vi.fn(),
    setStreamingByThread,
    setRecordingLevel: vi.fn(),
    setVoiceTypingState,
    setUpdateProgress: vi.fn(),
    setGranolaImportProgress: vi.fn(),
    setActiveNav: vi.fn(),
    setSettingsInitialTab: vi.fn(),
    setUpdateInfo: vi.fn(),
  });
  return null;
};

function setDocumentHidden(hidden: boolean): void {
  Object.defineProperty(document, 'hidden', {
    configurable: true,
    get: () => hidden,
  });
}

describe('useBacktextEventStream resource budgeting & visibility throttling', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    setDocumentHidden(false);
    subscribeBacktextEventsMock.mockReset();
    subscribeMainWindowShownMock.mockReset();
    subscribeOpenMeetingMock.mockReset();
    subscribeOpenRouteMock.mockReset();
    subscribeMainWindowShownMock.mockImplementation(() => () => {});
    subscribeOpenMeetingMock.mockImplementation(() => () => {});
    subscribeOpenRouteMock.mockImplementation(() => () => {});
    callRpcMock.mockReset();
  });

  afterEach(() => {
    setDocumentHidden(false);
    vi.useRealTimers();
  });

  it('keeps the reason for an unchanged selection readable as long as the HUD does', () => {
    let eventHandler: ((ev: BacktextRealtimeEvent) => void) | null = null;
    subscribeBacktextEventsMock.mockImplementation((cb) => {
      eventHandler = cb;
      return () => {};
    });
    const setVoiceTypingState = vi.fn();
    const root = createRoot(document.createElement('div'));
    act(() => {
      root.render(
        <EventStreamHarness
          isHoverStandalone={false}
          refreshBootstrap={vi.fn()}
          refreshAmbientBootstrap={vi.fn()}
          setData={vi.fn()}
          setStreamingByThread={vi.fn()}
          setVoiceTypingState={setVoiceTypingState}
        />,
      );
    });
    // Same duration as `delay_ms` for these statuses in `src-tauri/src/lib.rs`.
    for (const [status, visibleMs] of [
      ['Andere App aktiv · nichts geändert', 2600],
      ['Auswahl geändert', 1000],
      ['Abgebrochen', 180],
    ] as const) {
      act(() => {
        eventHandler?.({
          event: 'voice_typing_state_changed',
          payload: { active: false, mode: 'system', status, text: null, target_app: 'Notes' },
        } as BacktextRealtimeEvent);
      });
      setVoiceTypingState.mockClear();
      act(() => void vi.advanceTimersByTime(visibleMs - 1));
      expect(setVoiceTypingState, status).not.toHaveBeenCalled();
      act(() => void vi.advanceTimersByTime(1));
      expect(setVoiceTypingState, status).toHaveBeenCalledTimes(1);
    }
    act(() => root.unmount());
  });

  it('coalesces ambient snapshot/episode/calendar bursts into one lightweight refresh and defers while document.hidden', () => {
    let eventHandler: ((ev: BacktextRealtimeEvent) => void) | null = null;
    let mainShownHandler: (() => void) | null = null;
    subscribeBacktextEventsMock.mockImplementation((cb) => {
      eventHandler = cb;
      return () => {};
    });
    subscribeMainWindowShownMock.mockImplementation((cb) => {
      mainShownHandler = cb;
      return () => {};
    });

    const refreshBootstrap = vi.fn(async () => {});
    const refreshAmbientBootstrap = vi.fn(async () => {});

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <EventStreamHarness
          isHoverStandalone={false}
          refreshBootstrap={refreshBootstrap}
          refreshAmbientBootstrap={refreshAmbientBootstrap}
          setData={vi.fn()}
          setStreamingByThread={vi.fn()}
        />,
      );
    });

    // Burst of 3 ambient events while visible -> coalesced into a single lightweight refresh after 2.5s
    act(() => {
      eventHandler?.({
        event: 'context_snapshot_captured',
        payload: { app_name: 'Safari', window_title: 'Docs' },
      });
      eventHandler?.({
        event: 'context_episode_updated',
        payload: {},
      });
      eventHandler?.({
        event: 'calendar_synced',
        payload: { imported_count: 1 },
      });
    });

    expect(refreshAmbientBootstrap).not.toHaveBeenCalled();
    expect(refreshBootstrap).not.toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(2500);
    });
    expect(refreshAmbientBootstrap).toHaveBeenCalledTimes(1);
    expect(refreshBootstrap).not.toHaveBeenCalled();

    // While hidden, ambient events MUST NOT trigger any RPC until document becomes visible again
    setDocumentHidden(true);
    act(() => {
      eventHandler?.({
        event: 'context_snapshot_captured',
        payload: { app_name: 'Slack', window_title: '#general' },
      });
      vi.advanceTimersByTime(10_000);
    });
    expect(refreshAmbientBootstrap).toHaveBeenCalledTimes(1);

    // Becoming visible flushes the deferred ambient refresh once immediately
    setDocumentHidden(false);
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(refreshAmbientBootstrap).toHaveBeenCalledTimes(2);

    // Restoring main window from menubar tray triggers a single catch-up ambient refresh
    act(() => {
      mainShownHandler?.();
    });
    expect(refreshAmbientBootstrap).toHaveBeenCalledTimes(3);
    expect(refreshBootstrap).not.toHaveBeenCalled();

    act(() => root.unmount());
    container.remove();
  });

  it('ignores main-window churn events in standalone Hover overlay while keeping chat streaming active', () => {
    let eventHandler: ((ev: BacktextRealtimeEvent) => void) | null = null;
    subscribeBacktextEventsMock.mockImplementation((cb) => {
      eventHandler = cb;
      return () => {};
    });

    const refreshBootstrap = vi.fn(async () => {});
    const refreshAmbientBootstrap = vi.fn(async () => {});
    const setData = vi.fn();
    const setStreamingByThread = vi.fn();

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <EventStreamHarness
          isHoverStandalone
          refreshBootstrap={refreshBootstrap}
          refreshAmbientBootstrap={refreshAmbientBootstrap}
          setData={setData}
          setStreamingByThread={setStreamingByThread}
        />,
      );
    });

    // Main-window-only events must be ignored completely in standalone Hover mode
    act(() => {
      eventHandler?.({ event: 'daemon_telemetry_updated', payload: { ticks_processed: 42 } });
      eventHandler?.({ event: 'context_diagnostic_logged', payload: { id: 'd1' } });
      eventHandler?.({ event: 'calendar_synced', payload: { imported_count: 2 } });
      eventHandler?.({ event: 'context_episode_updated', payload: {} });
      eventHandler?.({ event: 'meeting_detected', payload: { meeting_id: 'm1' } });
      vi.advanceTimersByTime(5000);
    });

    expect(setData).not.toHaveBeenCalled();
    expect(refreshBootstrap).not.toHaveBeenCalled();
    expect(refreshAmbientBootstrap).not.toHaveBeenCalled();

    // Chat stream deltas MUST still update Hover overlay
    act(() => {
      eventHandler?.({
        event: 'chat_stream_delta',
        payload: { thread_id: 'global:workspace', message_id: 'msg1', delta: 'Hi', done: false },
      });
    });
    expect(setStreamingByThread).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
    container.remove();
  });
});
