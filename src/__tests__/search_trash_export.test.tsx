import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Meeting, MeetingDetail, Person, TextSearchHit, TrashItem } from '../types';

const { callRpc, saveMarkdownFile, printWindow } = vi.hoisted(() => ({
  callRpc: vi.fn(),
  saveMarkdownFile: vi.fn(),
  printWindow: vi.fn(),
}));
vi.mock('../lib/ipc', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/ipc')>()),
  callRpc,
  saveMarkdownFile,
  printWindow,
}));

import { CompanyLogosCard, RetentionCard, TrashCard } from '../components/DataSettingsCards';
import { buildSearchRows, GlobalSearch } from '../components/GlobalSearch';
import { MeetingExportMenu } from '../components/MeetingExportMenu';
import { TrashUndoToast } from '../components/TrashUndoToast';
import { resolveAppShortcut } from '../lib/appShortcuts';
import { buildNotesExport, buildTranscriptExport, markdownToHtml } from '../lib/meetingExport';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
Element.prototype.scrollIntoView = () => {};

const meeting = {
  id: 'm1',
  title: 'Budgetrunde',
  started_at: '2027-01-01T10:00:00Z',
  participants: [{ display_name: 'Anna' }, { display_name: 'Ben' }],
  enhanced_markdown: '## Ergebnis\n\n- Budget **steht** [02:10]\n- Offen [Notiz]',
  executive_summary: '',
  raw_user_notes: '',
  action_items: [{ id: 'a', owner: 'Ben', task: 'Angebot senden', due_hint: 'Freitag', completed: false }],
} as unknown as Meeting;
const detail = {
  meeting,
  transcript: [
    { id: 's1', speaker_name: 'Anna', text: 'Hallo.', start_ms: 0 },
    { id: 's2', speaker_name: 'Anna', text: 'Los gehts.', start_ms: 2000 },
    { id: 's3', speaker_name: 'Ben', text: 'Gut.', start_ms: 65_000 },
  ],
} as unknown as MeetingDetail;
const persons = [{ id: 'p1', full_name: 'Jörg Budde', email: null, company: 'Acme' }] as unknown as Person[];
const hit = (over: Partial<TextSearchHit>): TextSearchHit => ({
  doc_id: 'transcript:s3',
  source_kind: 'transcript',
  title: 'Anna',
  excerpt: 'das \u0002Budget\u0003 steht',
  timestamp: '2027-01-01T10:00:00Z',
  metadata: { meeting_id: 'm1' },
  ...over,
});
const trashed: TrashItem = {
  id: 't1',
  kind: 'meeting',
  item_id: 'm1',
  title: 'Budgetrunde',
  deleted_at: new Date().toISOString(),
  expires_at: new Date(Date.now() + 30 * 86_400_000 - 1000).toISOString(),
};

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  callRpc.mockReset();
  saveMarkdownFile.mockReset();
  printWindow.mockReset();
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});
const render = (node: React.ReactNode) => act(async () => root.render(node));
const click = (selector: string) =>
  act(async () => container.querySelector<HTMLElement>(selector)!.click());

describe('meeting export', () => {
  it('drops app-only markers and adds tasks the notes do not list', () => {
    const { markdown } = buildNotesExport(detail, 'de');
    expect(markdown).toContain('# Budgetrunde');
    expect(markdown).toContain('Anna, Ben');
    expect(markdownToHtml(markdown)).not.toContain('<ol>');
    expect(markdown).not.toMatch(/\[02:10\]|\[Notiz\]/);
    expect(markdown).toContain('- [ ] **Ben:** Angebot senden (Freitag)');

    const listed = structuredClone(detail);
    listed.meeting.enhanced_markdown = '## Action Items\n- Angebot';
    expect(buildNotesExport(listed, 'de').markdown).not.toContain('## Aufgaben');
  });

  it('joins consecutive segments of one speaker', () => {
    const { markdown } = buildTranscriptExport(detail, 'de');
    expect(markdown).toContain('Hallo. Los gehts.');
    expect(markdown.match(/\*\*Anna\*\*/g)).toHaveLength(1);
  });

  it('renders structure and never lets markup through', () => {
    const html = markdownToHtml('# T\n- a\n  - b\n- [x] c\n\n<img src=x onerror=1> **f**');
    const box = document.createElement('div');
    box.innerHTML = html;
    expect(box.querySelectorAll('ul')).toHaveLength(2);
    expect(box.querySelector('ul ul li')!.textContent!.trim()).toBe('b');
    expect(box.textContent).toContain('☑ c');
    expect(box.querySelector('img')).toBeNull();
    expect(box.querySelector('strong')!.textContent).toBe('f');
    expect(markdownToHtml('![x](javascript:alert(1))')).not.toContain('<img');
  });

  it('saves, reports cancel silently and prints', async () => {
    const menu = (
      <MeetingExportMenu lang="de" buildDocument={() => ({ title: 'T', markdown: '# Druck' })} />
    );
    await render(menu);
    saveMarkdownFile.mockResolvedValueOnce(false);
    await click('#meeting-export-btn');
    await click('#meeting-export-markdown');
    expect(container.textContent).toBe('Exportieren');

    saveMarkdownFile.mockRejectedValueOnce(new Error('Kein Platz'));
    await click('#meeting-export-btn');
    await click('#meeting-export-markdown');
    expect(container.querySelector('[role="alert"]')!.textContent).toContain('Kein Platz');

    await click('#meeting-export-btn');
    await click('#meeting-export-pdf');
    expect(printWindow).toHaveBeenCalledTimes(1);
    expect(document.querySelector('#print-root h1')!.textContent).toBe('Druck');
  });
});

describe('app-wide search', () => {
  it('opens with ⇧⌘F', () => {
    const e = new KeyboardEvent('keydown', { key: 'F', code: 'KeyF', metaKey: true, shiftKey: true });
    expect(resolveAppShortcut(e, false)).toEqual({ type: 'search-all' });
  });

  it('merges contacts, titles and text hits and caps rows per meeting', () => {
    const many = Array.from({ length: 6 }, (_, i) => hit({ doc_id: `transcript:x${i}` }));
    const rows = buildSearchRows('bud', many, [meeting], persons, 'de');
    expect(rows.map((r) => r.key)).toEqual([
      'person:p1',
      'title:m1',
      'transcript:x0',
      'transcript:x1',
    ]);
    expect(buildSearchRows('jorg', [], [], persons, 'de')).toHaveLength(1);
    // A hit of a meeting the app no longer knows leads nowhere
    expect(buildSearchRows('zzz', [hit({ metadata: { meeting_id: 'gone' } })], [meeting], [], 'de')).toEqual([]);
  });

  it('highlights the match and opens the transcript position', async () => {
    vi.useFakeTimers();
    callRpc.mockResolvedValue([hit({})]);
    const onSelect = vi.fn();
    await render(
      <GlobalSearch lang="de" meetings={[meeting]} persons={[]} onClose={() => {}} onSelect={onSelect} />,
    );
    const input = container.querySelector('input')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, 'steht');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(container.textContent).not.toContain('Nichts gefunden');
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(container.querySelector('mark')!.textContent).toBe('Budget');
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    });
    expect(onSelect).toHaveBeenCalledWith({ kind: 'meeting', meetingId: 'm1', segmentId: 's3' });
  });
});

describe('trash', () => {
  it('offers undo for a while and waits under the pointer', async () => {
    vi.useFakeTimers();
    const onUndo = vi.fn();
    const onDismiss = vi.fn();
    await render(<TrashUndoToast lang="de" item={trashed} onUndo={onUndo} onDismiss={onDismiss} />);
    await click('#trash-undo-btn');
    expect(onUndo).toHaveBeenCalledWith(trashed);
    const toast = container.querySelector('#trash-undo-toast')!;
    await act(async () => {
      toast.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
    });
    await act(async () => {
      vi.advanceTimersByTime(20_000);
    });
    expect(onDismiss).not.toHaveBeenCalled();
    await act(async () => {
      toast.dispatchEvent(new MouseEvent('mouseout', { bubbles: true }));
    });
    await act(async () => {
      vi.advanceTimersByTime(8000);
    });
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('restores an item and empties only after confirmation', async () => {
    callRpc.mockImplementation(async (cmd: string) =>
      cmd === 'list_trash'
        ? [trashed, { ...trashed, id: 't2', title: 'Zweites' }]
        : cmd === 'restore_trash_item'
          ? { restored: true, meetings: [meeting], persons, trash: [{ ...trashed, id: 't2', title: 'Zweites' }] }
          : [],
    );
    const onRestored = vi.fn();
    await render(<TrashCard lang="de" onRestored={onRestored} />);
    expect(container.textContent).toContain('noch 30 Tage');
    await click('.trash-restore-btn');
    expect(onRestored).toHaveBeenCalledWith({ meetings: [meeting], persons });
    expect(container.querySelectorAll('.trash-row')).toHaveLength(1);

    await click('#empty-trash-btn');
    expect(callRpc).not.toHaveBeenCalledWith('empty_trash');
    await click('#empty-trash-confirm-btn');
    expect(callRpc).toHaveBeenCalledWith('empty_trash');
    expect(container.textContent).toContain('Leer.');
  });
});

describe('privacy settings', () => {
  it('saves the retention period and keeps an unusual stored value', async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const profile = { retention_days: 45 } as React.ComponentProps<typeof RetentionCard>['profile'];
    await render(<RetentionCard lang="de" profile={profile} onSaveProfile={save} />);
    const select = container.querySelector('select')!;
    expect(select.value).toBe('45');
    await act(async () => {
      select.value = '0';
      select.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(save).toHaveBeenCalledWith({ retention_days: 0 });
  });

  it('switches company logos off', async () => {
    callRpc.mockImplementation(async (cmd: string) => ({ enabled: cmd === 'get_company_logos_enabled' }));
    const onChanged = vi.fn();
    await render(<CompanyLogosCard lang="de" onChanged={onChanged} />);
    expect(container.querySelector('input')!.checked).toBe(true);
    await click('#company-logos-toggle');
    expect(callRpc).toHaveBeenCalledWith('set_company_logos_enabled', { enabled: false });
    expect(container.querySelector('input')!.checked).toBe(false);
    expect(onChanged).toHaveBeenCalled();
  });
});
