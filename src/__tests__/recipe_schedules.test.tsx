import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { RecipesStudioView } from '../views/RecipesStudioView';
import type { Recipe, RecipeScheduleView } from '../types';

const rpc = vi.hoisted(() => vi.fn());
const route = vi.hoisted(() => ({ handler: (_route: string) => {} }));
vi.mock('../lib/ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/ipc')>()),
  callRpc: rpc,
  subscribeOpenRoute: (handler: (r: string) => void) => {
    route.handler = handler;
    return () => {};
  },
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
Element.prototype.scrollIntoView ??= () => {};

function recipe(id: string, scope: Recipe['scope']): Recipe {
  return {
    id,
    slug: `/${id}`,
    name_de: id,
    name_en: id,
    description_de: '',
    description_en: '',
    icon_key: 'sparkles',
    scope,
    prompt_template: 'x',
    preferred_model: null,
    is_builtin: false,
    is_favorite: false,
    usage_count: 0,
  };
}

const RECIPES = [
  recipe('week', 'multi_meeting'),
  recipe('desk', 'ambient_workspace'),
  recipe('solo', 'single_meeting'),
];

// Monday 2027-01-04, 08:00 local
const NEXT = new Date(2027, 0, 4, 8, 0).toISOString();

function schedule(overrides: Partial<RecipeScheduleView> = {}): RecipeScheduleView {
  return {
    id: 'abc',
    recipe_id: 'week',
    time: '08:00',
    weekdays: [1, 2, 3, 4, 5],
    enabled: true,
    created_at: NEXT,
    last_run_at: null,
    last_status: null,
    last_error: null,
    last_thread_id: null,
    next_run_at: NEXT,
    ...overrides,
  };
}

let stored: RecipeScheduleView[] = [];
let root: Root | null = null;
let container: HTMLDivElement;
const opened = vi.fn();

beforeEach(() => {
  stored = [];
  opened.mockReset();
  rpc.mockReset();
  rpc.mockImplementation(async (cmd: string) => {
    if (cmd === 'run_recipe_schedule_now') return { thread_id: 'schedule:abc:2027-01-04' };
    return stored;
  });
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  localStorage.clear();
});

async function render(node: React.ReactNode) {
  if (!root) {
    container = document.body.appendChild(document.createElement('div'));
    root = createRoot(container);
  }
  await act(async () => root!.render(node));
}

const $ = <T extends Element = HTMLElement>(sel: string) => document.querySelector<T>(sel)!;
const click = (sel: string) => act(async () => $(sel).click());

function studio(nonce = 0) {
  const noop = async () => {};
  return (
    <RecipesStudioView
      lang="de"
      recipes={RECIPES}
      templates={[]}
      defaultTemplateId="general"
      scheduleRefreshNonce={nonce}
      onOpenChatThread={opened}
      onSaveRecipe={noop}
      onDeleteRecipe={noop}
      onRunRecipeInToday={noop}
      onSaveTemplate={noop}
      onDeleteTemplate={noop}
      onResetTemplate={noop}
      onSetDefaultTemplate={noop}
    />
  );
}

async function open(recipeId: string) {
  await render(studio());
  await click(`#recipe-list-item-${recipeId}`);
}

describe('recipe schedules', () => {
  it('shows the section for cross-meeting and work-context recipes only', async () => {
    await open('week');
    expect($('#add-recipe-schedule-btn')).not.toBeNull();
    expect($('#recipe-schedule-section').textContent).toContain(
      'KI-Modell, das für den Chat gewählt ist',
    );
    await click('#recipe-list-item-desk');
    expect($('#add-recipe-schedule-btn')).not.toBeNull();
    await click('#recipe-list-item-solo');
    expect($('#add-recipe-schedule-btn')).toBeNull();
    expect($('#recipe-schedule-section').textContent).toContain(
      'Nur für Recipes über mehrere Meetings oder den Arbeitskontext.',
    );
  });

  it('adds a schedule for 08:00 on Monday to Friday', async () => {
    await open('week');
    await click('#add-recipe-schedule-btn');
    expect(rpc).toHaveBeenCalledWith('save_recipe_schedule', {
      schedule: { recipe_id: 'week', time: '08:00', weekdays: [1, 2, 3, 4, 5], enabled: true },
    });
  });

  it('saves weekdays, time and switch, but keeps the last weekday', async () => {
    stored = [schedule({ weekdays: [3] }), schedule({ id: 'other', recipe_id: 'desk' })];
    await open('week');
    expect($('#recipe-schedule-other')).toBeNull();
    const day = (n: number) => `#recipe-schedule-abc-day-${n}`;
    expect($(day(3)).getAttribute('aria-pressed')).toBe('true');
    expect($(day(1)).getAttribute('aria-pressed')).toBe('false');

    await click(day(3));
    expect(rpc).not.toHaveBeenCalledWith('save_recipe_schedule', expect.anything());

    const base = { id: 'abc', recipe_id: 'week', time: '08:00', weekdays: [3], enabled: true };
    await click(day(1));
    expect(rpc).toHaveBeenLastCalledWith('save_recipe_schedule', {
      schedule: { ...base, weekdays: [1, 3] },
    });

    stored = [schedule({ weekdays: [3] })];
    await render(studio(1));
    await click('#recipe-schedule-abc-enabled');
    expect(rpc).toHaveBeenLastCalledWith('save_recipe_schedule', {
      schedule: { ...base, enabled: false },
    });

    stored = [schedule({ weekdays: [3] })];
    await render(studio(2));
    const time = $<HTMLInputElement>('#recipe-schedule-abc-time');
    await act(async () => {
      time.value = '17:30';
      time.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
    });
    expect(rpc).toHaveBeenLastCalledWith('save_recipe_schedule', {
      schedule: { ...base, time: '17:30' },
    });

    await click('#recipe-schedule-abc-delete');
    expect(rpc).toHaveBeenLastCalledWith('delete_recipe_schedule', { id: 'abc' });
  });

  it('shows the next run, the error text and opens the last result', async () => {
    stored = [
      schedule({
        last_status: 'error',
        last_error: 'Kein Modell erreichbar',
        last_thread_id: 'schedule:abc:2027-01-01',
      }),
    ];
    await open('week');
    const row = $('#recipe-schedule-abc');
    expect(row.textContent).toContain('Nächster Lauf: Mo., 08:00');
    expect(row.textContent).toContain('Kein Modell erreichbar');
    await click('#recipe-schedule-abc-open');
    expect(opened).toHaveBeenCalledWith('schedule:abc:2027-01-01');
  });

  it('shows why saving failed', async () => {
    rpc.mockImplementation(async (cmd: string) => {
      if (cmd === 'save_recipe_schedule') throw 'Maximal 20 Zeitpläne';
      return [];
    });
    await open('week');
    await click('#add-recipe-schedule-btn');
    expect($('#recipe-schedule-section').textContent).toContain('Maximal 20 Zeitpläne');
  });

  it('runs now and stays disabled while a run is in progress', async () => {
    stored = [schedule()];
    await open('week');
    stored = [schedule({ last_status: 'running' })];
    await click('#recipe-schedule-abc-run');
    expect(rpc).toHaveBeenCalledWith('run_recipe_schedule_now', { id: 'abc' });
    expect($<HTMLButtonElement>('#recipe-schedule-abc-run').disabled).toBe(true);

    stored = [schedule({ last_status: 'ok' })];
    await render(studio(1));
    expect($<HTMLButtonElement>('#recipe-schedule-abc-run').disabled).toBe(false);
  });

  it('opens the chat of a schedule from its notification', async () => {
    rpc.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_bootstrap') {
        return {
          permissions: {
            platform: 'macos',
            accessibility_granted: true,
            screen_capture_granted: true,
            microphone_granted: true,
            calendar_granted: true,
          },
          ai_settings: {},
          capture_status: { mode: 'active' },
          telemetry: {},
          profile: {},
          mcp_policy: { http_port: 39421 },
          meetings: [],
          dictations: [],
          episodes: [],
          persons: [],
          snapshots: [],
          ollama_models: [],
          recipes: [],
          templates: [],
          folders: [],
          context_tasks: [],
        };
      }
      if (cmd === 'get_chat_messages') return [];
      return [];
    });
    localStorage.setItem('backtext-setup-guide-v1-dismissed', '1');
    await render(<App />);
    await act(async () => route.handler('chat:schedule:abc:2027-01-04'));
    expect(rpc).toHaveBeenCalledWith('get_chat_messages', {
      threadId: 'schedule:abc:2027-01-04',
    });
    expect($('#unified-command-sheet')).not.toBeNull();
  });
});
