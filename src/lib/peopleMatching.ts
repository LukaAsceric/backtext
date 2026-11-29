import { parseContactFromEmail } from './emailParser';
import type { Meeting, Person } from '../types';

export interface CompanySummary {
  key: string;
  name: string;
  members: Person[];
  meetings: Meeting[];
  openCommitments: Array<{ personName: string; text: string }>;
  lastMeetingAt: string | null;
}

function norm(value: string | null | undefined): string {
  return (value ?? '').trim().toLowerCase();
}

function extractCorporateDomain(email: string | null | undefined): string | null {
  const cleaned = norm(email);
  const at = cleaned.indexOf('@');
  if (at < 0) return null;
  const domain = cleaned.slice(at + 1);
  if (!domain || !domain.includes('.')) return null;
  // Reuse parseContactFromEmail's freemail filter: if it derives a company, it's a corporate domain
  const derived = parseContactFromEmail(cleaned);
  return derived.company ? domain : null;
}

/**
 * Resolves a person's company name either from their explicit `company` field
 * or cleanly derived from their corporate email domain.
 */
export function resolvePersonCompany(person: Person): string | null {
  const explicit = (person.company ?? '').trim();
  if (explicit) return explicit;
  if (person.email) {
    const derived = parseContactFromEmail(person.email).company;
    if (derived) return derived;
  }
  return null;
}

/**
 * Returns all meetings involving the given person (matched by person_id, email, or display name),
 * sorted chronologically newest-first.
 */
export function getMeetingsForPerson(person: Person, meetings: Meeting[]): Meeting[] {
  const targetId = person.id;
  const targetEmail = norm(person.email);
  const targetName = norm(person.full_name);

  return meetings
    .filter((meeting) =>
      meeting.participants.some((pt) => {
        if (pt.person_id && pt.person_id === targetId) return true;
        if (targetEmail && norm(pt.email) === targetEmail) return true;
        if (targetName && norm(pt.display_name) === targetName) return true;
        return false;
      }),
    )
    .sort((a, b) => b.started_at.localeCompare(a.started_at));
}

/**
 * Aggregates contacts into unique companies with their members, deduplicated meetings,
 * and open commitments.
 */
export function buildCompanySummaries(
  persons: Person[],
  meetings: Meeting[],
): CompanySummary[] {
  const buckets = new Map<
    string,
    {
      name: string;
      members: Person[];
      domains: Set<string>;
      meetingMap: Map<string, Meeting>;
      openCommitments: Array<{ personName: string; text: string }>;
    }
  >();

  for (const person of persons) {
    const companyName = resolvePersonCompany(person);
    if (!companyName) continue;
    const key = companyName.toLowerCase();
    let bucket = buckets.get(key);
    if (!bucket) {
      bucket = {
        name: companyName,
        members: [],
        domains: new Set<string>(),
        meetingMap: new Map<string, Meeting>(),
        openCommitments: [],
      };
      buckets.set(key, bucket);
    }
    bucket.members.push(person);
    const dom = extractCorporateDomain(person.email);
    if (dom) bucket.domains.add(dom);
    for (const commitment of person.open_commitments ?? []) {
      bucket.openCommitments.push({ personName: person.full_name, text: commitment });
    }
    for (const m of getMeetingsForPerson(person, meetings)) {
      bucket.meetingMap.set(m.id, m);
    }
  }

  // Also include meetings where any participant shares a corporate email domain with the company
  for (const bucket of buckets.values()) {
    if (bucket.domains.size === 0) continue;
    for (const meeting of meetings) {
      if (bucket.meetingMap.has(meeting.id)) continue;
      const matchesDomain = meeting.participants.some((pt) => {
        const dom = extractCorporateDomain(pt.email);
        return Boolean(dom && bucket.domains.has(dom));
      });
      if (matchesDomain) {
        bucket.meetingMap.set(meeting.id, meeting);
      }
    }
  }

  return Array.from(buckets.entries())
    .map(([key, bucket]) => {
      const sortedMeetings = Array.from(bucket.meetingMap.values()).sort((a, b) =>
        b.started_at.localeCompare(a.started_at),
      );
      const sortedMembers = [...bucket.members].sort((a, b) =>
        a.full_name.localeCompare(b.full_name),
      );
      return {
        key,
        name: bucket.name,
        members: sortedMembers,
        meetings: sortedMeetings,
        openCommitments: bucket.openCommitments,
        lastMeetingAt: sortedMeetings[0]?.started_at ?? null,
      };
    })
    .sort((a, b) => {
      if (b.meetings.length !== a.meetings.length) return b.meetings.length - a.meetings.length;
      if (b.members.length !== a.members.length) return b.members.length - a.members.length;
      return a.name.localeCompare(b.name);
    });
}
