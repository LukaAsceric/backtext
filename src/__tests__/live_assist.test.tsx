import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CheatSheet, CheatSheetEntry, LiveAssistState } from '../types';

const ipc = vi.hoisted(() => ({
  callRpc: vi.fn(),
  handlers: new Set<(ev: unknown) => void>(),
}));
vi.mock('../lib/ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/ipc')>()),
  callRpc: ipc.callRpc,
  subscribeBacktextEvents: (handler: (ev: unknown) => void) => {
    ipc.handlers.add(handler);
    return () => ipc.handlers.delete(handler);
  },
}));

import { CheatSheetTab } from '../components/CheatSheetTab';
import { CheatSheetOverlay, LiveAnswerOverlay } from '../components/LiveAssistOverlays';
import { formatKeyCombo, parseAnswer } from '../lib/liveAssist';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const SOURCES = [{ tag: 'Q1', label: 'Jour fixe, 12.11.2026' }];
const entry = (id: string, patch: Partial<CheatSheetEntry> = {}): CheatSheetEntry => ({
  id,
  question: `Frage ${id}?`,
  answer: `Antwort ${id}`,
  points: [],
  keywords: [],
  source: '',
  approved: true,
  ...patch,
});
const answer = (patch: Partial<LiveAssistState>): LiveAssistState => ({
  run_id: 1,
  visible: true,
  meeting_id: 'm',
  phase: 'done',
  text: '',
  sources: SOURCES,
  verified: null,
  error: null,
  blocked: null,
  first_text_ms: null,
  ...patch,
});
const SHEET_STATE = {
  visible: true,
  meeting_id: 'm',
  entries: [entry('a'), entry('b')],
  matched_id: null,
  blocked: null,
};

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  ipc.callRpc.mockReset();
  ipc.callRpc.mockImplementation(async (cmd: string) =>
    cmd === 'get_live_assist_state'
      ? { answer: answer({ visible: false }), cheat_sheet: { ...SHEET_STATE, visible: false }, language: 'de' }
      : {},
  );
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});
const render = (node: React.ReactNode) => act(async () => root.render(node));
const emit = (event: string, payload: unknown) => act(async () => ipc.handlers.forEach((h) => h({ event, payload })));

describe('parseAnswer', () => {
  const text =
    'FRAGE: Können wir testen?\nANTWORT: Ja, ab Mai. [Q1]\n- Zwei Wochen Pilot [T]\n- Üblich ist das [A]\n- Ohne Beleg\n- Erfunden [Q9]\nRÜCKFRAGE: Wer testet mit?';

  it('separates proven statements from general knowledge', () => {
    const p = parseAnswer(text, SOURCES, true);
    expect(p.question).toBe('Können wir testen?');
    expect(p.answer).toEqual({ text: 'Ja, ab Mai.', origin: 'source', label: 'Jour fixe, 12.11.2026' });
    expect(p.points.map((x) => x.origin)).toEqual(['meeting', 'general', 'general', 'general']);
    expect(p.followUp).toBe('Wer testet mit?');
  });

  it('never shows half a tag while text arrives', () => {
    const p = parseAnswer('FRAGE: x\nANTWORT: Ja. [Q', SOURCES, false);
    expect(p.answer).toEqual({ text: 'Ja.', origin: null, label: '' });
  });

  it('keeps an answer that ignores the format', () => {
    expect(parseAnswer('Einfach Text', [], true).answer?.text).toBe('Einfach Text');
  });
});

it('formats key combinations', () => {
  expect(formatKeyCombo('Alt+Shift+Space', 'de')).toBe('⌥ ⇧ Leertaste');
});

describe('overlays', () => {
  it('render nothing while hidden', async () => {
    await render(<><LiveAnswerOverlay /><CheatSheetOverlay /></>);
    expect(container.innerHTML).toBe('');
  });

  it('show both at the same time and highlight the matching entry', async () => {
    await render(<><LiveAnswerOverlay /><CheatSheetOverlay /></>);
    await emit('live_assist_updated', answer({ text: 'ANTWORT: Live. [T]' }));
    await emit('cheat_sheet_overlay_updated', { ...SHEET_STATE, matched_id: 'b' });
    expect(container.querySelector('#live-answer-card')?.textContent).toContain('Live.');
    const open = container.querySelector('#cheat-sheet-card .matched')!;
    expect(open.textContent).toContain('Antwort b');
    expect(container.textContent).not.toContain('Antwort a');
    const first = container.querySelector<HTMLButtonElement>('.assist-sheet button')!;
    await act(async () => first.click());
    expect(container.textContent).toContain('Antwort a');
  });

  it('marks a checked entry and offers a new answer', async () => {
    await render(<LiveAnswerOverlay />);
    await emit('live_assist_updated', answer({ verified: entry('a') }));
    expect(container.textContent).toContain('Von dir geprüft');
    await act(async () =>
      container.querySelector<HTMLButtonElement>('#live-answer-retry-btn')!.click(),
    );
    expect(ipc.callRpc).toHaveBeenCalledWith('start_live_assist', { force_ai: true });
  });

  it('labels general knowledge', async () => {
    await render(<LiveAnswerOverlay />);
    await emit('live_assist_updated', answer({ text: 'FRAGE: x\nANTWORT: Meist ja. [A]' }));
    expect(container.querySelector('.assist-origin.general')?.textContent).toBe('Allgemeinwissen');
  });
});

describe('CheatSheetTab', () => {
  const sheet: CheatSheet = {
    meeting_id: 'm',
    entries: [entry('a', { approved: false }), entry('b', { answer: '', approved: false })],
    generated_at: null,
  };
  const saved = () =>
    ipc.callRpc.mock.calls
      .filter(([cmd]) => cmd === 'save_cheat_sheet')
      .map(([, args]) => (args as { sheet: CheatSheet }).sheet);

  beforeEach(() => {
    ipc.callRpc.mockImplementation(async (cmd: string) =>
      cmd === 'get_cheat_sheet' ? sheet : cmd === 'get_live_assist_state' ? { cheat_sheet: null } : {},
    );
  });

  it('approves entries with an answer only, and undoes a delete', async () => {
    await render(<CheatSheetTab lang="de" meetingId="m" />);
    const checks = container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]');
    expect(checks[1].disabled).toBe(true);
    expect(container.querySelector('#cheat-sheet-overlay-btn')).toBeNull();
    await act(async () => checks[0].click());
    expect(saved().at(-1)!.entries[0].approved).toBe(true);
    expect(container.querySelector('#cheat-sheet-overlay-btn')).not.toBeNull();

    await act(async () =>
      container.querySelector<HTMLButtonElement>('[aria-label="Löschen: Frage a?"]')!.click(),
    );
    expect(saved().at(-1)!.entries).toHaveLength(1);
    await act(async () =>
      container.querySelector<HTMLButtonElement>('#cheat-sheet-undo-btn')!.click(),
    );
    expect(saved().at(-1)!.entries.map((e) => e.id)).toEqual(['a', 'b']);
  });
});
