import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import type { BacktextRealtimeEvent, MediaImportState, Meeting } from '../types';

const m = vi.hoisted(() => ({
  rpc: vi.fn(),
  pick: vi.fn(),
  tauri: vi.fn(() => true),
  emit: (_ev: unknown) => {},
  windowShown: new Set<() => void>(),
}));
vi.mock('../lib/ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/ipc')>()),
  callRpc: m.rpc,
  pickMediaFile: m.pick,
  isTauriRuntime: m.tauri,
  subscribeBacktextEvents: (cb: (ev: BacktextRealtimeEvent) => void) => {
    m.emit = cb as (ev: unknown) => void;
    return () => {};
  },
  subscribeMainWindowShown: (cb: () => void) => {
    m.windowShown.add(cb);
    return () => m.windowShown.delete(cb);
  },
  subscribeOpenMeeting: () => () => {},
  subscribeOpenRoute: () => () => {},
  subscribeHoverShown: () => () => {},
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function meeting(id: string, title: string): Meeting {
  return {
    id,
    title,
    calendar_event_id: null,
    status: 'completed',
    started_at: '2027-01-01T10:00:00Z',
    ended_at: '2027-01-01T11:00:00Z',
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
  };
}

const old = meeting('old', 'Altes Meeting');
const imported = meeting('imp', 'Interview');

function progress(over: Partial<MediaImportState> = {}): MediaImportState {
  return {
    meeting_id: 'imp',
    file_name: 'Interview.m4a',
    stage: 'transcribing',
    progress_pct: 40,
    error: null,
    ...over,
  };
}

let meetings: Meeting[];
let running: MediaImportState | null;
let captureStatus: unknown;
let startError: string | null;
let root: Root | null = null;
let container: HTMLDivElement;

beforeEach(() => {
  meetings = [old];
  running = null;
  captureStatus = { mode: 'active' };
  startError = null;
  m.tauri.mockReturnValue(true);
  m.pick.mockReset().mockResolvedValue('/tmp/Interview.m4a');
  m.rpc.mockReset().mockImplementation(async (cmd: string, args?: { meetingId?: string }) => {
    switch (cmd) {
      case 'get_bootstrap':
        return {
          profile: { display_name: 'Luka', ui_language: 'de', email: null, organization: '' },
          capture_status: captureStatus,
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
          meetings,
          episodes: [],
          persons: [],
          snapshots: [],
          ollama_models: [],
          recipes: [],
          templates: [],
          folders: [],
          context_tasks: [],
        };
      case 'get_meeting_detail': {
        const found = meetings.find((x) => x.id === args?.meetingId);
        return found
          ? {
              meeting: found,
              transcript: [],
              screenshares: [],
              chat_messages: [],
              note_revisions: [],
              speaker_merges: [],
            }
          : null;
      }
      case 'start_media_import':
        if (startError) throw new Error(startError);
        meetings = [imported, old];
        return { meeting_id: 'imp' };
      case 'get_media_import':
        return running;
      case 'cancel_media_import':
        return { cancelled: true };
      case 'get_company_favicons':
        return { icons: {} };
      default:
        return [];
    }
  });
  localStorage.setItem('backtext-setup-guide-v1-dismissed', '1');
  // Below 1060px the meeting list is a closed drawer
  window.innerWidth = 1400;
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
});

const $ = <T extends Element = HTMLElement>(sel: string) => document.querySelector<T>(sel);

async function click(sel: string) {
  await act(async () => $(sel)!.click());
}

async function openMeetings() {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(<App />));
  await click('#nav-meetings');
}

async function emit(state: MediaImportState) {
  await act(async () => m.emit({ event: 'media_import_progress', payload: state }));
}

const title = () => $<HTMLInputElement>('.granola-title-input')?.value;
const button = () => $<HTMLButtonElement>('#import-media-btn');

describe('Media import', () => {
  it('hides the button outside Tauri', async () => {
    m.tauri.mockReturnValue(false);
    await openMeetings();
    expect($('#new-meeting-btn')).not.toBeNull();
    expect(button()).toBeNull();
  });

  it('starts the import for the chosen file and opens the meeting', async () => {
    await openMeetings();
    expect(button()!.title).toBe('Audio- oder Videodatei importieren');
    expect(button()!.getAttribute('aria-label')).toBe('Audio- oder Videodatei importieren');
    await click('#import-media-btn');
    expect(m.rpc).toHaveBeenCalledWith('start_media_import', { path: '/tmp/Interview.m4a' });
    expect(title()).toBe('Interview');
    expect(button()!.disabled).toBe(true);
    expect($('#media-import-progress')!.textContent).toContain('Interview.m4a');
  });

  it('calls nothing if the dialog is closed without a file', async () => {
    m.pick.mockResolvedValue(null);
    await openMeetings();
    await click('#import-media-btn');
    expect(m.rpc).not.toHaveBeenCalledWith('start_media_import', expect.anything());
    expect($('#media-import-progress')).toBeNull();
    expect(button()!.disabled).toBe(false);
  });

  it('shows the refusal of the backend until it is closed', async () => {
    startError = 'Die Datei ist länger als 4 Stunden.';
    await openMeetings();
    await click('#import-media-btn');
    expect($('#media-import-progress [role="alert"]')!.textContent).toContain(startError);
    expect(button()!.disabled).toBe(false);
    await click('#media-import-dismiss-btn');
    expect($('#media-import-progress')).toBeNull();
  });

  it('shows stage and percent and cancels', async () => {
    await openMeetings();
    await emit(progress());
    const line = $('#media-import-progress')!;
    expect(line.textContent).toContain('Wird transkribiert');
    expect(line.textContent).toContain('40 %');
    await click('#media-import-cancel-btn');
    expect(m.rpc).toHaveBeenCalledWith('cancel_media_import');
  });

  it('shows no error when the user cancels during the conversion', async () => {
    await openMeetings();
    let reject: (err: Error) => void = () => {};
    const rpc = m.rpc.getMockImplementation()!;
    m.rpc.mockImplementation((cmd: string, args?: unknown) =>
      cmd === 'start_media_import'
        ? new Promise((_, rej) => (reject = rej))
        : rpc(cmd, args),
    );
    await click('#import-media-btn');
    await emit(progress({ stage: 'converting', progress_pct: 0 }));
    await emit(progress({ stage: 'cancelled' }));
    await act(async () => reject(new Error('Der Import wurde abgebrochen.')));
    expect($('#media-import-progress')).toBeNull();
    expect(button()!.disabled).toBe(false);

    // A later refusal is shown again
    startError = 'Dieses Dateiformat wird nicht unterstützt.';
    m.rpc.mockImplementation(rpc);
    await click('#import-media-btn');
    expect($('#media-import-progress')!.textContent).toContain(startError);
  });

  /** Starts an import whose conversion ends only when the returned functions are called. */
  async function startConversion() {
    let resolve: (value: unknown) => void = () => {};
    let reject: (err: Error) => void = () => {};
    const rpc = m.rpc.getMockImplementation()!;
    m.rpc.mockImplementation((cmd: string, args?: unknown) =>
      cmd === 'start_media_import'
        ? new Promise((res, rej) => ([resolve, reject] = [res, rej]))
        : rpc(cmd, args),
    );
    await click('#import-media-btn');
    await emit(progress({ stage: 'converting', progress_pct: 0 }));
    return {
      finish: () => act(async () => resolve({ meeting_id: 'imp' })),
      fail: (message: string) => act(async () => reject(new Error(message))),
    };
  }

  it('shows no error either if the command is rejected before the event arrives', async () => {
    await openMeetings();
    const conversion = await startConversion();
    await click('#media-import-cancel-btn');
    await conversion.fail('Der Import wurde abgebrochen.');
    expect($('#media-import-progress [role="alert"]')).toBeNull();
    await emit(progress({ stage: 'cancelled' }));
    expect($('#media-import-progress')).toBeNull();
    expect(button()!.disabled).toBe(false);
  });

  it('shows the error if the import failed before the cancel reached it', async () => {
    await openMeetings();
    const conversion = await startConversion();
    await click('#media-import-cancel-btn');
    await conversion.fail('Nicht lesbar.');
    await emit(progress({ stage: 'error', error: 'Nicht lesbar.' }));
    expect($('#media-import-progress [role="alert"]')!.textContent).toContain('Nicht lesbar.');
  });

  it('keeps an error when the window is shown again, but not an ended import', async () => {
    await openMeetings();
    await emit(progress({ stage: 'error', error: 'Keine Sprache erkannt.' }));
    await act(async () => m.windowShown.forEach((cb) => cb()));
    expect($('#media-import-progress [role="alert"]')!.textContent).toContain('Keine Sprache');

    await emit(progress());
    await act(async () => m.windowShown.forEach((cb) => cb()));
    expect($('#media-import-progress')).toBeNull();
  });

  it('does not leave a meeting that the user opened during the conversion', async () => {
    const other = meeting('other', 'Anderes Meeting');
    meetings = [old, other];
    await openMeetings();
    const conversion = await startConversion();
    const card = [...container.querySelectorAll<HTMLElement>('.meeting-list-card')].find((c) =>
      c.textContent!.includes('Anderes Meeting'),
    )!;
    await act(async () => card.click());
    expect(title()).toBe('Anderes Meeting');

    meetings = [imported, old, other];
    await conversion.finish();
    expect(title()).toBe('Anderes Meeting');
    expect(
      [...container.querySelectorAll('.meeting-list-card')].map((c) => c.textContent).join(),
    ).toContain('Interview');
  });

  it('restores the progress line after a reload', async () => {
    running = progress({ stage: 'converting', progress_pct: 5 });
    await openMeetings();
    expect($('#media-import-progress')!.textContent).toContain('Wird umgewandelt');
    expect(button()!.disabled).toBe(true);
  });

  it('is disabled while a meeting is being recorded', async () => {
    captureStatus = {
      mode: 'recording_meeting',
      meeting_id: 'x',
      meeting_title: 'x',
      started_at: '2027-01-02T10:00:00Z',
    };
    await openMeetings();
    expect(button()!.disabled).toBe(true);
  });

  it.each(['cancelled', 'error'] as const)(
    'on "%s" with a deleted meeting clears the selection and refreshes the list',
    async (stage) => {
      await openMeetings();
      await click('#import-media-btn');
      expect(title()).toBe('Interview');
      meetings = [old];
      await emit(progress({ stage, error: stage === 'error' ? 'Keine Sprache erkannt.' : null }));
      expect(title()).toBeUndefined();
      expect(
        [...container.querySelectorAll('.meeting-list-card')].map((c) => c.textContent).join(),
      ).not.toContain('Interview');
      expect(button()!.disabled).toBe(false);
      if (stage === 'error') {
        expect($('#media-import-progress')!.textContent).toContain('Keine Sprache erkannt.');
      } else {
        expect($('#media-import-progress')).toBeNull();
      }
    },
  );

  it('hides the line when done', async () => {
    await openMeetings();
    await emit(progress({ stage: 'summarizing', progress_pct: 90 }));
    expect($('#media-import-progress')!.textContent).toContain('Wird zusammengefasst');
    await emit(progress({ stage: 'done', progress_pct: 100 }));
    expect($('#media-import-progress')).toBeNull();
  });
});
