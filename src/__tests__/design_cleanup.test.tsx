import { act, type ComponentProps } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { readFileSync, readdirSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { MeetingWorkspace } from '../views/MeetingWorkspace';
import type { Meeting } from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type Props = ComponentProps<typeof MeetingWorkspace>;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

function renderMeeting(overrides: Partial<Meeting>, callbacks: Partial<Props> = {}) {
  const meeting: Meeting = {
    id: 'm1',
    title: 'Ein langer Meeting-Titel',
    calendar_event_id: null,
    detected_app: 'Google Meet',
    project_tag: null,
    started_at: '2026-12-29T09:00:00Z',
    ended_at: '2026-12-29T09:30:00Z',
    status: 'completed',
    template_id: 'general',
    prep_brief: null,
    raw_user_notes: '- Stichpunkt',
    executive_summary: '',
    enhanced_markdown: '### Ergebnis\nAbgestimmt.',
    action_items: [],
    participants: [],
    transcript_count: 1,
    screenshare_count: 0,
    ...overrides,
  };
  const noop = async () => {};
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  act(() =>
    root!.render(
      <MeetingWorkspace
        lang="de"
        platform="macos"
        contentWidth="standard"
        meetings={[meeting]}
        templates={[]}
        defaultTemplateId="general"
        folders={[]}
        persons={[]}
        selectedDetail={{
          meeting,
          transcript: [],
          screenshares: [],
          chat_messages: [],
          note_revisions: [],
          speaker_merges: [],
        }}
        recordingLevel={null}
        busy={false}
        navCollapsed={false}
        onSetNavCollapsed={noop}
        onSelectMeeting={noop}
        onStartAdhocMeeting={noop}
        onStartScheduledMeeting={noop}
        onDeleteMeeting={noop}
        onRenameMeeting={noop}
        onSimulateLiveStep={noop}
        onStopMeeting={noop}
        onSaveUserNotes={noop}
        onSaveEnhancedNotes={noop}
        onRestoreNoteRevision={noop}
        onEnhanceMeeting={noop}
        onSetMeetingTemplate={noop}
        onSaveTemplate={noop}
        onDeleteTemplate={noop}
        onResetTemplate={noop}
        onSetDefaultTemplate={noop}
        onOpenTemplateManager={noop}
        onSaveFolder={noop}
        onDeleteFolder={noop}
        onSetMeetingFolders={noop}
        onAddMeetingsToFolder={noop}
        onAddSeriesAutoFolder={noop}
        onStartScopedChat={noop}
        onToggleActionItem={noop}
        onAssignSpeaker={noop}
        onMergeSpeakers={noop}
        onAddParticipant={noop}
        onRemoveParticipant={noop}
        onOpenSettings={noop}
        {...callbacks}
      />,
    ),
  );
}

const get = (selector: string) => container!.querySelector<HTMLElement>(selector);
const click = (selector: string) => act(async () => get(selector)!.click());

describe('Meeting-Kopfleiste', () => {
  it('zeigt „Aufnahme starten“ nur vor der ersten Aufnahme als Knopf', () => {
    renderMeeting({ status: 'scheduled', transcript_count: 0, enhanced_markdown: '' });
    expect(get('.granola-topbar #start-or-resume-recording-btn')?.textContent).toContain(
      'Aufnahme starten',
    );
  });

  it('hebt nach der Aufnahme „Mit KI verdichten“ hervor, solange KI-Notizen fehlen', () => {
    renderMeeting({ enhanced_markdown: '' });
    expect(get('#reenhance-meeting-btn')?.className).toContain('btn-primary');
    expect(get('#start-or-resume-recording-btn')).toBeNull();
  });

  it('verschiebt Fortsetzen nach fertigen Notizen ins Menü und führt es dort aus', async () => {
    const onStartScheduledMeeting = vi.fn(async () => {});
    renderMeeting({}, { onStartScheduledMeeting });
    expect(get('#start-or-resume-recording-btn')).toBeNull();
    expect(get('#reenhance-meeting-btn')).toBeNull();

    await click('#meeting-more-btn');
    expect(get('#meeting-more-menu')?.textContent).toContain('Aufnahme fortsetzen');
    expect(get('#meeting-more-menu')?.textContent).toContain('KI-Notizen neu erstellen');

    await click('#start-or-resume-recording-btn');
    expect(onStartScheduledMeeting).toHaveBeenCalledWith('m1');
    expect(get('#meeting-more-menu')).toBeNull();
  });

  it('öffnet die eigenen Notizen auch aus einem anderen Tab', async () => {
    renderMeeting({});
    await click('#meeting-tab-transcript');
    await click('#meeting-more-btn');
    await click('#toggle-raw-compare-btn');
    expect(get('.raw-notes-compare-box')).not.toBeNull();
  });

  it('bricht lange Titel um und speichert mit Enter ohne Zeilenumbruch', () => {
    const onRenameMeeting = vi.fn(async () => {});
    renderMeeting({}, { onRenameMeeting });
    const title = get('#meeting-title-input') as HTMLTextAreaElement;
    expect(title.tagName).toBe('TEXTAREA');
    act(() => {
      title.focus();
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(
        title,
        'Neuer\nTitel',
      );
      title.dispatchEvent(new Event('input', { bubbles: true }));
    });
    act(() => {
      title.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
      );
    });
    expect(onRenameMeeting).toHaveBeenCalledWith('m1', 'Neuer Titel');
  });
});

const stylesDir = resolve(__dirname, '../styles');

function luminance(hsl: string): number {
  const [h, s, l] = hsl.match(/[\d.]+/g)!.map(Number);
  const a = (s / 100) * Math.min(l / 100, 1 - l / 100);
  const channel = (n: number) => {
    const k = (n + h / 30) % 12;
    const c = l / 100 - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(0) + 0.7152 * channel(8) + 0.0722 * channel(4);
}

describe('Lesbarkeit', () => {
  const [light, dark] = readFileSync(resolve(stylesDir, 'tokens.css'), 'utf8').split(
    "[data-theme='dark']",
  );

  it.each([
    ['hell', light],
    ['dunkel', dark],
  ])('Textfarben erreichen mindestens 4,5:1 (%s)', (_name, css) => {
    const token = (name: string) => luminance(css.match(new RegExp(`--${name}: (hsl\\([^)]+\\))`))![1]);
    for (const text of [
      'text-secondary',
      'text-tertiary',
      'accent-sage-text',
      'accent-terracotta-text',
      'accent-ochre-text',
    ]) {
      for (const bg of ['bg-canvas', 'bg-sidebar', 'bg-surface', 'bg-surface-subtle', 'bg-surface-hover']) {
        const [hi, lo] = [token(text), token(bg)].sort((a, b) => b - a);
        expect((hi + 0.05) / (lo + 0.05), `${text} auf ${bg}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it('kein Text ist kleiner als 11,5 px (ausser im Radial-HUD)', () => {
    for (const { name } of readdirSync(stylesDir, { withFileTypes: true })) {
      const css = readFileSync(resolve(stylesDir, name), 'utf8');
      for (const [, selector, body] of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
        if (selector.includes('dictation-radial')) continue;
        for (const [, size] of body.matchAll(/font-size: ([\d.]+)px/g)) {
          expect(Number(size), `${name}: ${selector.trim()}`).toBeGreaterThanOrEqual(11.5);
        }
      }
    }
  });
});
