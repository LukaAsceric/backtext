import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  clampUiZoom,
  computeNextUiZoom,
  resolveUiZoomKeyAction,
} from '../lib/uiZoom';
import {
  collectMeetingCompanyDomains,
  resolveMeetingCompanies,
} from '../lib/peopleMatching';
import { CompanyLogoBadge } from '../components/CompanyLogoBadge';
import { MeetingWorkspace } from '../views/MeetingWorkspace';
import { TasksView } from '../views/TasksView';
import type { ContextTask, Meeting, MeetingDetail, Person, UserProfile } from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let mountedRoot: ReturnType<typeof createRoot> | null = null;
let mountedContainer: HTMLDivElement | null = null;

function mount(node: React.ReactNode): HTMLDivElement {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  mountedRoot = root;
  mountedContainer = container;
  return container;
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

afterEach(() => {
  if (mountedRoot) {
    act(() => {
      mountedRoot!.unmount();
    });
    mountedRoot = null;
  }
  if (mountedContainer) {
    mountedContainer.remove();
    mountedContainer = null;
  }
});

const SAMPLE_PROFILE: Pick<UserProfile, 'email' | 'organization'> = {
  email: 'luka@backtext.io',
  organization: 'backtext',
};

const SAMPLE_PERSONS: Person[] = [
  {
    id: 'per_acme',
    full_name: 'Elena Brandt',
    email: 'elena.brandt@acme-corp.de',
    company: 'Acme Corp',
    role_notes: '',
    voiceprint_samples: 3,
    voiceprint_confidence: 0.9,
    meeting_count: 3,
    open_commitments: [],
    last_seen_at: '2026-12-20T10:00:00Z',
  },
  {
    id: 'per_self_colleague',
    full_name: 'Jonas Weber',
    email: 'jonas@backtext.io',
    company: 'backtext',
    role_notes: '',
    voiceprint_samples: 2,
    voiceprint_confidence: 0.8,
    meeting_count: 5,
    open_commitments: [],
    last_seen_at: '2026-12-20T10:00:00Z',
  },
];

const SAMPLE_MEETING: Meeting = {
  id: 'mtg_partner_1',
  title: 'Acme Architektur-Abstimmung',
  calendar_event_id: null,
  detected_app: 'Microsoft Teams',
  project_tag: 'Enterprise',
  started_at: '2026-12-20T10:00:00Z',
  ended_at: '2026-12-20T10:45:00Z',
  status: 'completed',
  template_id: 'general',
  prep_brief: null,
  raw_user_notes: '- API-Vertrag prüfen',
  executive_summary: 'Abstimmung mit Acme Corp',
  enhanced_markdown: '### Zusammenfassung\nArchitektur abgestimmt.',
  action_items: [
    {
      id: 'act_mine',
      owner: 'Luka Asceric',
      task: 'API-Spec an Elena senden',
      due_hint: 'Heute',
      completed: false,
    },
    {
      id: 'act_other',
      owner: 'Elena Brandt',
      task: 'Freigabe im Security-Board einholen',
      due_hint: 'Freitag',
      completed: false,
    },
  ],
  participants: [
    {
      speaker_label: 'SPEAKER_SELF',
      display_name: 'Luka Asceric',
      email: 'luka@backtext.io',
      person_id: null,
      is_self: true,
      identification_source: 'mic_self',
      confidence: 1,
      talk_time_ms: 12000,
    },
    {
      speaker_label: 'SPEAKER_1',
      display_name: 'Elena Brandt',
      email: 'elena.brandt@acme-corp.de',
      person_id: 'per_acme',
      is_self: false,
      identification_source: 'voiceprint',
      confidence: 0.92,
      talk_time_ms: 18000,
    },
    {
      speaker_label: 'SPEAKER_2',
      display_name: 'Jonas Weber',
      email: 'jonas@backtext.io',
      person_id: 'per_self_colleague',
      is_self: false,
      identification_source: 'calendar_prior',
      confidence: 0.85,
      talk_time_ms: 9000,
    },
  ],
  transcript_count: 2,
  screenshare_count: 0,
};

const TINY_PNG_DATA_URL =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=';

describe('UI Zoom helpers (Cmd/Ctrl + +, -, 0)', () => {
  it('resolves DE and US keyboard zoom shortcuts and clamps cleanly to 0.75..1.50', () => {
    expect(
      resolveUiZoomKeyAction({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        key: '+',
        code: 'BracketRight',
      }),
    ).toBe('in');
    expect(
      resolveUiZoomKeyAction({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        key: '=',
        code: 'Equal',
      }),
    ).toBe('in');
    expect(
      resolveUiZoomKeyAction({
        metaKey: false,
        ctrlKey: true,
        altKey: false,
        shiftKey: false,
        key: '-',
        code: 'Slash',
      }),
    ).toBe('out');
    expect(
      resolveUiZoomKeyAction({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        key: '0',
        code: 'Digit0',
      }),
    ).toBe('reset');
    expect(
      resolveUiZoomKeyAction({
        metaKey: true,
        ctrlKey: false,
        altKey: true,
        shiftKey: false,
        key: '+',
        code: 'Equal',
      }),
    ).toBeNull();

    expect(computeNextUiZoom(1.0, 'in')).toBe(1.1);
    expect(computeNextUiZoom(1.45, 'in')).toBe(1.5);
    expect(computeNextUiZoom(0.8, 'out')).toBe(0.75);
    expect(computeNextUiZoom(1.3, 'reset')).toBe(1);
    expect(clampUiZoom(NaN)).toBe(1);
  });
});

describe('Meeting Partner Company Badges & Real Favicons', () => {
  it('resolves external partner companies while excluding the user own domain/org', () => {
    const companies = resolveMeetingCompanies(SAMPLE_MEETING, SAMPLE_PERSONS, SAMPLE_PROFILE);
    expect(companies).toHaveLength(1);
    expect(companies[0]).toEqual({
      key: 'acme corp',
      name: 'Acme Corp',
      domain: 'acme-corp.de',
    });
    expect(collectMeetingCompanyDomains([SAMPLE_MEETING], SAMPLE_PERSONS, SAMPLE_PROFILE)).toEqual([
      'acme-corp.de',
    ]);
  });

  it('renders cached raster favicon when available and falls back safely to monogram for missing or SVG URLs', () => {
    const container = mount(
      <div>
        <CompanyLogoBadge
          company={{ key: 'acme corp', name: 'Acme Corp', domain: 'acme-corp.de' }}
          iconDataUrl={TINY_PNG_DATA_URL}
          showName
        />
        <CompanyLogoBadge
          company={{ key: 'beta gmbh', name: 'Beta GmbH', domain: 'beta.de' }}
          iconDataUrl="data:image/svg+xml;base64,PHN2Zy8+"
          showName
        />
      </div>,
    );

    const imgs = container.querySelectorAll('img.company-logo-img');
    expect(imgs).toHaveLength(1);
    expect(imgs[0].getAttribute('src')).toBe(TINY_PNG_DATA_URL);
    const monograms = container.querySelectorAll('.company-logo-frame.is-monogram');
    expect(monograms).toHaveLength(1);
    expect(monograms[0].textContent).toBe('BG');
  });
});

describe('MeetingWorkspace Summary Generating Skeleton, Stop Control & Company Logo', () => {
  it('shows partner company logo in list, skeleton loader + topbar indicator during generation, and calls onCancelMeetingAi', () => {
    const onCancelMeetingAi = vi.fn();
    const detail: MeetingDetail = {
      meeting: SAMPLE_MEETING,
      transcript: [],
      screenshares: [],
      chat_messages: [],
      note_revisions: [],
      speaker_merges: [],
    };

    const container = mount(
      <MeetingWorkspace
        lang="de"
        platform="macos"
        contentWidth="standard"
        meetings={[SAMPLE_MEETING]}
        templates={[]}
        defaultTemplateId="general"
        folders={[]}
        persons={SAMPLE_PERSONS}
        userProfile={SAMPLE_PROFILE}
        faviconMap={{ 'acme-corp.de': TINY_PNG_DATA_URL }}
        selectedDetail={detail}
        recordingLevel={null}
        switchToEnhancedNonce={1}
        busy={true}
        enhancingMeetingId={SAMPLE_MEETING.id}
        onCancelMeetingAi={onCancelMeetingAi}
        navCollapsed={false}
        onSetNavCollapsed={vi.fn()}
        onSelectMeeting={async () => {}}
        onStartAdhocMeeting={async () => {}}
        onStartScheduledMeeting={async () => {}}
        onDeleteMeeting={async () => {}}
        onRenameMeeting={async () => {}}
        onSimulateLiveStep={async () => {}}
        onStopMeeting={async () => {}}
        onSaveUserNotes={async () => {}}
        onSaveEnhancedNotes={async () => {}}
        onRestoreNoteRevision={async () => {}}
        onEnhanceMeeting={async () => {}}
        onSetMeetingTemplate={async () => {}}
        onSaveTemplate={async () => {}}
        onDeleteTemplate={async () => {}}
        onResetTemplate={async () => {}}
        onSetDefaultTemplate={async () => {}}
        onOpenTemplateManager={vi.fn()}
        onSaveFolder={async () => {}}
        onDeleteFolder={async () => {}}
        onSetMeetingFolders={async () => {}}
        onAddMeetingsToFolder={async () => {}}
        onAddSeriesAutoFolder={async () => {}}
        onStartScopedChat={vi.fn()}
        onToggleActionItem={async () => {}}
        onAssignSpeaker={async () => {}}
        onMergeSpeakers={async () => {}}
        onAddParticipant={async () => {}}
        onRemoveParticipant={async () => {}}
        onOpenSettings={vi.fn()}
      />,
    );

    // In jsdom default width (1024px <= 1060px), open the meeting list drawer if collapsed
    if (!container.querySelector('.meeting-list-card')) {
      act(() => {
        container.querySelector<HTMLButtonElement>('#toggle-meeting-list-btn')?.click();
      });
    }

    // Partner company logo & name rendered in the meeting list card
    expect(container.querySelector('.meeting-list-companies')?.textContent).toContain('Acme Corp');
    expect(
      container.querySelector('.meeting-list-companies img.company-logo-img')?.getAttribute('src'),
    ).toBe(TINY_PNG_DATA_URL);

    // Secondary topbar indicator + Stop button + editorial skeleton inside Enhanced tab
    expect(container.querySelector('#meeting-enhancing-indicator')).not.toBeNull();
    expect(container.querySelector('#meeting-summary-skeleton')).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('#stop-meeting-ai-btn')?.click();
    });
    expect(onCancelMeetingAi).toHaveBeenCalledWith(SAMPLE_MEETING.id);
  });
});

describe('TasksView Hover Delete, Context Screenshot Lightbox & Mir zugewiesen Filter', () => {
  it('filters by Mir zugewiesen, deletes both meeting and context tasks via hover recycle-bin, and opens context screenshot lightbox', async () => {
    const onDeleteMeetingActionItem = vi.fn().mockResolvedValue(undefined);
    const onDeleteContextTask = vi.fn().mockResolvedValue(undefined);
    const onLoadContextTaskScreenshot = vi.fn().mockResolvedValue(TINY_PNG_DATA_URL);

    const ctxWithShot: ContextTask = {
      id: 'ct_shot_1',
      task: 'Jira-Ticket BACK-99 freigeben',
      owner: 'Ich',
      requester: 'Elena Brandt',
      due_hint: 'Heute',
      project_tag: 'Enterprise',
      status: 'accepted',
      confidence: 0.94,
      direction: 'direct_request_to_me',
      extraction_mode: 'hybrid_llm',
      rationale: 'Direkte Bitte im Browser',
      evidence_quote: 'Bitte gib BACK-99 heute frei.',
      source_kind: 'issue',
      source_app: 'Safari',
      source_window_title: 'BACK-99 — Jira',
      source_url: 'https://jira.example.com/browse/BACK-99',
      source_snapshot_id: 'snap_99',
      source_episode_id: null,
      fingerprint_hash: 'fp_99',
      notified_at: null,
      has_screenshot: true,
      created_at: '2026-12-20T11:00:00Z',
      updated_at: '2026-12-20T11:00:00Z',
      expires_at: null,
    };

    const container = mount(
      <TasksView
        lang="de"
        currentUserName="Luka Asceric"
        currentUserEmail="luka@backtext.io"
        meetings={[SAMPLE_MEETING]}
        contextTasks={[ctxWithShot]}
        onToggleMeetingActionItem={async () => {}}
        onDeleteMeetingActionItem={onDeleteMeetingActionItem}
        onUpdateContextTaskStatus={async () => {}}
        onDeleteContextTask={onDeleteContextTask}
        onLoadContextTaskScreenshot={onLoadContextTaskScreenshot}
        onLoadDismissedContextTasks={async () => []}
        onScanContextTasks={async () => ({ created: 0, completed: 0 })}
        onOpenMeeting={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    await flushMicrotasks();

    // Initially all 3 open tasks are shown (including Elena Brandt's task)
    expect(container.querySelectorAll('.tasks-row')).toHaveLength(3);
    expect(container.textContent).toContain('Freigabe im Security-Board einholen');

    // Context task is newest & auto-selected -> screenshot loads & Lightbox opens/closes on Escape
    expect(onLoadContextTaskScreenshot).toHaveBeenCalledWith('ct_shot_1');
    const thumbBtn = container.querySelector<HTMLButtonElement>('#task-detail-screenshot-btn');
    expect(thumbBtn).not.toBeNull();
    act(() => {
      thumbBtn?.click();
    });
    expect(container.querySelector('#task-screenshot-lightbox')).not.toBeNull();
    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    expect(container.querySelector('#task-screenshot-lightbox')).toBeNull();

    // Toggle "Mir zugewiesen" -> Elena Brandt's meeting task disappears, Luka's + Context remain
    act(() => {
      container.querySelector<HTMLButtonElement>('#tasks-filter-assigned-me')?.click();
    });
    expect(container.querySelectorAll('.tasks-row')).toHaveLength(2);
    expect(container.textContent).not.toContain('Freigabe im Security-Board einholen');
    expect(container.textContent).toContain('API-Spec an Elena senden');
    expect(container.textContent).toContain('Jira-Ticket BACK-99 freigeben');

    // Direct hover recycle-bin delete works for BOTH meeting action items AND context tasks
    const deleteMeetingBtn = container.querySelector<HTMLButtonElement>(
      '[data-delete-task-key="mtg:mtg_partner_1:act_mine"]',
    );
    const deleteContextBtn = container.querySelector<HTMLButtonElement>(
      '[data-delete-task-key="ctx:ct_shot_1"]',
    );
    expect(deleteMeetingBtn).not.toBeNull();
    expect(deleteContextBtn).not.toBeNull();

    await act(async () => {
      deleteMeetingBtn?.click();
    });
    expect(onDeleteMeetingActionItem).toHaveBeenCalledWith('mtg_partner_1', 'act_mine');

    await act(async () => {
      deleteContextBtn?.click();
    });
    expect(onDeleteContextTask).toHaveBeenCalledWith('ct_shot_1');
  });
});
