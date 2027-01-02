import React, { useEffect, useMemo, useState } from 'react';
import {
  ArrowUpRight,
  AudioWaveform,
  Building2,
  Calendar,
  CheckCircle2,
  Mail,
  MessageSquare,
  Pencil,
  RotateCcw,
  Search,
  Trash2,
  UserPlus,
  Users,
  X,
} from 'lucide-react';
import { parseContactFromEmail } from '../lib/emailParser';
import {
  buildCompanySummaries,
  getMeetingsForPerson,
  resolvePersonCompany,
} from '../lib/peopleMatching';
import type { ContextEpisode, Language, Meeting, Person } from '../types';

export interface PersonUpsertInput {
  id?: string;
  fullName: string;
  email?: string;
  company?: string;
  roleNotes?: string;
}

export type ActiveContactSelection =
  | { kind: 'person'; person: Person }
  | { kind: 'company'; name: string; meetingIds: string[] }
  | null;

interface PeopleAndProjectsViewProps {
  lang: Language;
  persons: Person[];
  /** Contact to show first, e.g. one picked in the app-wide search. */
  initialPersonId?: string;
  projects?: string[];
  meetings: Meeting[];
  episodes?: ContextEpisode[];
  onUpsertPerson: (input: PersonUpsertInput) => Promise<void>;
  onDeletePerson: (personId: string) => Promise<void>;
  onResetPersonVoiceprint?: (personId: string) => Promise<void>;
  onChatWithPerson: (person: Person) => void;
  onChatWithCompany: (companyName: string, meetingIds: string[]) => void;
  onOpenMeeting: (meetingId: string) => void;
  onActiveContextChange?: (ctx: ActiveContactSelection) => void;
}

type SelectionState =
  | { kind: 'person'; id: string }
  | { kind: 'company'; key: string }
  | null;

function initialsOf(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  if (parts.length === 0) return '?';
  if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
  return `${parts[0][0]}${parts[parts.length - 1][0]}`.toUpperCase();
}

function formatMeetingDate(iso: string, lang: Language): string {
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  return dt.toLocaleString(lang === 'de' ? 'de-DE' : 'en-US', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function meetingStatusBadge(status: Meeting['status'], lang: Language): { label: string; cls: string } {
  switch (status) {
    case 'live':
      return { label: lang === 'de' ? 'Live' : 'Live', cls: 'pill-terracotta' };
    case 'scheduled':
      return { label: lang === 'de' ? 'Geplant' : 'Scheduled', cls: 'pill-ochre' };
    case 'candidate':
      return { label: lang === 'de' ? 'Erkannt' : 'Detected', cls: 'pill-ochre' };
    default:
      return { label: lang === 'de' ? 'Abgeschlossen' : 'Completed', cls: 'pill-sage' };
  }
}

function personMatchesQuery(p: Person, q: string): boolean {
  const comp = resolvePersonCompany(p) ?? '';
  return (
    p.full_name.toLowerCase().includes(q) ||
    (p.email ?? '').toLowerCase().includes(q) ||
    comp.toLowerCase().includes(q) ||
    (p.role_notes ?? '').toLowerCase().includes(q)
  );
}

export const PeopleAndProjectsView: React.FC<PeopleAndProjectsViewProps> = ({
  lang,
  persons,
  meetings,
  initialPersonId,
  onUpsertPerson,
  onDeletePerson,
  onResetPersonVoiceprint,
  onChatWithPerson,
  onChatWithCompany,
  onOpenMeeting,
  onActiveContextChange,
}) => {
  const [searchQuery, setSearchQuery] = useState('');
  const [selection, setSelection] = useState<SelectionState>(() => {
    const first = persons.find((p) => p.id === initialPersonId) ?? persons[0];
    return first ? { kind: 'person', id: first.id } : null;
  });

  const [formOpen, setFormOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | undefined>(undefined);
  const [fullName, setFullName] = useState('');
  const [email, setEmail] = useState('');
  const [company, setCompany] = useState('');
  const [roleNotes, setRoleNotes] = useState('');
  const [nameTouched, setNameTouched] = useState(false);
  const [companyTouched, setCompanyTouched] = useState(false);
  const [derivedHint, setDerivedHint] = useState(false);
  const [saving, setSaving] = useState(false);
  const [resettingVpId, setResettingVpId] = useState<string | null>(null);
  const [vpResetBannerFor, setVpResetBannerFor] = useState<string | null>(null);

  const personMeetingsMap = useMemo(() => {
    const map = new Map<string, Meeting[]>();
    for (const p of persons) {
      map.set(p.id, getMeetingsForPerson(p, meetings));
    }
    return map;
  }, [persons, meetings]);

  const companies = useMemo(
    () => buildCompanySummaries(persons, meetings),
    [persons, meetings],
  );

  const unassignedPersons = useMemo(() => {
    return persons
      .filter((p) => !resolvePersonCompany(p))
      .sort((a, b) => {
        const mDiff =
          (personMeetingsMap.get(b.id)?.length ?? 0) -
          (personMeetingsMap.get(a.id)?.length ?? 0);
        if (mDiff !== 0) return mDiff;
        return a.full_name.localeCompare(b.full_name);
      });
  }, [persons, personMeetingsMap]);

  const groupedView = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const visibleCompanies = companies
      .map((comp) => {
        if (!q) {
          return { company: comp, visibleMembers: comp.members };
        }
        const compMatches = comp.name.toLowerCase().includes(q);
        const matchingMembers = compMatches
          ? comp.members
          : comp.members.filter((m) => personMatchesQuery(m, q));
        if (!compMatches && matchingMembers.length === 0) return null;
        return { company: comp, visibleMembers: matchingMembers };
      })
      .filter(
        (entry): entry is { company: (typeof companies)[number]; visibleMembers: Person[] } =>
          entry !== null,
      );

    const visibleUnassigned = !q
      ? unassignedPersons
      : unassignedPersons.filter((p) => personMatchesQuery(p, q));

    return { visibleCompanies, visibleUnassigned };
  }, [companies, unassignedPersons, searchQuery]);

  // Keep selection valid whenever search filter or persons/companies update
  useEffect(() => {
    const visiblePersonIds = new Set<string>();
    for (const grp of groupedView.visibleCompanies) {
      for (const m of grp.visibleMembers) visiblePersonIds.add(m.id);
    }
    for (const p of groupedView.visibleUnassigned) visiblePersonIds.add(p.id);
    const visibleCompanyKeys = new Set(groupedView.visibleCompanies.map((g) => g.company.key));

    if (selection?.kind === 'person' && visiblePersonIds.has(selection.id)) return;
    if (selection?.kind === 'company' && visibleCompanyKeys.has(selection.key)) return;

    const firstPerson =
      groupedView.visibleCompanies[0]?.visibleMembers[0] ??
      groupedView.visibleUnassigned[0] ??
      null;
    if (firstPerson) {
      setSelection({ kind: 'person', id: firstPerson.id });
    } else if (groupedView.visibleCompanies[0]) {
      setSelection({ kind: 'company', key: groupedView.visibleCompanies[0].company.key });
    } else {
      setSelection(null);
    }
  }, [groupedView, selection]);

  const selectedPerson = useMemo(() => {
    if (selection?.kind !== 'person') return null;
    return persons.find((p) => p.id === selection.id) ?? null;
  }, [persons, selection]);

  const selectedCompany = useMemo(() => {
    if (selection?.kind !== 'company') return null;
    return companies.find((c) => c.key === selection.key) ?? null;
  }, [companies, selection]);

  const selectedPersonMeetings = useMemo(
    () => (selectedPerson ? personMeetingsMap.get(selectedPerson.id) ?? [] : []),
    [selectedPerson, personMeetingsMap],
  );

  // Inform App/UnifiedCommandDock of currently focused person or company for auto-scope
  useEffect(() => {
    if (!onActiveContextChange) return;
    if (selectedPerson) {
      onActiveContextChange({ kind: 'person', person: selectedPerson });
    } else if (selectedCompany) {
      onActiveContextChange({
        kind: 'company',
        name: selectedCompany.name,
        meetingIds: selectedCompany.meetings.map((m) => m.id),
      });
    } else {
      onActiveContextChange(null);
    }
  }, [selectedPerson, selectedCompany, onActiveContextChange]);

  const openCreate = () => {
    setEditingId(undefined);
    setFullName('');
    setEmail('');
    setCompany('');
    setRoleNotes('');
    setNameTouched(false);
    setCompanyTouched(false);
    setDerivedHint(false);
    setFormOpen(true);
  };

  const openEdit = (p: Person) => {
    setEditingId(p.id);
    setFullName(p.full_name);
    setEmail(p.email ?? '');
    setCompany(p.company ?? '');
    setRoleNotes(p.role_notes ?? '');
    setNameTouched(Boolean(p.full_name));
    setCompanyTouched(Boolean(p.company));
    setDerivedHint(false);
    setFormOpen(true);
  };

  const handleEmailChange = (nextEmail: string) => {
    setEmail(nextEmail);
    const parsed = parseContactFromEmail(nextEmail);
    let didDerive = false;
    if (!nameTouched && parsed.fullName) {
      setFullName(parsed.fullName);
      didDerive = true;
    }
    if (!companyTouched && parsed.company) {
      setCompany(parsed.company);
      didDerive = true;
    }
    setDerivedHint(didDerive);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!fullName.trim()) return;
    setSaving(true);
    try {
      await onUpsertPerson({
        id: editingId,
        fullName: fullName.trim(),
        email: email.trim() || undefined,
        company: company.trim() || undefined,
        roleNotes: roleNotes.trim(),
      });
      setFormOpen(false);
      setEditingId(undefined);
    } finally {
      setSaving(false);
    }
  };

  const renderMeetingCard = (meeting: Meeting, highlightNames?: string[]) => {
    const status = meetingStatusBadge(meeting.status, lang);
    return (
      <div
        key={meeting.id}
        className="dossier-meeting-card"
        role="button"
        tabIndex={0}
        onClick={() => onOpenMeeting(meeting.id)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            onOpenMeeting(meeting.id);
          }
        }}
      >
        <div className="dossier-meeting-top">
          <div style={{ display: 'flex', alignItems: 'center', gap: 7, flexWrap: 'wrap', minWidth: 0 }}>
            <span className="mono-ts" style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <Calendar size={11} />
              {formatMeetingDate(meeting.started_at, lang)}
            </span>
            <span className={`pill ${status.cls}`}>{status.label}</span>
            {meeting.detected_app && (
              <span className="pill pill-neutral">{meeting.detected_app}</span>
            )}
          </div>
          <button
            type="button"
            className="mini-btn"
            style={{ display: 'inline-flex', alignItems: 'center', gap: 4, flexShrink: 0 }}
            onClick={(e) => {
              e.stopPropagation();
              onOpenMeeting(meeting.id);
            }}
          >
            {lang === 'de' ? 'Öffnen' : 'Open'}
            <ArrowUpRight size={11} />
          </button>
        </div>

        <div className="dossier-meeting-title">{meeting.title}</div>

        {meeting.executive_summary && (
          <p className="dossier-meeting-summary">{meeting.executive_summary}</p>
        )}

        <div className="dossier-meeting-foot">
          {highlightNames && highlightNames.length > 0 && (
            <span className="mono-ts">
              {lang === 'de' ? 'Dabei: ' : 'Attended: '}
              {highlightNames.join(', ')}
            </span>
          )}
          <span className="mono-ts">
            {meeting.participants.length} {lang === 'de' ? 'Teilnehmer' : 'participants'}
            {meeting.action_items.length > 0
              ? ` · ${meeting.action_items.length} Action Items`
              : ''}
          </span>
        </div>
      </div>
    );
  };

  const hasAnyVisible =
    groupedView.visibleCompanies.length > 0 || groupedView.visibleUnassigned.length > 0;

  return (
    <div className="page-container">
      <header className="page-header">
        <div>
          <h1 className="page-title">{lang === 'de' ? 'Kontakte' : 'Contacts'}</h1>
          <p className="page-subtitle">
            {lang === 'de'
              ? `${persons.length} ${persons.length === 1 ? 'Person' : 'Personen'} · ${companies.length} ${companies.length === 1 ? 'Firma' : 'Firmen'} — nach Firma gruppiert inkl. Stimmprofil & Meetings.`
              : `${persons.length} ${persons.length === 1 ? 'contact' : 'contacts'} · ${companies.length} ${companies.length === 1 ? 'company' : 'companies'} — grouped by company with voiceprints & meetings.`}
          </p>
        </div>
        <div className="header-actions">
          <button
            type="button"
            id="add-person-btn"
            className="btn btn-primary"
            onClick={openCreate}
          >
            <UserPlus size={14} />
            {lang === 'de' ? 'Kontakt hinzufügen' : 'Add Contact'}
          </button>
        </div>
      </header>

      {formOpen && (
        <section className="surface-sheet">
          <div className="section-heading" style={{ marginBottom: 10 }}>
            <span>
              {editingId
                ? lang === 'de'
                  ? 'Kontakt bearbeiten'
                  : 'Edit Contact'
                : lang === 'de'
                  ? 'Neuen Kontakt anlegen'
                  : 'Create New Contact'}
            </span>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              {derivedHint && (
                <span className="pill pill-sage" style={{ fontSize: 11.5 }}>
                  {lang === 'de' ? 'Name & Firma aus E-Mail abgeleitet' : 'Derived from email'}
                </span>
              )}
              <button type="button" className="mini-btn" onClick={() => setFormOpen(false)}>
                <X size={12} />
              </button>
            </div>
          </div>
          <form
            onSubmit={handleSubmit}
            style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))', gap: 10 }}
          >
            <label style={{ fontSize: 12.2, fontWeight: 600 }}>
              {lang === 'de' ? 'E-Mail (leitet Name & Firma ab)' : 'Email (auto-fills Name & Company)'}
              <input
                id="person-email-input"
                className="input-field"
                style={{ marginTop: 4 }}
                value={email}
                onChange={(e) => handleEmailChange(e.target.value)}
                placeholder="vorname.nachname@firma.de"
              />
            </label>
            <label style={{ fontSize: 12.2, fontWeight: 600 }}>
              {lang === 'de' ? 'Vor- & Nachname *' : 'Full Name *'}
              <input
                id="person-name-input"
                className="input-field"
                style={{ marginTop: 4 }}
                value={fullName}
                onChange={(e) => {
                  setFullName(e.target.value);
                  setNameTouched(e.target.value.trim().length > 0);
                }}
                placeholder="z. B. Tobias Richter"
                required
              />
            </label>
            <label style={{ fontSize: 12.2, fontWeight: 600 }}>
              {lang === 'de' ? 'Unternehmen / Team' : 'Company / Team'}
              <input
                id="person-company-input"
                className="input-field"
                style={{ marginTop: 4 }}
                value={company}
                onChange={(e) => {
                  setCompany(e.target.value);
                  setCompanyTouched(e.target.value.trim().length > 0);
                }}
                placeholder="z. B. Acme GmbH"
              />
            </label>
            <label style={{ fontSize: 12.2, fontWeight: 600, gridColumn: '1 / -1' }}>
              {lang === 'de' ? 'Rolle & Kontext-Notizen' : 'Role & Context Notes'}
              <input
                id="person-role-input"
                className="input-field"
                style={{ marginTop: 4 }}
                value={roleNotes}
                onChange={(e) => setRoleNotes(e.target.value)}
                placeholder={
                  lang === 'de'
                    ? 'z. B. Engineering Lead — Ansprechpartner für API-Architektur'
                    : 'e.g. Engineering Lead — API architecture owner'
                }
              />
            </label>
            <div style={{ gridColumn: '1 / -1', display: 'flex', gap: 8 }}>
              <button
                type="submit"
                id="save-person-btn"
                className="btn btn-primary"
                disabled={saving || !fullName.trim()}
              >
                {lang === 'de' ? 'Speichern' : 'Save'}
              </button>
              <button type="button" className="btn" onClick={() => setFormOpen(false)}>
                {lang === 'de' ? 'Abbrechen' : 'Cancel'}
              </button>
            </div>
          </form>
        </section>
      )}

      {/* Unified Master-Detail grouped directly by Company (with search) */}
      <div className="studio-master-detail">
        <section className="surface-sheet studio-list-pane" id="people-master-list">
          <div style={{ position: 'relative' }}>
            <Search
              size={13}
              style={{
                position: 'absolute',
                left: 10,
                top: '50%',
                transform: 'translateY(-50%)',
                color: 'var(--text-tertiary)',
              }}
            />
            <input
              id="people-search-input"
              className="input-field"
              style={{ paddingLeft: 30 }}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={
                lang === 'de'
                  ? 'Kontakt, Firma oder E-Mail suchen…'
                  : 'Search contact, company or email…'
              }
            />
          </div>

          <div className="studio-items-scroll contacts-grouped-list">
            {!hasAnyVisible ? (
              <div style={{ fontSize: 12.8, color: 'var(--text-tertiary)', padding: '12px 6px' }}>
                {lang === 'de' ? 'Keine Kontakte gefunden.' : 'No contacts found.'}
              </div>
            ) : (
              <>
                {groupedView.visibleCompanies.map(({ company: comp, visibleMembers }) => {
                  const isCompSelected =
                    selection?.kind === 'company' && selection.key === comp.key;
                  return (
                    <div key={comp.key} className="contacts-company-group">
                      <button
                        type="button"
                        id={`company-list-item-${comp.key}`}
                        className={`contacts-company-header ${isCompSelected ? 'selected' : ''}`}
                        onClick={() => setSelection({ kind: 'company', key: comp.key })}
                      >
                        <span className="contacts-company-title">
                          <Building2 size={13} />
                          <span className="truncate">{comp.name}</span>
                        </span>
                        <span className="mono-ts contacts-company-meta">
                          {comp.meetings.length}{' '}
                          {comp.meetings.length === 1 ? 'Mtg' : 'Mtgs'}
                        </span>
                      </button>

                      <div className="contacts-company-members">
                        {visibleMembers.map((p) => {
                          const pMeetings = personMeetingsMap.get(p.id) ?? [];
                          const isSelected =
                            selection?.kind === 'person' && selection.id === p.id;
                          return (
                            <button
                              key={p.id}
                              type="button"
                              id={`person-list-item-${p.id}`}
                              className={`studio-list-item contacts-member-row ${isSelected ? 'selected' : ''}`}
                              onClick={() => setSelection({ kind: 'person', id: p.id })}
                            >
                              <div style={{ display: 'flex', alignItems: 'center', gap: 9, minWidth: 0 }}>
                                <span className="dossier-avatar dossier-avatar-sm">
                                  {initialsOf(p.full_name)}
                                </span>
                                <div style={{ minWidth: 0, flex: 1 }}>
                                  <div className="studio-item-title">{p.full_name}</div>
                                  {p.email && (
                                    <div className="studio-item-sub">{p.email}</div>
                                  )}
                                </div>
                                {pMeetings.length > 0 && (
                                  <span className="mono-ts" style={{ flexShrink: 0 }}>
                                    {pMeetings.length}
                                  </span>
                                )}
                              </div>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  );
                })}

                {groupedView.visibleUnassigned.length > 0 && (
                  <div className="contacts-company-group">
                    <div className="contacts-unassigned-label">
                      <Users size={12} />
                      <span>
                        {lang === 'de' ? 'Weitere Kontakte' : 'Other Contacts'}
                      </span>
                    </div>
                    <div className="contacts-company-members">
                      {groupedView.visibleUnassigned.map((p) => {
                        const pMeetings = personMeetingsMap.get(p.id) ?? [];
                        const isSelected =
                          selection?.kind === 'person' && selection.id === p.id;
                        return (
                          <button
                            key={p.id}
                            type="button"
                            id={`person-list-item-${p.id}`}
                            className={`studio-list-item contacts-member-row ${isSelected ? 'selected' : ''}`}
                            onClick={() => setSelection({ kind: 'person', id: p.id })}
                          >
                            <div style={{ display: 'flex', alignItems: 'center', gap: 9, minWidth: 0 }}>
                              <span className="dossier-avatar dossier-avatar-sm">
                                {initialsOf(p.full_name)}
                              </span>
                              <div style={{ minWidth: 0, flex: 1 }}>
                                <div className="studio-item-title">{p.full_name}</div>
                                {p.email && <div className="studio-item-sub">{p.email}</div>}
                              </div>
                              {pMeetings.length > 0 && (
                                <span className="mono-ts" style={{ flexShrink: 0 }}>
                                  {pMeetings.length}
                                </span>
                              )}
                            </div>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </section>

        {/* Right Detail Dossier (Person OR Company) */}
        <section
          className="surface-sheet studio-editor-pane"
          id={selectedCompany ? 'company-detail-pane' : 'person-detail-pane'}
        >
          {selectedPerson ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
              <div className="dossier-header" style={{ flexDirection: 'column', gap: 10 }}>
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 12,
                    width: '100%',
                    flexWrap: 'wrap',
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0 }}>
                    <span className="dossier-avatar dossier-avatar-lg">
                      {initialsOf(selectedPerson.full_name)}
                    </span>
                    <h2 style={{ margin: 0, fontSize: 19, fontWeight: 600 }}>
                      {selectedPerson.full_name}
                    </h2>
                  </div>

                  <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
                    <button
                      type="button"
                      id={`chat-person-btn-${selectedPerson.id}`}
                      className="btn btn-primary"
                      onClick={() => onChatWithPerson(selectedPerson)}
                    >
                      <MessageSquare size={13} />
                      {lang === 'de' ? 'Chat' : 'Chat'}
                    </button>
                    <button
                      type="button"
                      className="btn"
                      title={lang === 'de' ? 'Bearbeiten' : 'Edit'}
                      onClick={() => openEdit(selectedPerson)}
                    >
                      <Pencil size={13} />
                    </button>
                    <button
                      type="button"
                      className="btn"
                      title={lang === 'de' ? 'Kontakt löschen' : 'Delete contact'}
                      onClick={() => onDeletePerson(selectedPerson.id)}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>
                </div>

                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  {resolvePersonCompany(selectedPerson) && (
                    <button
                      type="button"
                      className="mini-btn"
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                      onClick={() => {
                        const comp = resolvePersonCompany(selectedPerson);
                        if (comp) {
                          setSelection({ kind: 'company', key: comp.toLowerCase() });
                        }
                      }}
                    >
                      <Building2 size={11} />
                      {resolvePersonCompany(selectedPerson)}
                    </button>
                  )}
                  {selectedPerson.email && (
                    <span className="mono-ts" style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                      <Mail size={11} />
                      {selectedPerson.email}
                    </span>
                  )}
                  <span
                    id="person-voiceprint-badge"
                    className={`pill ${
                      selectedPerson.voiceprint_samples > 0
                        ? selectedPerson.voiceprint_model === 'wespeaker_v2'
                          ? 'pill-sage'
                          : 'pill-ochre'
                        : 'pill-neutral'
                    }`}
                    title={
                      selectedPerson.voiceprint_samples > 0
                        ? selectedPerson.voiceprint_model === 'wespeaker_v2'
                          ? lang === 'de'
                            ? 'Neuronales WeSpeaker ResNet34 Stimmprofil (256-dim)'
                            : 'Neural WeSpeaker ResNet34 voiceprint (256-dim)'
                          : lang === 'de'
                            ? 'Älteres akustisches Profil — wird beim nächsten Zuordnen automatisch auf Neural (WeSpeaker) aktualisiert'
                            : 'Legacy acoustic profile — upgrades automatically to Neural (WeSpeaker) on next speaker assignment'
                        : undefined
                    }
                  >
                    <AudioWaveform size={11} />
                    {selectedPerson.voiceprint_samples > 0
                      ? selectedPerson.voiceprint_model === 'wespeaker_v2'
                        ? `Neural · ${Math.round(selectedPerson.voiceprint_confidence * 100)}% (${selectedPerson.voiceprint_samples})`
                        : `${lang === 'de' ? 'Akustisch (Legacy)' : 'Acoustic (Legacy)'} · ${Math.round(selectedPerson.voiceprint_confidence * 100)}%`
                      : lang === 'de'
                        ? 'Kein Stimmprofil'
                        : 'No voiceprint'}
                  </span>
                  {selectedPerson.voiceprint_samples > 0 && onResetPersonVoiceprint && (
                    <button
                      type="button"
                      id="reset-person-voiceprint-btn"
                      className="mini-btn"
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
                      disabled={resettingVpId === selectedPerson.id}
                      title={
                        lang === 'de'
                          ? 'Löscht nur das gelernte Stimmprofil — Kontakt & Meeting-Historie bleiben erhalten'
                          : 'Clears only the learned voiceprint — contact & meeting history stay intact'
                      }
                      onClick={async () => {
                        setResettingVpId(selectedPerson.id);
                        try {
                          await onResetPersonVoiceprint(selectedPerson.id);
                          setVpResetBannerFor(selectedPerson.id);
                          window.setTimeout(() => {
                            setVpResetBannerFor((prev) =>
                              prev === selectedPerson.id ? null : prev,
                            );
                          }, 3500);
                        } finally {
                          setResettingVpId(null);
                        }
                      }}
                    >
                      <RotateCcw size={11} />
                      {resettingVpId === selectedPerson.id
                        ? lang === 'de'
                          ? 'Setze zurück…'
                          : 'Resetting…'
                        : lang === 'de'
                          ? 'Stimmprofil zurücksetzen'
                          : 'Reset voiceprint'}
                    </button>
                  )}
                  {vpResetBannerFor === selectedPerson.id && (
                    <span className="pill pill-sage" style={{ fontSize: 11.5 }}>
                      {lang === 'de' ? 'Stimmprofil zurückgesetzt' : 'Voiceprint reset'}
                    </span>
                  )}
                </div>
              </div>

              {selectedPerson.role_notes && (
                <div className="dossier-note-box">{selectedPerson.role_notes}</div>
              )}

              {selectedPerson.open_commitments.length > 0 && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  <div className="dossier-subhead">
                    {lang === 'de' ? 'Offene Zusagen' : 'Open Commitments'}
                  </div>
                  {selectedPerson.open_commitments.map((c, idx) => (
                    <div key={idx} style={{ fontSize: 13, display: 'flex', gap: 7, alignItems: 'center' }}>
                      <CheckCircle2 size={13} style={{ color: 'var(--accent-sage)', flexShrink: 0 }} />
                      <span>{c}</span>
                    </div>
                  ))}
                </div>
              )}

              <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }} id="person-meetings-section">
                <div className="dossier-subhead">
                  <span>
                    {lang === 'de'
                      ? `Meetings mit ${selectedPerson.full_name}`
                      : `Meetings with ${selectedPerson.full_name}`}
                  </span>
                  <span className="mono-ts">{selectedPersonMeetings.length}</span>
                </div>

                {selectedPersonMeetings.length === 0 ? (
                  <div
                    className="transcript-row"
                    style={{
                      fontSize: 12.8,
                      color: 'var(--text-tertiary)',
                      background: 'var(--bg-surface-subtle)',
                    }}
                  >
                    {lang === 'de'
                      ? 'Noch keine Meetings mit dieser Person verknüpft. Füge die Person als Teilnehmer in einem Meeting hinzu oder ordne einen Sprecher zu.'
                      : 'No meetings linked with this person yet. Add them as a participant or assign a speaker in any meeting.'}
                  </div>
                ) : (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {selectedPersonMeetings.map((m) => renderMeetingCard(m))}
                  </div>
                )}
              </div>
            </div>
          ) : selectedCompany ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
              <div className="dossier-header">
                <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0 }}>
                  <span className="dossier-avatar dossier-avatar-lg">
                    <Building2 size={18} />
                  </span>
                  <div>
                    <h2 style={{ margin: 0, fontSize: 19, fontWeight: 600 }}>
                      {selectedCompany.name}
                    </h2>
                    <div className="mono-ts" style={{ marginTop: 4 }}>
                      {selectedCompany.members.length}{' '}
                      {selectedCompany.members.length === 1
                        ? lang === 'de'
                          ? 'Person'
                          : 'contact'
                        : lang === 'de'
                          ? 'Personen'
                          : 'contacts'}{' '}
                      · {selectedCompany.meetings.length}{' '}
                      {selectedCompany.meetings.length === 1 ? 'Meeting' : 'Meetings'}
                    </div>
                  </div>
                </div>

                <button
                  type="button"
                  id="chat-company-btn"
                  className="btn btn-primary"
                  disabled={selectedCompany.meetings.length === 0}
                  onClick={() =>
                    onChatWithCompany(
                      selectedCompany.name,
                      selectedCompany.meetings.map((m) => m.id),
                    )
                  }
                >
                  <MessageSquare size={13} />
                  {lang === 'de' ? 'Über alle Meetings chatten' : 'Chat across meetings'}
                </button>
              </div>

              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                <div className="dossier-subhead">
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    <Users size={12} />
                    {lang === 'de'
                      ? `Kontakte bei ${selectedCompany.name}`
                      : `Contacts at ${selectedCompany.name}`}
                  </span>
                  <span className="mono-ts">{selectedCompany.members.length}</span>
                </div>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 7 }}>
                  {selectedCompany.members.map((member) => {
                    const count = personMeetingsMap.get(member.id)?.length ?? 0;
                    return (
                      <button
                        key={member.id}
                        type="button"
                        className="company-member-chip"
                        onClick={() => setSelection({ kind: 'person', id: member.id })}
                      >
                        <span className="dossier-avatar dossier-avatar-sm">
                          {initialsOf(member.full_name)}
                        </span>
                        <span>{member.full_name}</span>
                        <span className="mono-ts">({count})</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }} id="company-meetings-section">
                <div className="dossier-subhead">
                  <span>
                    {lang === 'de'
                      ? `Meetings mit ${selectedCompany.name}`
                      : `Meetings with ${selectedCompany.name}`}
                  </span>
                  <span className="mono-ts">{selectedCompany.meetings.length}</span>
                </div>

                {selectedCompany.meetings.length === 0 ? (
                  <div
                    className="transcript-row"
                    style={{
                      fontSize: 12.8,
                      color: 'var(--text-tertiary)',
                      background: 'var(--bg-surface-subtle)',
                    }}
                  >
                    {lang === 'de'
                      ? 'Noch keine Meetings mit Personen dieser Firma erfasst.'
                      : 'No meetings recorded with contacts from this company yet.'}
                  </div>
                ) : (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {selectedCompany.meetings.map((m) => {
                      const attendingMembers = selectedCompany.members
                        .filter((member) =>
                          (personMeetingsMap.get(member.id) ?? []).some((pm) => pm.id === m.id),
                        )
                        .map((member) => member.full_name);
                      return renderMeetingCard(m, attendingMembers);
                    })}
                  </div>
                )}
              </div>
            </div>
          ) : (
            <div style={{ fontSize: 13.5, color: 'var(--text-tertiary)', padding: '24px 8px' }}>
              {lang === 'de'
                ? 'Wähle links eine Firma oder Person aus, um Details, Stimmprofil und alle gemeinsamen Meetings anzuzeigen.'
                : 'Select a company or person on the left to view details, voiceprint status, and meeting history.'}
            </div>
          )}
        </section>
      </div>
    </div>
  );
};
