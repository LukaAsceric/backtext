//! Settings, cheat sheets and the company-scoped knowledge of the live answer help.
//!
//! `search_hybrid` spans every meeting. In front of a client that could surface something from
//! another client, so the answer help only ever reads through `company_passages`.
use crate::granola_import::FREEMAIL_DOMAINS;
use crate::StorageEngine;
use anyhow::Result;
use backtext_core::{
    split_passages, AssistPassage, CheatSheet, LiveAssistSettings, Meeting, MeetingParticipant,
    Person, UserProfile,
};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use std::collections::{BTreeSet, HashMap};

const SETTINGS_KEY: &str = "live_assist_settings";
const MAX_RELATED_MEETINGS: usize = 8;
const PASSAGE_CHARS: usize = 700;

fn cheat_sheet_key(meeting_id: &str) -> String {
    format!("cheat_sheet:{meeting_id}")
}

fn corporate_domain(email: Option<&str>) -> Option<String> {
    let domain = email?.trim().rsplit_once('@')?.1.to_lowercase();
    (domain.contains('.') && !FREEMAIL_DOMAINS.contains(&domain.as_str())).then_some(domain)
}

fn company_name(raw: &str) -> Option<String> {
    let name = raw.trim().to_lowercase();
    (!name.is_empty()).then_some(name)
}

/// Tells which companies, other than the user's own, take part in a meeting.
struct CompanyIndex {
    persons: HashMap<String, Person>,
    own: BTreeSet<String>,
    domain_by_name: HashMap<String, String>,
}

impl CompanyIndex {
    fn new(profile: &UserProfile, persons: Vec<Person>, meetings: &[Meeting]) -> Self {
        let mut domain_by_name = HashMap::new();
        for p in &persons {
            if let (Some(name), Some(domain)) = (
                p.company.as_deref().and_then(company_name),
                corporate_domain(p.email.as_deref()),
            ) {
                domain_by_name.insert(name, domain);
            }
        }
        let own_emails = meetings
            .iter()
            .flat_map(|m| &m.participants)
            .filter(|p| p.is_self)
            .map(|p| p.email.as_deref());
        let mut own: BTreeSet<String> = own_emails
            .chain([profile.email.as_deref()])
            .filter_map(corporate_domain)
            .collect();
        if let Some(name) = company_name(&profile.organization) {
            own.extend(domain_by_name.get(&name).cloned());
            own.insert(name);
        }
        Self {
            persons: persons.into_iter().map(|p| (p.id.clone(), p)).collect(),
            own,
            domain_by_name,
        }
    }

    fn company_of(&self, participant: &MeetingParticipant) -> Option<String> {
        let person = participant
            .person_id
            .as_ref()
            .and_then(|id| self.persons.get(id));
        corporate_domain(participant.email.as_deref())
            .or_else(|| corporate_domain(person?.email.as_deref()))
            .or_else(|| {
                let name = company_name(person?.company.as_deref()?)?;
                Some(self.domain_by_name.get(&name).cloned().unwrap_or(name))
            })
    }

    fn companies(&self, meeting: &Meeting) -> BTreeSet<String> {
        meeting
            .participants
            .iter()
            .filter(|p| !p.is_self)
            .filter_map(|p| self.company_of(p))
            .filter(|c| !self.own.contains(c))
            .collect()
    }
}

impl StorageEngine {
    fn read_kv<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let raw: Option<String> = self
            .conn
            .lock()
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }

    fn write_kv(&self, key: &str, value: &impl serde::Serialize) -> Result<()> {
        self.conn.lock().execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, serde_json::to_string(value)?, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_live_assist_settings(&self) -> Result<LiveAssistSettings> {
        Ok(self.read_kv(SETTINGS_KEY)?.unwrap_or_default())
    }

    pub fn save_live_assist_settings(&self, settings: &LiveAssistSettings) -> Result<()> {
        self.write_kv(SETTINGS_KEY, settings)
    }

    pub fn get_cheat_sheet(&self, meeting_id: &str) -> Result<CheatSheet> {
        Ok(self
            .read_kv(&cheat_sheet_key(meeting_id))?
            .unwrap_or_else(|| CheatSheet {
                meeting_id: meeting_id.to_string(),
                ..Default::default()
            }))
    }

    pub fn save_cheat_sheet(&self, sheet: CheatSheet) -> Result<CheatSheet> {
        let exists: bool = self.conn.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM meetings WHERE id = ?1)",
            params![sheet.meeting_id],
            |row| row.get(0),
        )?;
        anyhow::ensure!(exists, "Meeting nicht gefunden: {}", sheet.meeting_id);
        let sheet = sheet.normalized();
        self.write_kv(&cheat_sheet_key(&sheet.meeting_id), &sheet)?;
        Ok(sheet)
    }

    /// Earlier meetings with exactly the companies of this meeting, newest first. Empty when the
    /// company is unknown: then nothing from other meetings may be used.
    pub fn same_company_meetings(&self, meeting_id: &str) -> Result<Vec<Meeting>> {
        let meetings = self.list_meetings()?;
        let index = CompanyIndex::new(&self.get_user_profile()?, self.list_persons()?, &meetings);
        let wanted = meetings
            .iter()
            .find(|m| m.id == meeting_id)
            .map(|m| index.companies(m))
            .unwrap_or_default();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        Ok(meetings
            .into_iter()
            .filter(|m| m.id != meeting_id && index.companies(m) == wanted)
            .take(MAX_RELATED_MEETINGS)
            .collect())
    }

    /// Notes and transcripts of `same_company_meetings`, cut into passages.
    pub fn company_passages(&self, meeting_id: &str) -> Result<Vec<AssistPassage>> {
        let mut out = Vec::new();
        for m in self.same_company_meetings(meeting_id)? {
            let label = format!("{}, {}", m.title, m.started_at.format("%d.%m.%Y"));
            for text in [&m.executive_summary, &m.enhanced_markdown] {
                out.extend(split_passages(&label, text, PASSAGE_CHARS));
            }
            let conn = self.conn.lock();
            let mut stmt = conn.prepare(
                "SELECT speaker_name || ': ' || text FROM transcript_segments
                 WHERE meeting_id = ?1 ORDER BY start_ms",
            )?;
            let lines = stmt
                .query_map(params![m.id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.extend(split_passages(&label, &lines.join("\n"), PASSAGE_CHARS));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backtext_core::{CheatSheetEntry, IdentificationSource, MeetingStatus};

    fn guest(email: &str) -> MeetingParticipant {
        MeetingParticipant {
            speaker_label: email.into(),
            display_name: email.into(),
            person_id: None,
            email: Some(email.into()),
            is_self: false,
            identification_source: IdentificationSource::CalendarPrior,
            confidence: 1.0,
            talk_time_ms: 0,
        }
    }

    fn add(engine: &StorageEngine, id: &str, summary: &str, emails: &[&str]) {
        let mut m = engine.list_meetings().unwrap()[0].clone();
        m.id = id.into();
        m.title = "Jour fixe".into();
        m.status = MeetingStatus::Completed;
        m.executive_summary = summary.into();
        m.enhanced_markdown = String::new();
        m.participants = emails.iter().map(|e| guest(e)).collect();
        m.folder_ids.clear();
        engine.save_meeting(&m).unwrap();
    }

    fn engine() -> StorageEngine {
        let engine = StorageEngine::open_in_memory().unwrap();
        let mut profile = engine.get_user_profile().unwrap();
        profile.email = Some("ich@beratung.example".into());
        profile.organization = "Beratung".into();
        engine.save_user_profile(&profile).unwrap();
        engine
    }

    #[test]
    fn passages_never_come_from_another_company() {
        let e = engine();
        add(
            &e,
            "now",
            "",
            &["a@nord.example", "kollege@beratung.example"],
        );
        add(&e, "nord", "Nord will im Mai starten", &["b@nord.example"]);
        add(&e, "sued", "Süd zahlt 90000 Euro", &["c@sued.example"]);
        add(
            &e,
            "beide",
            "Nord und Süd",
            &["b@nord.example", "c@sued.example"],
        );
        add(&e, "intern", "Marge intern", &["kollege@beratung.example"]);
        add(&e, "privat", "Freemail", &["x@gmail.com"]);

        let texts: Vec<String> = e
            .company_passages("now")
            .unwrap()
            .into_iter()
            .map(|p| p.text)
            .collect();
        assert!(texts.iter().any(|t| t.contains("im Mai starten")));
        assert!(!texts
            .iter()
            .any(|t| ["Süd", "Marge", "Freemail"].iter().any(|w| t.contains(w))));
    }

    #[test]
    fn unknown_company_gets_no_earlier_meetings() {
        let e = engine();
        add(&e, "now", "", &["x@gmail.com"]);
        add(&e, "other", "Geheim", &["y@gmail.com"]);
        assert!(e.company_passages("now").unwrap().is_empty());
        assert!(e.company_passages("missing").unwrap().is_empty());
    }

    #[test]
    fn cheat_sheet_follows_its_meeting_into_the_trash_and_back() {
        let e = engine();
        add(&e, "now", "", &["a@nord.example"]);
        let sheet = CheatSheet {
            meeting_id: "now".into(),
            entries: vec![CheatSheetEntry {
                id: "1".into(),
                question: "Frage?".into(),
                answer: "Antwort".into(),
                approved: true,
                ..Default::default()
            }],
            generated_at: None,
        };
        e.save_cheat_sheet(sheet.clone()).unwrap();
        assert_eq!(e.get_cheat_sheet("now").unwrap(), sheet);

        let item = e.trash_meeting("now").unwrap().unwrap();
        assert!(e.get_cheat_sheet("now").unwrap().entries.is_empty());
        assert!(e.save_cheat_sheet(sheet.clone()).is_err());
        e.restore_trash_item(&item.id).unwrap();
        assert_eq!(e.get_cheat_sheet("now").unwrap(), sheet);
    }

    #[test]
    fn settings_round_trip_with_defaults() {
        let e = engine();
        let mut s = e.get_live_assist_settings().unwrap();
        assert!(s.hide_while_sharing);
        s.shortcut = String::new();
        e.save_live_assist_settings(&s).unwrap();
        assert_eq!(e.get_live_assist_settings().unwrap(), s);
    }
}
