import { describe, expect, it } from 'vitest';
import {
  buildCompanySummaries,
  getMeetingsForPerson,
  resolvePersonCompany,
} from './peopleMatching';
import type { Meeting, Person } from '../types';

function makePerson(overrides: Partial<Person>): Person {
  return {
    id: 'p-1',
    full_name: 'Clara Weber',
    email: 'clara.weber@acme.de',
    company: 'Acme GmbH',
    role_notes: 'VP Product',
    voiceprint_samples: 3,
    voiceprint_confidence: 0.91,
    meeting_count: 0,
    open_commitments: [],
    last_seen_at: null,
    ...overrides,
  };
}

function makeMeeting(overrides: Partial<Meeting>): Meeting {
  return {
    id: 'm-1',
    title: 'Q4 Roadmap Sync',
    calendar_event_id: null,
    detected_app: 'Zoom',
    project_tag: 'backtext',
    started_at: '2026-11-28T10:00:00Z',
    ended_at: '2026-11-28T10:45:00Z',
    status: 'completed',
    template_id: 'general',
    prep_brief: null,
    raw_user_notes: '',
    executive_summary: 'Aligned on milestones.',
    enhanced_markdown: '',
    action_items: [],
    participants: [],
    transcript_count: 10,
    screenshare_count: 0,
    ...overrides,
  };
}

describe('peopleMatching', () => {
  it('matches meetings for a person by id, email, or display name sorted newest-first', () => {
    const clara = makePerson({ id: 'p-clara', full_name: 'Clara Weber', email: 'clara@acme.de' });
    const mOlder = makeMeeting({
      id: 'm-old',
      started_at: '2026-11-20T09:00:00Z',
      participants: [
        {
          speaker_label: 'S1',
          display_name: 'Clara Weber',
          person_id: null,
          email: null,
          is_self: false,
          identification_source: 'manual',
          confidence: 1,
          talk_time_ms: 1000,
        },
      ],
    });
    const mNewer = makeMeeting({
      id: 'm-new',
      started_at: '2026-11-29T14:00:00Z',
      participants: [
        {
          speaker_label: 'S2',
          display_name: 'C. Weber',
          person_id: 'p-clara',
          email: null,
          is_self: false,
          identification_source: 'voiceprint',
          confidence: 0.9,
          talk_time_ms: 2000,
        },
      ],
    });
    const mByEmail = makeMeeting({
      id: 'm-email',
      started_at: '2026-11-25T11:00:00Z',
      participants: [
        {
          speaker_label: 'S3',
          display_name: 'Guest',
          person_id: null,
          email: 'CLARA@acme.de',
          is_self: false,
          identification_source: 'calendar_prior',
          confidence: 0.8,
          talk_time_ms: 500,
        },
      ],
    });
    const mOther = makeMeeting({
      id: 'm-other',
      participants: [
        {
          speaker_label: 'S4',
          display_name: 'Someone Else',
          person_id: 'p-other',
          email: 'other@beta.io',
          is_self: false,
          identification_source: 'manual',
          confidence: 1,
          talk_time_ms: 500,
        },
      ],
    });

    const matched = getMeetingsForPerson(clara, [mOlder, mOther, mByEmail, mNewer]);
    expect(matched.map((m) => m.id)).toEqual(['m-new', 'm-email', 'm-old']);
  });

  it('aggregates companies with deduplicated meetings across members and corporate email domain', () => {
    const clara = makePerson({
      id: 'p-clara',
      full_name: 'Clara Weber',
      email: 'clara@acme.de',
      company: 'Acme',
    });
    const tobias = makePerson({
      id: 'p-tobias',
      full_name: 'Tobias Richter',
      email: 'tobias@acme.de',
      company: null, // derived from corporate email domain -> Acme
    });
    const external = makePerson({
      id: 'p-ext',
      full_name: 'Maya Lin',
      email: 'maya@gmail.com',
      company: null, // freemail ignored
    });

    expect(resolvePersonCompany(tobias)).toBe('Acme');
    expect(resolvePersonCompany(external)).toBeNull();

    const mShared = makeMeeting({
      id: 'm-shared',
      started_at: '2026-11-28T15:00:00Z',
      participants: [
        {
          speaker_label: 'S1',
          display_name: 'Clara Weber',
          person_id: 'p-clara',
          email: 'clara@acme.de',
          is_self: false,
          identification_source: 'manual',
          confidence: 1,
          talk_time_ms: 1000,
        },
        {
          speaker_label: 'S2',
          display_name: 'Tobias Richter',
          person_id: 'p-tobias',
          email: 'tobias@acme.de',
          is_self: false,
          identification_source: 'manual',
          confidence: 1,
          talk_time_ms: 1000,
        },
      ],
    });

    const mDomainOnly = makeMeeting({
      id: 'm-domain',
      started_at: '2026-11-29T09:00:00Z',
      participants: [
        {
          speaker_label: 'S3',
          display_name: 'CFO Acme',
          person_id: null,
          email: 'cfo@acme.de',
          is_self: false,
          identification_source: 'calendar_prior',
          confidence: 0.7,
          talk_time_ms: 500,
        },
      ],
    });

    const summaries = buildCompanySummaries([clara, tobias, external], [mShared, mDomainOnly]);
    expect(summaries).toHaveLength(1);
    expect(summaries[0].name).toBe('Acme');
    expect(summaries[0].members.map((m) => m.id)).toEqual(['p-clara', 'p-tobias']);
    expect(summaries[0].meetings.map((m) => m.id)).toEqual(['m-domain', 'm-shared']);
  });
});
