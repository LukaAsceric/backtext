import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi } from 'vitest';
import {
  filterTodayActionItems,
  isActionAssignedToUser,
  isActionDueTodayOrUndated,
} from '../lib/todayActions';
import { UnifiedCommandDock } from '../components/UnifiedCommandDock';
import { TodayView } from '../views/TodayView';
import type { ContextTask, Meeting } from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// Friday, 2026-12-04 14:30 local time
const FRI_TODAY = new Date(2026, 11, 4, 14, 30, 0);
const THU_YESTERDAY = new Date(2026, 11, 3, 10, 0, 0);
const WED_TWO_DAYS_AGO = new Date(2026, 11, 2, 10, 0, 0);
const TWO_WEEKS_AGO = new Date(2026, 10, 20, 10, 0, 0);

function makeMeeting(overrides?: Partial<Meeting>): Meeting {
  return {
    id: 'm_1',
    title: 'Weekly Sync',
    calendar_event_id: null,
    status: 'completed',
    started_at: FRI_TODAY.toISOString(),
    ended_at: FRI_TODAY.toISOString(),
    detected_app: 'Zoom',
    project_tag: null,
    template_id: 'general',
    series_key: null,
    folder_ids: [],
    prep_brief: null,
    raw_user_notes: '',
    executive_summary: '',
    enhanced_markdown: '',
    action_items: [],
    participants: [],
    transcript_count: 0,
    screenshare_count: 0,
    duration_ms: 0,
    ...overrides,
  };
}

describe('todayActions ownership matching', () => {
  it('matches self pronouns, full name, first name, and multi-owner lists while excluding others', () => {
    expect(isActionAssignedToUser('Ich', 'Luka Asceric')).toBe(true);
    expect(isActionAssignedToUser('Me', 'Luka Asceric')).toBe(true);
    expect(isActionAssignedToUser('Self', 'Luka Asceric')).toBe(true);
    expect(isActionAssignedToUser('Luka', 'Luka Asceric')).toBe(true);
    expect(isActionAssignedToUser('Luka Asceric', 'Luka Asceric')).toBe(true);
    expect(isActionAssignedToUser('Luka & Anna', 'Luka Asceric')).toBe(true);
    expect(isActionAssignedToUser('Anna, Ich', 'Luka Asceric')).toBe(true);

    expect(isActionAssignedToUser('Anna', 'Luka Asceric')).toBe(false);
    expect(isActionAssignedToUser('Lukas', 'Luka Asceric')).toBe(false);
    expect(isActionAssignedToUser('Team', 'Luka Asceric')).toBe(false);
    expect(isActionAssignedToUser('', 'Luka Asceric')).toBe(false);
    expect(isActionAssignedToUser(null, 'Luka Asceric')).toBe(false);
  });
});

describe('todayActions due_hint date matching', () => {
  it('includes undated tasks and placeholders', () => {
    expect(isActionDueTodayOrUndated(null, FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('', FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('offen', FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('TBD', FRI_TODAY)).toBe(true);
  });

  it('matches explicit dates falling on today and rejects other dates', () => {
    expect(isActionDueTodayOrUndated('2026-12-04', FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('bis 04.12.2026', FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('4.12.', FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('4. Dezember', FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('Dec 4, 2026', FRI_TODAY)).toBe(true);

    expect(isActionDueTodayOrUndated('2026-12-05', FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('05.12.2026', FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('12.12.', FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('5. Dezember', FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('2025-12-04', FRI_TODAY)).toBe(false);
  });

  it('resolves relative day words and weekdays accurately against meeting date', () => {
    // Today's meeting
    expect(isActionDueTodayOrUndated('Heute', FRI_TODAY, FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('Today', FRI_TODAY, FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('EOD', FRI_TODAY, FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('Freitag', FRI_TODAY, FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('bis Fr.', FRI_TODAY, FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('Morgen', FRI_TODAY, FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('Mittwoch', FRI_TODAY, FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('Nächsten Freitag', FRI_TODAY, FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('Nächste Woche', FRI_TODAY, FRI_TODAY)).toBe(false);
    expect(isActionDueTodayOrUndated('Nächster Sync', FRI_TODAY, FRI_TODAY)).toBe(false);

    // Yesterday's meeting ("Morgen" -> today!)
    expect(isActionDueTodayOrUndated('Morgen', FRI_TODAY, THU_YESTERDAY)).toBe(true);
    expect(isActionDueTodayOrUndated('Heute', FRI_TODAY, THU_YESTERDAY)).toBe(false);

    // Wednesday's meeting ("Freitag" -> today! "Übermorgen" -> today!)
    expect(isActionDueTodayOrUndated('Freitag', FRI_TODAY, WED_TWO_DAYS_AGO)).toBe(true);
    expect(isActionDueTodayOrUndated('Übermorgen', FRI_TODAY, WED_TWO_DAYS_AGO)).toBe(true);

    // Two weeks ago meeting ("Freitag" was two weeks ago, NOT today!)
    expect(isActionDueTodayOrUndated('Freitag', FRI_TODAY, TWO_WEEKS_AGO)).toBe(false);
  });

  it('does not misparse German/English prose containing short words like "so" or "do"', () => {
    // Sunday would be wrong on Friday, and "so schnell wie möglich" from today should be included
    expect(isActionDueTodayOrUndated('so schnell wie möglich', FRI_TODAY, FRI_TODAY)).toBe(true);
    expect(isActionDueTodayOrUndated('do next week', FRI_TODAY, FRI_TODAY)).toBe(false);
  });
});

describe('filterTodayActionItems integration', () => {
  it('filters to own open items due today or undated, prioritizing due-today items first', () => {
    const meetings: Meeting[] = [
      makeMeeting({
        id: 'm_today',
        title: 'Produkt-Sync',
        started_at: FRI_TODAY.toISOString(),
        participants: [
          {
            speaker_label: 'SPEAKER_0',
            display_name: 'Luka A.',
            email: null,
            person_id: null,
            is_self: true,
            talk_time_ms: 10000,
            identification_source: 'mic_self',
            confidence: 1,
          },
        ],
        action_items: [
          { id: 'a_undated', task: 'Backlog aufräumen', owner: 'Ich', due_hint: null, completed: false },
          { id: 'a_today', task: 'Release notes senden', owner: 'Luka', due_hint: 'Heute', completed: false },
          { id: 'a_tomorrow', task: 'Roadmap reviewen', owner: 'Luka', due_hint: 'Morgen', completed: false },
          { id: 'a_other', task: 'Mockups liefern', owner: 'Clara', due_hint: 'Heute', completed: false },
          { id: 'a_done', task: 'PR gemerged', owner: 'Luka', due_hint: 'Heute', completed: true },
        ],
      }),
      makeMeeting({
        id: 'm_yesterday',
        title: 'Kunden-Call',
        started_at: THU_YESTERDAY.toISOString(),
        action_items: [
          { id: 'a_yest_morgen', task: 'Angebot verschicken', owner: 'Luka Asceric', due_hint: 'Morgen', completed: false },
          { id: 'a_yest_heute', task: 'Alte Aufgabe von gestern', owner: 'Luka', due_hint: 'Heute', completed: false },
        ],
      }),
    ];

    const result = filterTodayActionItems(meetings, 'Luka Asceric', FRI_TODAY);
    expect(result.map((r) => r.actionId)).toEqual(['a_today', 'a_yest_morgen', 'a_undated']);
    expect(result[0].hasTodayDate).toBe(true);
    expect(result[1].hasTodayDate).toBe(true);
    expect(result[2].hasTodayDate).toBe(false);
  });
});

describe('UnifiedCommandDock smooth enter/exit animation lifecycle', () => {
  it('keeps sheet mounted briefly during close transition before unmounting cleanly', async () => {
    vi.useFakeTimers();
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    const baseProps = {
      lang: 'de' as const,
      onOpenChange: vi.fn(),
      mode: 'chat' as const,
      onModeChange: vi.fn(),
      scopeLabel: 'Gesamter Workspace',
      isScoped: false,
      onOpenMeeting: vi.fn(),
      onOpenContext: vi.fn(),
      recipes: [],
      messages: [],
      threads: [],
      activeThreadId: 'global:workspace',
      onSelectThread: async () => {},
      onNewThread: vi.fn(),
      onDeleteThread: async () => {},
      busy: false,
      onExecuteChat: async () => {},
      onSearchMemory: async () => [],
    };

    // Mount open -> sheet visible, pill hidden
    act(() => {
      root.render(<UnifiedCommandDock {...baseProps} open={true} />);
    });
    expect(container.querySelector('#unified-command-sheet')).not.toBeNull();
    expect(
      container.querySelector('#unified-command-dock-pill')?.classList.contains('is-hidden'),
    ).toBe(true);

    // Close -> sheet loses .is-visible immediately (exit animation plays) and unmounts after 230ms
    act(() => {
      root.render(<UnifiedCommandDock {...baseProps} open={false} />);
    });
    const sheetDuringExit = container.querySelector('#unified-command-sheet');
    expect(sheetDuringExit).not.toBeNull();
    expect(sheetDuringExit?.classList.contains('is-visible')).toBe(false);
    expect(
      container.querySelector('#unified-command-dock-pill')?.classList.contains('is-hidden'),
    ).toBe(false);

    act(() => {
      vi.advanceTimersByTime(250);
    });
    expect(container.querySelector('#unified-command-sheet')).toBeNull();

    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });
});

describe('TodayView context tasks & suggestions', () => {
  it('renders accepted tasks, shows suggestion inbox with verbatim quotes, and invokes accept/dismiss/complete', async () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    const onUpdateContextTaskStatus = vi.fn(async () => {});

    const contextTasks: ContextTask[] = [
      {
        id: 'ct_acc_1',
        task: 'Vertrag prüfen und zurücksenden',
        owner: 'Luka',
        requester: null,
        due_hint: 'Heute',
        project_tag: 'ACME',
        status: 'accepted',
        confidence: 0.95,
        direction: 'self_commitment',
        extraction_mode: 'hybrid_llm',
        rationale: 'Eigene Zusage',
        evidence_quote: 'Ich schicke den Vertrag heute noch raus.',
        source_kind: 'email',
        source_app: 'Mail',
        source_window_title: 'Re: Vertrag',
        source_url: null,
        source_snapshot_id: null,
        source_episode_id: null,
        fingerprint_hash: 'fp_1',
        notified_at: null,
        created_at: '2026-12-14T09:00:00Z',
        updated_at: '2026-12-14T09:00:00Z',
        expires_at: null,
      },
      {
        id: 'ct_sug_1',
        task: 'API-Spec für Partner freigeben',
        owner: 'Luka',
        requester: 'Clara',
        due_hint: 'bis Freitag',
        project_tag: null,
        status: 'suggested',
        confidence: 0.91,
        direction: 'direct_request_to_me',
        extraction_mode: 'offline_rule',
        rationale: 'Direkte Bitte in Slack',
        evidence_quote: 'Luka, kannst du bitte bis Freitag die API-Spec freigeben?',
        source_kind: 'chat',
        source_app: 'Slack',
        source_window_title: '#partner-api',
        source_url: null,
        source_snapshot_id: null,
        source_episode_id: null,
        fingerprint_hash: 'fp_2',
        notified_at: null,
        created_at: '2026-12-14T10:00:00Z',
        updated_at: '2026-12-14T10:00:00Z',
        expires_at: '2026-12-21T10:00:00Z',
      },
    ];

    act(() => {
      root.render(
        <TodayView
          lang="de"
          currentUserName="Luka"
          permissions={{
            platform: 'macos',
            accessibility_granted: true,
            screen_capture_granted: true,
            microphone_granted: true,
            calendar_granted: true,
            idle_seconds: 0,
            screen_locked: false,
          }}
          telemetry={{
            loop_running: true,
            poll_interval_secs: 4,
            ticks_processed: 10,
            snapshots_accepted: 5,
            snapshots_filtered: 2,
            last_window_app: null,
            last_window_title: null,
            last_tick_at: null,
            meeting_detector_phase: 'idle',
            db_encrypted: true,
            keychain_backend: 'macos-keychain',
            autostart_enabled: false,
            global_shortcut: '⌥ Space',
            voice_typing_shortcut: 'Fn',
            voice_typing_context_shortcut: '⌥⇧C',
            voice_typing_trigger_mode: 'hold',
            demo_data_present: false,
            whisper_cli_detected: false,
            whisper_server_detected: false,
            crispasr_detected: true,
            speakrs_detected: false,
            neural_voiceprints_ready: false,
            neural_voiceprint_backend: 'CPU',
            persistent_signing_ready: true,
            claude_cli_detected: false,
            codex_cli_detected: false,
            antigravity_cli_detected: false,
            local_granola_cache_detected: false,
          }}
          meetings={[]}
          episodes={[]}
          contextTasks={contextTasks}
          onStartAdhocMeeting={async () => {}}
          onStartScheduledMeeting={async () => {}}
          onOpenMeeting={() => {}}
          onUpdateContextTaskStatus={onUpdateContextTaskStatus}
          onRequestPermission={async () => {}}
          onRefreshPermissions={async () => {}}
          onClearDemoData={async () => {}}
          onSyncCalendars={async () => {}}
        />,
      );
    });

    expect(container.textContent).toContain('Vertrag prüfen und zurücksenden');
    expect(container.textContent).toContain('API-Spec für Partner freigeben');
    expect(container.textContent).toContain(
      'Luka, kannst du bitte bis Freitag die API-Spec freigeben?',
    );
    expect(container.textContent).toContain('91%');

    const suggestionCard = container.querySelector('[data-context-suggestion-id="ct_sug_1"]');
    expect(suggestionCard).not.toBeNull();
    const buttons = suggestionCard?.querySelectorAll('button') ?? [];
    await act(async () => {
      buttons[0]?.click();
    });
    expect(onUpdateContextTaskStatus).toHaveBeenCalledWith('ct_sug_1', 'accepted');

    await act(async () => {
      buttons[1]?.click();
    });
    expect(onUpdateContextTaskStatus).toHaveBeenCalledWith('ct_sug_1', 'dismissed');

    const acceptedRowCheck = container.querySelector(
      '[data-context-task-id="ct_acc_1"] .today-action-check',
    ) as HTMLButtonElement | null;
    await act(async () => {
      acceptedRowCheck?.click();
    });
    expect(onUpdateContextTaskStatus).toHaveBeenCalledWith('ct_acc_1', 'completed');

    act(() => root.unmount());
    container.remove();
  });
});
