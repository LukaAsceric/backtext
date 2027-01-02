import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { formatDueDate, isOverdue, resolveDueDate, toIsoDay } from '../lib/dueDate';
import { buildUnifiedTasks } from '../lib/tasksViewModel';
import { filterTodayActionItems } from '../lib/todayActions';
import { TasksView } from '../views/TasksView';
import { TodayView } from '../views/TodayView';
import type { ContextTask, Meeting } from '../types';

const rpc = vi.hoisted(() => vi.fn());
vi.mock('../lib/ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/ipc')>()),
  callRpc: rpc,
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// Friday, 2027-01-01
const NOW = new Date(2027, 0, 1, 12, 0, 0);
const LAST_WEEK = new Date(2026, 11, 25, 10, 0, 0);

function meeting(overrides: Partial<Meeting> = {}): Meeting {
  return {
    id: 'm1',
    title: 'Sync',
    calendar_event_id: null,
    status: 'completed',
    started_at: NOW.toISOString(),
    ended_at: NOW.toISOString(),
    detected_app: 'Zoom',
    project_tag: null,
    template_id: 'general',
    prep_brief: null,
    raw_user_notes: '',
    executive_summary: '',
    enhanced_markdown: '',
    action_items: [],
    participants: [],
    transcript_count: 0,
    screenshare_count: 0,
    ...overrides,
  };
}

function task(overrides: Partial<ContextTask> = {}): ContextTask {
  return {
    id: 'ct1',
    task: 'Angebot senden',
    owner: 'Luka',
    requester: null,
    due_hint: null,
    project_tag: null,
    status: 'accepted',
    confidence: 1,
    direction: 'self_commitment',
    extraction_mode: 'manual',
    rationale: '',
    evidence_quote: '',
    source_kind: 'manual',
    source_app: 'backtext',
    source_window_title: '',
    source_url: null,
    source_snapshot_id: null,
    source_episode_id: null,
    fingerprint_hash: 'f',
    notified_at: NOW.toISOString(),
    created_at: NOW.toISOString(),
    updated_at: NOW.toISOString(),
    expires_at: null,
    ...overrides,
  };
}

let root: Root | null = null;
let container: HTMLDivElement;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] });
  vi.setSystemTime(NOW);
  rpc.mockReset();
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  vi.useRealTimers();
  vi.unstubAllEnvs();
});

async function render(node: React.ReactNode) {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(node));
}

const $ = <T extends Element = HTMLElement>(sel: string) => document.querySelector<T>(sel)!;

async function click(sel: string) {
  await act(async () => $(sel).click());
}

async function type(sel: string, value: string) {
  const el = $<HTMLInputElement>(sel);
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  await act(async () => {
    Object.getOwnPropertyDescriptor(proto.prototype, 'value')!.set!.call(el, value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

describe('dueDate', () => {
  it('resolves ISO days, weekdays against the anchor, and nothing else', () => {
    expect(resolveDueDate('2027-01-06', NOW)).toEqual({
      date: new Date(2027, 0, 6),
      explicit: true,
    });
    expect(resolveDueDate('Mittwoch', NOW, NOW.toISOString())).toEqual({
      date: new Date(2027, 0, 6),
      explicit: false,
    });
    expect(resolveDueDate('Nächster Sync', NOW)).toBeNull();
    expect(resolveDueDate('2027-02-30', NOW)).toBeNull();
    expect(resolveDueDate(null, NOW)).toBeNull();
  });

  it('puts a date without a year next to its anchor', () => {
    expect(resolveDueDate('15.12.', NOW, LAST_WEEK)?.date).toEqual(new Date(2026, 11, 15));
    expect(resolveDueDate('6. Januar', NOW, LAST_WEEK)?.date).toEqual(new Date(2027, 0, 6));
  });

  it('takes the first day on or after 30 days before the anchor if no year is given', () => {
    const day = (hint: string, anchor: Date) => toIsoDay(resolveDueDate(hint, anchor, anchor)!.date);
    const january = new Date(2027, 0, 2);
    expect(day('bis 30.9.', january)).toBe('2027-09-30');
    expect(day('15.12.', january)).toBe('2026-12-15');
    expect(day('31.12.', january)).toBe('2026-12-31');
    expect(day('31.01.', new Date(2026, 6, 20))).toBe('2027-01-31');
    expect(day('29.2.', january)).toBe('2028-02-29');
  });

  it('does not read version numbers or ratios as dates', () => {
    expect(resolveDueDate('nach Release 2.4', NOW)).toBeNull();
    expect(resolveDueDate('Kapitel 3/4 fertig', NOW)).toBeNull();
    for (const hint of ['bis 2.4', '2.4.', 'bis zum 2.4', 'by 2/4', 'Release am 2.4.']) {
      expect(resolveDueDate(hint, NOW)?.date, hint).toEqual(new Date(2027, 3, 2));
    }
  });

  it('reads a year-less number pair among date-context words', () => {
    const january = new Date(2027, 0, 2);
    const expected: Record<string, string> = {
      'bis Freitag, 15.1': '2027-01-15',
      'Fr 15.1': '2027-01-15',
      '15.1 EOD': '2027-01-15',
      'bis spätestens 30.9': '2027-09-30',
      'bis Ende 30.09': '2027-09-30',
      'am 15.12 um 10 Uhr': '2026-12-15',
      'by Fri, 15.1 at 14:30': '2027-01-15',
      'due 12/15': '2026-12-15',
    };
    for (const [hint, day] of Object.entries(expected)) {
      const due = resolveDueDate(hint, january, january);
      expect(due && toIsoDay(due.date), hint).toBe(day);
      expect(due?.explicit, hint).toBe(true);
    }
    for (const hint of [
      'nach Release 2.4',
      'Version 2.4',
      'v2.4',
      'Kapitel 3.2',
      'Sprint 12/15',
      '1.9.20',
    ]) {
      expect(resolveDueDate(hint, january, january), hint).toBeNull();
    }
  });

  it.each(['Europe/Berlin', 'America/Los_Angeles'])('keeps the local day in %s', (tz) => {
    vi.stubEnv('TZ', tz);
    expect(new Date(2027, 2, 28, 12).getTimezoneOffset()).toBe(tz === 'Europe/Berlin' ? -120 : 420);
    expect(toIsoDay(new Date(2027, 2, 28, 23, 30))).toBe('2027-03-28');
    expect(toIsoDay(resolveDueDate('2027-03-28', NOW)!.date)).toBe('2027-03-28');
  });

  it('marks only explicit past dates as overdue', () => {
    expect(isOverdue('2026-12-31', NOW)).toBe(true);
    expect(isOverdue('2027-01-01', NOW)).toBe(false);
    expect(isOverdue('Heute', NOW, LAST_WEEK)).toBe(false);
  });

  it('formats relative to today and adds the year only if it differs', () => {
    expect(formatDueDate(new Date(2027, 0, 1), NOW, 'de')).toBe('Heute');
    expect(formatDueDate(new Date(2027, 0, 2), NOW, 'de')).toBe('Morgen');
    expect(formatDueDate(new Date(2026, 11, 31), NOW, 'de')).toBe('Gestern');
    expect(formatDueDate(new Date(2027, 0, 6), NOW, 'de')).toBe('Mi., 6. Jan.');
    expect(formatDueDate(new Date(2026, 11, 28), NOW, 'de')).toContain('2026');
    expect(formatDueDate(new Date(2027, 0, 2), NOW, 'en')).toBe('Tomorrow');
  });
});

describe('Today and task list', () => {
  const items = (due_hint: string, id: string) => ({
    id,
    task: id,
    owner: 'Ich',
    due_hint,
    completed: false,
  });

  it('keeps overdue explicit dates on Today but not old relative hints', () => {
    const result = filterTodayActionItems(
      [
        meeting({
          started_at: LAST_WEEK.toISOString(),
          action_items: [items('2026-12-30', 'past'), items('Heute', 'oldToday')],
        }),
      ],
      'Luka',
      NOW,
    );
    expect(result.map((r) => r.actionId)).toEqual(['past']);
    expect(result[0].overdue).toBe(true);
  });

  it('sorts open tasks by date with undated last, and never marks done tasks overdue', () => {
    const list = buildUnifiedTasks(
      [],
      [
        task({ id: 'none', updated_at: '2027-01-01T11:00:00Z' }),
        task({ id: 'later', due_hint: '2027-01-09' }),
        task({ id: 'past', due_hint: '2026-12-30' }),
        task({ id: 'done', due_hint: '2026-12-30', status: 'completed' }),
      ],
      'Luka',
      null,
      NOW,
    );
    expect(list.map((i) => i.contextTaskId)).toEqual(['past', 'later', 'none', 'done']);
    expect(list.map((i) => i.overdue)).toEqual([true, false, false, false]);
    expect(list[0].dueDate).toBe('2026-12-30');
    expect(list[2].dueDate).toBeNull();
  });

  it('hides accepted tasks dated in the future from Today', async () => {
    const noop = async () => {};
    await render(
      <TodayView
        lang="de"
        permissions={{
          platform: 'macos',
          accessibility_granted: true,
          screen_capture_granted: true,
          microphone_granted: true,
          calendar_granted: true,
        }}
        telemetry={{ demo_data_present: false } as never}
        meetings={[]}
        episodes={[]}
        contextTasks={[
          task({ id: 'future', due_hint: '2027-01-06' }),
          task({ id: 'today', due_hint: '2027-01-01' }),
          task({ id: 'past', due_hint: '2026-12-30' }),
          task({ id: 'undated' }),
          task({ id: 'vague', due_hint: 'Nächster Sync' }),
        ]}
        onStartAdhocMeeting={noop}
        onStartScheduledMeeting={noop}
        onOpenMeeting={() => {}}
        onRequestPermission={noop}
        onRefreshPermissions={noop}
        onClearDemoData={noop}
        onSyncCalendars={noop}
      />,
    );
    const ids = [...document.querySelectorAll('[data-context-task-id]')].map((el) =>
      el.getAttribute('data-context-task-id'),
    );
    expect(ids).toEqual(['today', 'past', 'undated', 'vague']);
    expect($('[data-context-task-id="past"]').textContent).toContain('Überfällig');
    expect($('[data-context-task-id="today"]').textContent).toContain('Heute');
    expect($('[data-context-task-id="today"]').textContent).toContain('Selbst angelegt');
    expect($('[data-context-task-id="vague"]').textContent).toContain('Nächster Sync');
  });
});

describe('task dialog', () => {
  const noop = async () => {};

  async function renderTasks(props: Partial<React.ComponentProps<typeof TasksView>>) {
    await render(
      <TasksView
        lang="de"
        currentUserName="Luka"
        meetings={[]}
        contextTasks={[]}
        onToggleMeetingActionItem={noop}
        onUpdateContextTaskStatus={noop}
        onDeleteContextTask={noop}
        onLoadDismissedContextTasks={async () => []}
        onScanContextTasks={noop}
        onOpenMeeting={() => {}}
        onOpenSettings={() => {}}
        onCreateTask={async () => task()}
        onEditTask={noop}
        {...props}
      />,
    );
  }

  it('creates a task with an ISO day and keeps Save disabled while the text is blank', async () => {
    const onCreateTask = vi.fn(async () => task());
    await renderTasks({ onCreateTask });
    await click('#new-task-btn');
    expect($('#task-edit-dialog')).not.toBeNull();
    expect($<HTMLButtonElement>('#task-edit-save').disabled).toBe(true);
    await type('#task-edit-text', '  ');
    expect($<HTMLButtonElement>('#task-edit-save').disabled).toBe(true);
    await type('#task-edit-text', ' Folien bauen ');
    await type('#task-edit-due', '2027-01-06');
    await click('#task-edit-save');
    expect(onCreateTask).toHaveBeenCalledWith({
      task: 'Folien bauen',
      dueHint: '2027-01-06',
      owner: '',
      projectTag: null,
    });
    expect($('#task-edit-dialog')).toBeNull();
  });

  it('keeps an unresolvable hint unless it is removed', async () => {
    const onEditTask = vi.fn(noop);
    await renderTasks({ contextTasks: [task({ due_hint: 'Nächster Sync' })], onEditTask });
    await click('#task-detail-edit-btn');
    expect($('#task-edit-dialog').textContent).toContain('Nächster Sync');
    await type('#task-edit-text', 'Neu');
    await click('#task-edit-save');
    expect(onEditTask).toHaveBeenLastCalledWith(
      expect.objectContaining({ contextTaskId: 'ct1' }),
      expect.objectContaining({ task: 'Neu', dueHint: 'Nächster Sync' }),
    );

    await click('[data-edit-task-key="ctx:ct1"]');
    await click('#task-edit-due-remove');
    await click('#task-edit-save');
    expect(onEditTask).toHaveBeenLastCalledWith(
      expect.anything(),
      expect.objectContaining({ dueHint: null }),
    );
  });

  it('prefills the resolved date, keeps the relative hint if untouched, and can clear it', async () => {
    const onEditTask = vi.fn(noop);
    await renderTasks({ contextTasks: [task({ due_hint: 'Mittwoch' })], onEditTask });
    await click('#task-detail-edit-btn');
    expect($<HTMLInputElement>('#task-edit-due').value).toBe('2027-01-06');
    await click('#task-edit-save');
    expect(onEditTask).toHaveBeenLastCalledWith(
      expect.anything(),
      expect.objectContaining({ dueHint: 'Mittwoch' }),
    );
    await click('#task-detail-edit-btn');
    await type('#task-edit-due', '');
    await click('#task-edit-save');
    expect(onEditTask).toHaveBeenLastCalledWith(
      expect.anything(),
      expect.objectContaining({ dueHint: null }),
    );
  });

  it('closes on Escape and shows a save error without closing', async () => {
    await renderTasks({
      onCreateTask: async () => {
        throw new Error('Ungültiges Datum');
      },
    });
    await click('#new-task-btn');
    await type('#task-edit-text', 'x');
    await click('#task-edit-save');
    expect($('#task-edit-dialog').textContent).toContain('Ungültiges Datum');
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    });
    expect($('#task-edit-dialog')).toBeNull();
  });

  it('shows the stored owner, not the user, behind an emptied owner field', async () => {
    await renderTasks({ contextTasks: [task({ owner: 'Anna' })] });
    await click('#task-detail-edit-btn');
    await type('#task-edit-owner', '');
    expect($<HTMLInputElement>('#task-edit-owner').placeholder).toBe('Anna');
  });

  it('leaves Enter on a button inside a row to that button', async () => {
    await renderTasks({
      contextTasks: [
        task({ id: 'first', due_hint: '2027-01-02' }),
        task({ id: 'second', due_hint: '2027-01-03' }),
      ],
    });
    const event = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
    await act(async () => {
      $('[data-edit-task-key="ctx:second"]').dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(false);
    expect($('[data-task-key="ctx:first"]').className).toContain('selected');
    expect($('[data-task-key="ctx:second"]').className).not.toContain('selected');
  });

  it('labels manual tasks and hides empty provenance', async () => {
    await renderTasks({ contextTasks: [task()] });
    const detail = $('#tasks-detail-pane').textContent!;
    expect(detail).toContain('Selbst angelegt');
    expect(detail).not.toContain('backtext');
    expect(detail).not.toContain('Erkennung');
    expect(detail).not.toContain('Konfidenz');
    expect(detail).not.toContain('Richtung');
    expect(detail).not.toContain('Wörtlicher Beleg');
  });
});

describe('App wiring', () => {
  it('sends create_manual_task, edit_context_task and edit_action_item', async () => {
    const own = task();
    const mtg = meeting({
      action_items: [
        { id: 'a1', task: 'Protokoll', owner: 'Luka', due_hint: null, completed: false },
      ],
    });
    const boot = {
      profile: { display_name: 'Luka', ui_language: 'de', email: null, organization: '' },
      capture_status: 'active',
      ai_settings: { voice_typing_templates: [] },
      permissions: {
        platform: 'macos',
        accessibility_granted: true,
        screen_capture_granted: true,
        microphone_granted: true,
        calendar_granted: true,
      },
      telemetry: { demo_data_present: false },
      mcp_policy: { http_port: 39421 },
      meetings: [mtg],
      episodes: [],
      persons: [],
      snapshots: [],
      ollama_models: [],
      recipes: [],
      templates: [],
      folders: [],
      context_tasks: [],
    };
    rpc.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_bootstrap') return boot;
      if (cmd === 'create_manual_task') return own;
      if (cmd === 'edit_context_task') return { ...own, task: 'Angebot v2' };
      if (cmd === 'edit_action_item') {
        return { meeting: { ...mtg, action_items: [{ ...mtg.action_items[0], task: 'Neu' }] } };
      }
      if (cmd === 'get_meeting_detail') return null;
      if (cmd === 'get_company_favicons') return { icons: {} };
      return [];
    });
    localStorage.setItem('backtext-setup-guide-v1-dismissed', '1');
    await render(<App />);
    await click('#nav-tasks');

    await click('#new-task-btn');
    await type('#task-edit-text', 'Angebot senden');
    await type('#task-edit-due', '2027-01-06');
    await click('#task-edit-save');
    expect(rpc).toHaveBeenCalledWith('create_manual_task', {
      task: 'Angebot senden',
      dueDate: '2027-01-06',
      owner: '',
      projectTag: null,
    });

    await click('[data-edit-task-key="ctx:ct1"]');
    await type('#task-edit-text', 'Angebot v2');
    await click('#task-edit-save');
    expect(rpc).toHaveBeenCalledWith('edit_context_task', {
      id: 'ct1',
      task: 'Angebot v2',
      dueHint: null,
      owner: 'Luka',
      projectTag: null,
    });
    expect($('[data-task-key="ctx:ct1"]').textContent).toContain('Angebot v2');

    await click('[data-edit-task-key="mtg:m1:a1"]');
    expect($('#task-edit-project')).toBeNull();
    await type('#task-edit-text', 'Neu');
    await click('#task-edit-save');
    expect(rpc).toHaveBeenCalledWith('edit_action_item', {
      meetingId: 'm1',
      actionId: 'a1',
      task: 'Neu',
      dueHint: null,
      owner: 'Luka',
    });
    expect($('[data-task-key="mtg:m1:a1"]').textContent).toContain('Neu');
  });
});
