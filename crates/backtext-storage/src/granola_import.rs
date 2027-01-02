use crate::StorageEngine;
use anyhow::Result;
use backtext_core::*;
use base64::Engine as _;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use flate2::read::DeflateDecoder;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::PathBuf;

const FOLDER_PALETTE: &[&str] = &[
    "#2F6B53", "#B87C2E", "#3B6FA8", "#7A5AF8", "#B45309", "#0E7490", "#9D174D",
];

pub(crate) const FREEMAIL_DOMAINS: &[&str] = &[
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "hotmail.com",
    "live.com",
    "icloud.com",
    "me.com",
    "yahoo.com",
    "gmx.de",
    "gmx.net",
    "web.de",
    "t-online.de",
    "proton.me",
    "protonmail.com",
    "fastmail.com",
];

#[derive(Debug, Clone)]
pub struct GranolaImportProgressUpdate {
    pub stage: String,
    pub current_meeting: usize,
    pub total_meetings: usize,
    pub imported_meetings: usize,
    pub skipped_duplicates: usize,
    pub imported_segments: usize,
    pub current_title: Option<String>,
    pub progress_pct: u8,
    pub message: String,
}

#[derive(Debug, Clone)]
struct ParsedAttendee {
    name: String,
    email: Option<String>,
    company: Option<String>,
    role: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedSegment {
    speaker_name: String,
    channel: AudioChannel,
    start_ms: u64,
    end_ms: u64,
    text: String,
}

#[derive(Debug, Clone)]
struct ParsedGranolaMeeting {
    external_id: Option<String>,
    title: String,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    raw_user_notes: String,
    enhanced_markdown: String,
    executive_summary: String,
    attendees: Vec<ParsedAttendee>,
    folders: Vec<String>,
    segments: Vec<ParsedSegment>,
}

/// Checks if the macOS Granola desktop app local cache exists on this machine.
pub fn detect_local_granola_cache_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    let base = PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("Granola");
    for candidate in ["cache-v4.json", "cache-v3.json", "cache-v2.json"] {
        let p = base.join(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

impl StorageEngine {
    /// Imports one or more Granola export files (`.csv`, `.json` / `cache-v3.json`, `.md`, `.txt`, `.zip`)
    /// into backtext with idempotent deduplication, folder linking, people creation, search indexing,
    /// and initial `v1` note revisions.
    pub fn import_granola_files(
        &self,
        files: &[GranolaImportFile],
        target_folder_id: Option<&str>,
    ) -> Result<GranolaImportResult> {
        self.import_granola_files_with_progress(files, target_folder_id, |_| {})
    }

    /// Same as [`Self::import_granola_files`] with live progress callbacks and transactional batch writes
    /// so large exports stream progress smoothly without freezing the UI.
    pub fn import_granola_files_with_progress<F>(
        &self,
        files: &[GranolaImportFile],
        target_folder_id: Option<&str>,
        mut on_progress: F,
    ) -> Result<GranolaImportResult>
    where
        F: FnMut(GranolaImportProgressUpdate),
    {
        let mut parsed: Vec<ParsedGranolaMeeting> = Vec::new();
        let mut result = GranolaImportResult::default();

        on_progress(GranolaImportProgressUpdate {
            stage: "parsing".into(),
            current_meeting: 0,
            total_meetings: 0,
            imported_meetings: 0,
            skipped_duplicates: 0,
            imported_segments: 0,
            current_title: None,
            progress_pct: 3,
            message: format!(
                "Analysiere {} Datei{}…",
                files.len(),
                if files.len() == 1 { "" } else { "en" }
            ),
        });

        for (file_idx, file) in files.iter().enumerate() {
            let lower = file.name.to_lowercase();
            let parse_pct = (4 + ((file_idx + 1) * 10 / files.len().max(1))).min(14) as u8;
            on_progress(GranolaImportProgressUpdate {
                stage: "parsing".into(),
                current_meeting: 0,
                total_meetings: parsed.len(),
                imported_meetings: 0,
                skipped_duplicates: 0,
                imported_segments: 0,
                current_title: Some(file.name.clone()),
                progress_pct: parse_pct,
                message: format!("Lese {}…", file.name),
            });

            if lower.ends_with(".zip") {
                let bytes = if let Some(ref b64) = file.content_base64 {
                    match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                        Ok(b) => b,
                        Err(e) => {
                            result
                                .warnings
                                .push(format!("{}: Ungültige Base64-ZIP-Daten ({e})", file.name));
                            continue;
                        }
                    }
                } else if let Some(ref raw) = file.content_utf8 {
                    raw.as_bytes().to_vec()
                } else {
                    continue;
                };

                match extract_zip_text_entries(&bytes) {
                    Ok(entries) => {
                        for (entry_path, content) in entries {
                            let folder_hint = folder_hint_from_zip_path(&entry_path);
                            parse_single_text_file(
                                &entry_path,
                                &content,
                                folder_hint.as_deref(),
                                &mut parsed,
                                &mut result.warnings,
                            );
                        }
                    }
                    Err(e) => {
                        result.warnings.push(format!(
                            "{}: ZIP konnte nicht entpackt werden ({e})",
                            file.name
                        ));
                    }
                }
            } else {
                let text = if let Some(ref s) = file.content_utf8 {
                    s.clone()
                } else if let Some(ref b64) = file.content_base64 {
                    match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                        Err(e) => {
                            result.warnings.push(format!(
                                "{}: Datei konnte nicht dekodiert werden ({e})",
                                file.name
                            ));
                            continue;
                        }
                    }
                } else {
                    continue;
                };
                parse_single_text_file(&file.name, &text, None, &mut parsed, &mut result.warnings);
            }
        }

        if parsed.is_empty() {
            if result.warnings.is_empty() {
                result.warnings.push(
                    "Keine Granola-Meetings in den ausgewählten Dateien gefunden.".to_string(),
                );
            }
            on_progress(GranolaImportProgressUpdate {
                stage: "done".into(),
                current_meeting: 0,
                total_meetings: 0,
                imported_meetings: 0,
                skipped_duplicates: 0,
                imported_segments: 0,
                current_title: None,
                progress_pct: 100,
                message: "Keine neuen Granola-Meetings gefunden.".into(),
            });
            return Ok(result);
        }

        let total_meetings = parsed.len();
        on_progress(GranolaImportProgressUpdate {
            stage: "importing".into(),
            current_meeting: 0,
            total_meetings,
            imported_meetings: 0,
            skipped_duplicates: 0,
            imported_segments: 0,
            current_title: None,
            progress_pct: 15,
            message: format!("{total_meetings} Meetings erkannt — starte Import…"),
        });

        // Load existing meetings & folders for deduplication and folder reuse
        let existing_meetings = self.list_meetings()?;
        let mut seen_ext_ids: HashSet<String> = existing_meetings
            .iter()
            .filter_map(|m| m.calendar_event_id.clone())
            .collect();
        let mut seen_title_ts: HashMap<String, Vec<i64>> = HashMap::new();
        for m in &existing_meetings {
            seen_title_ts
                .entry(m.title.trim().to_lowercase())
                .or_default()
                .push(m.started_at.timestamp());
        }

        let mut folder_by_name: HashMap<String, String> = self
            .list_meeting_folders()?
            .into_iter()
            .map(|f| (f.name.trim().to_lowercase(), f.id))
            .collect();
        let mut folder_color_idx = folder_by_name.len();

        let existing_persons = self.list_persons()?;
        let mut person_by_email: HashMap<String, Person> = HashMap::new();
        let mut person_by_name: HashMap<String, Person> = HashMap::new();
        for p in existing_persons {
            if let Some(ref e) = p.email {
                person_by_email.insert(e.trim().to_lowercase(), p.clone());
            }
            person_by_name.insert(p.full_name.trim().to_lowercase(), p);
        }
        let mut linked_person_ids: HashSet<String> = HashSet::new();

        let profile = self.get_user_profile().unwrap_or_default();
        let self_name = if profile.display_name.trim().is_empty() {
            "Ich".to_string()
        } else {
            profile.display_name.clone()
        };
        let self_name_low = self_name.trim().to_lowercase();
        let self_first_low = self_name_low
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();

        for (item_idx, item) in parsed.into_iter().enumerate() {
            let ext_key = item
                .external_id
                .as_deref()
                .map(|id| format!("granola:{}", id.trim()));
            let title_norm = item.title.trim().to_lowercase();
            let ts = item.started_at.timestamp();

            let is_dup_ext = ext_key
                .as_ref()
                .map(|k| seen_ext_ids.contains(k))
                .unwrap_or(false);
            let is_dup_title_ts = ext_key.is_none()
                && seen_title_ts
                    .get(&title_norm)
                    .map(|timestamps| timestamps.iter().any(|t_ts| (t_ts - ts).abs() <= 300))
                    .unwrap_or(false);

            if is_dup_ext || is_dup_title_ts {
                result.skipped_duplicates += 1;
                let pct = (15 + ((item_idx + 1) * 83 / total_meetings.max(1))).min(98) as u8;
                on_progress(GranolaImportProgressUpdate {
                    stage: "importing".into(),
                    current_meeting: item_idx + 1,
                    total_meetings,
                    imported_meetings: result.imported_meetings,
                    skipped_duplicates: result.skipped_duplicates,
                    imported_segments: result.imported_segments,
                    current_title: Some(item.title.clone()),
                    progress_pct: pct,
                    message: format!(
                        "Prüfe Meeting {} / {} (Duplikat übersprungen)…",
                        item_idx + 1,
                        total_meetings
                    ),
                });
                continue;
            }

            // Resolve / create folders
            let mut folder_ids: Vec<String> = Vec::new();
            if let Some(fid) = target_folder_id.filter(|s| !s.trim().is_empty()) {
                folder_ids.push(fid.trim().to_string());
            }
            for fname in &item.folders {
                let clean = fname.trim();
                if clean.is_empty() {
                    continue;
                }
                let key = clean.to_lowercase();
                let fid = if let Some(existing_id) = folder_by_name.get(&key) {
                    existing_id.clone()
                } else {
                    let new_id = format!("fld_{}", uuid::Uuid::new_v4().simple());
                    let color = FOLDER_PALETTE[folder_color_idx % FOLDER_PALETTE.len()].to_string();
                    folder_color_idx += 1;
                    self.upsert_meeting_folder(&MeetingFolder {
                        id: new_id.clone(),
                        name: clean.to_string(),
                        color,
                        description: "Aus Granola-Export importiert".to_string(),
                        auto_series_keys: vec![],
                        meeting_count: 0,
                        created_at: Utc::now(),
                    })?;
                    folder_by_name.insert(key, new_id.clone());
                    result.folders_created += 1;
                    new_id
                };
                if !folder_ids.contains(&fid) {
                    folder_ids.push(fid);
                }
            }

            // Resolve / create attendees & participants
            let mut participants: Vec<MeetingParticipant> = Vec::new();
            // lowercase alias -> (speaker_label, canonical_display_name, person_id)
            let mut speaker_person_map: HashMap<String, (String, String, Option<String>)> =
                HashMap::new();
            let mut first_name_counts: HashMap<String, usize> = HashMap::new();
            let mut remote_attendees: Vec<(String, String, Option<String>)> = Vec::new();

            for att in &item.attendees {
                let clean_name = att.name.trim();
                if clean_name.is_empty() {
                    continue;
                }
                if let Some(first) = clean_name.split_whitespace().next() {
                    *first_name_counts.entry(first.to_lowercase()).or_insert(0) += 1;
                }
            }

            for (idx, att) in item.attendees.iter().enumerate() {
                let clean_name = att.name.trim();
                if clean_name.is_empty() {
                    continue;
                }
                let email_low = att.email.as_deref().map(|e| e.trim().to_lowercase());
                let name_low = clean_name.to_lowercase();

                let is_self = name_low == self_name_low
                    || name_low == "me"
                    || name_low == "ich"
                    || profile
                        .email
                        .as_deref()
                        .zip(email_low.as_deref())
                        .map(|(pe, ae)| pe.eq_ignore_ascii_case(ae))
                        .unwrap_or(false);

                if is_self {
                    if !participants.iter().any(|p| p.is_self) {
                        participants.push(MeetingParticipant {
                            speaker_label: "SELF".to_string(),
                            display_name: format!("{} (Ich)", self_name),
                            person_id: None,
                            email: profile.email.clone().or_else(|| att.email.clone()),
                            is_self: true,
                            identification_source: IdentificationSource::MicSelf,
                            confidence: 1.0,
                            talk_time_ms: 0,
                        });
                    }
                    continue;
                }

                let existing_person = email_low
                    .as_ref()
                    .and_then(|e| person_by_email.get(e))
                    .or_else(|| person_by_name.get(&name_low))
                    .cloned();

                let company_hint = att
                    .company
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                    .or_else(|| att.email.as_deref().and_then(derive_company_from_email));

                let person = if let Some(mut p) = existing_person {
                    let mut changed = false;
                    if p.email.is_none() && att.email.is_some() {
                        p.email = att.email.clone();
                        changed = true;
                    }
                    if p.company.is_none() && company_hint.is_some() {
                        p.company = company_hint;
                        changed = true;
                    }
                    if p.role_notes.trim().is_empty() {
                        if let Some(ref role) = att.role {
                            p.role_notes = role.clone();
                            changed = true;
                        }
                    }
                    if p.last_seen_at.map(|d| item.started_at > d).unwrap_or(true) {
                        p.last_seen_at = Some(item.started_at);
                        changed = true;
                    }
                    if changed {
                        let _ = self.upsert_person(&p);
                        if let Some(ref e) = p.email {
                            person_by_email.insert(e.trim().to_lowercase(), p.clone());
                        }
                        person_by_name.insert(p.full_name.trim().to_lowercase(), p.clone());
                    }
                    p
                } else {
                    let role_notes = att
                        .role
                        .clone()
                        .filter(|r| !r.trim().is_empty())
                        .unwrap_or_else(|| "Aus Granola-Export importiert.".to_string());
                    let new_p = Person {
                        id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                        full_name: clean_name.to_string(),
                        email: att.email.clone(),
                        company: company_hint,
                        role_notes,
                        voiceprint_samples: 0,
                        voiceprint_confidence: 0.0,
                        voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
                        meeting_count: 1,
                        open_commitments: vec![],
                        last_seen_at: Some(item.started_at),
                    };
                    self.upsert_person(&new_p)?;
                    if let Some(ref e) = new_p.email {
                        person_by_email.insert(e.trim().to_lowercase(), new_p.clone());
                    }
                    person_by_name.insert(name_low.clone(), new_p.clone());
                    new_p
                };

                linked_person_ids.insert(person.id.clone());
                let label = format!("GRN_P{}", idx + 1);
                let mapping = (
                    label.clone(),
                    person.full_name.clone(),
                    Some(person.id.clone()),
                );
                speaker_person_map.insert(name_low.clone(), mapping.clone());
                if let Some(ref e_low) = email_low {
                    speaker_person_map.insert(e_low.clone(), mapping.clone());
                }
                if let Some(first) = clean_name.split_whitespace().next() {
                    let f_low = first.to_lowercase();
                    if f_low.len() >= 2
                        && first_name_counts.get(&f_low).copied().unwrap_or(0) == 1
                        && f_low != self_first_low
                    {
                        speaker_person_map.entry(f_low).or_insert(mapping.clone());
                    }
                }

                if !participants
                    .iter()
                    .any(|p| p.person_id.as_deref() == Some(person.id.as_str()))
                {
                    remote_attendees.push(mapping);
                    participants.push(MeetingParticipant {
                        speaker_label: label,
                        display_name: person.full_name.clone(),
                        person_id: Some(person.id.clone()),
                        email: person.email.clone(),
                        is_self: false,
                        identification_source: IdentificationSource::CalendarPrior,
                        confidence: 0.92,
                        talk_time_ms: 0,
                    });
                }
            }

            // Build transcript segments and calculate talk times
            let meeting_id = format!("mtg_{}", uuid::Uuid::new_v4().simple());
            let mut segments: Vec<TranscriptSegment> = Vec::with_capacity(item.segments.len());
            let mut extra_speaker_labels: HashMap<String, (String, String, Option<String>)> =
                HashMap::new();
            let mut talk_ms_by_label: HashMap<String, u64> = HashMap::new();

            for seg in &item.segments {
                let text = seg.text.trim();
                if text.is_empty() {
                    continue;
                }
                let spk_clean = seg.speaker_name.trim();
                let spk_low = spk_clean.to_lowercase();
                let is_generic_remote = spk_clean.is_empty()
                    || matches!(
                        spk_low.as_str(),
                        "system"
                            | "them"
                            | "other"
                            | "remote"
                            | "speaker"
                            | "sprecher"
                            | "sprecher 1"
                            | "gegenüber"
                            | "interlocutor"
                    );
                let is_mic_self = seg.channel == AudioChannel::Microphone
                    || matches!(
                        spk_low.as_str(),
                        "me" | "ich" | "you" | "microphone" | "mic" | "user" | "local"
                    )
                    || spk_low == self_name_low
                    || (!self_first_low.is_empty()
                        && spk_low == self_first_low
                        && !speaker_person_map.contains_key(&spk_low));

                let (label, display_name, person_id, channel) = if is_mic_self {
                    if !participants.iter().any(|p| p.is_self) {
                        participants.push(MeetingParticipant {
                            speaker_label: "SELF".to_string(),
                            display_name: format!("{} (Ich)", self_name),
                            person_id: None,
                            email: profile.email.clone(),
                            is_self: true,
                            identification_source: IdentificationSource::MicSelf,
                            confidence: 1.0,
                            talk_time_ms: 0,
                        });
                    }
                    (
                        "SELF".to_string(),
                        self_name.clone(),
                        None,
                        AudioChannel::Microphone,
                    )
                } else if let Some((lbl, canonical, pid)) = speaker_person_map.get(&spk_low) {
                    (
                        lbl.clone(),
                        canonical.clone(),
                        pid.clone(),
                        AudioChannel::System,
                    )
                } else if is_generic_remote && remote_attendees.len() == 1 {
                    // In a 1:1 meeting, Granola's `system` / `Them` channel belongs to the sole attendee!
                    let (lbl, canonical, pid) = &remote_attendees[0];
                    (
                        lbl.clone(),
                        canonical.clone(),
                        pid.clone(),
                        AudioChannel::System,
                    )
                } else {
                    let display = if is_generic_remote {
                        if spk_low == "them" || spk_low == "other" || spk_low == "system" {
                            "Gegenüber".to_string()
                        } else {
                            "Sprecher 1".to_string()
                        }
                    } else {
                        spk_clean.to_string()
                    };
                    let key = display.to_lowercase();
                    let (lbl, canon_name, pid) = if let Some(existing) =
                        extra_speaker_labels.get(&key)
                    {
                        existing.clone()
                    } else {
                        let matched_dir_person =
                            if !is_generic_remote && !looks_like_generic_speaker_tag(&display) {
                                person_by_name.get(&key).cloned()
                            } else {
                                None
                            };
                        let next_lbl = format!("SPK_{}", extra_speaker_labels.len() + 1);
                        let (canon, pid, email, src) = if let Some(dp) = matched_dir_person {
                            linked_person_ids.insert(dp.id.clone());
                            (
                                dp.full_name,
                                Some(dp.id),
                                dp.email,
                                IdentificationSource::CalendarPrior,
                            )
                        } else {
                            (
                                display.clone(),
                                None,
                                None,
                                IdentificationSource::UnidentifiedCluster,
                            )
                        };
                        let entry = (next_lbl.clone(), canon.clone(), pid.clone());
                        extra_speaker_labels.insert(key, entry.clone());
                        participants.push(MeetingParticipant {
                            speaker_label: next_lbl,
                            display_name: canon,
                            person_id: pid,
                            email,
                            is_self: false,
                            identification_source: src,
                            confidence: 0.85,
                            talk_time_ms: 0,
                        });
                        entry
                    };
                    (lbl, canon_name, pid, AudioChannel::System)
                };

                let dur = seg.end_ms.saturating_sub(seg.start_ms).max(1_500);
                *talk_ms_by_label.entry(label.clone()).or_insert(0) += dur;

                segments.push(TranscriptSegment {
                    id: format!("seg_{}", uuid::Uuid::new_v4().simple()),
                    meeting_id: meeting_id.clone(),
                    speaker_label: label,
                    speaker_name: display_name,
                    person_id,
                    channel,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms.max(seg.start_ms + 1_000),
                    text: text.to_string(),
                    confidence: 0.94,
                });
            }

            for p in &mut participants {
                if let Some(&ms) = talk_ms_by_label.get(&p.speaker_label) {
                    p.talk_time_ms = ms;
                }
            }

            let exec_summary = if !item.executive_summary.trim().is_empty() {
                item.executive_summary.clone()
            } else {
                extract_executive_summary(&item.enhanced_markdown, &item.raw_user_notes)
            };

            let max_seg_ms = segments.iter().map(|s| s.end_ms).max();
            let ended_at = item.ended_at.or_else(|| {
                max_seg_ms
                    .filter(|&ms| ms > 0)
                    .map(|max_ms| item.started_at + chrono::Duration::milliseconds(max_ms as i64))
                    .or_else(|| Some(item.started_at + chrono::Duration::minutes(30)))
            });
            let duration_ms = ended_at
                .and_then(|e| {
                    let diff = (e - item.started_at).num_milliseconds();
                    if diff > 0 {
                        Some(diff as u64)
                    } else {
                        None
                    }
                })
                .or(max_seg_ms);

            let series_key = compute_series_key(&item.title);
            let meeting = Meeting {
                id: meeting_id.clone(),
                title: item.title.clone(),
                calendar_event_id: ext_key.clone(),
                detected_app: "Granola Import".to_string(),
                project_tag: None,
                started_at: item.started_at,
                ended_at,
                status: MeetingStatus::Completed,
                template_id: "general".to_string(),
                prep_brief: None,
                calendar_description: None,
                raw_user_notes: item.raw_user_notes.clone(),
                executive_summary: exec_summary.clone(),
                enhanced_markdown: item.enhanced_markdown.clone(),
                action_items: vec![],
                participants,
                transcript_count: segments.len(),
                screenshare_count: 0,
                folder_ids,
                series_key,
                duration_ms,
            };

            self.save_meeting(&meeting)?;
            // Single-transaction batch insert + O(log N) FTS5 indexing!
            self.insert_transcript_segments_batch(&segments)?;
            if !item.enhanced_markdown.trim().is_empty() {
                let _ = self.record_meeting_note_revision_at(
                    &meeting_id,
                    &item.enhanced_markdown,
                    &exec_summary,
                    "general",
                    "Granola Import",
                    "import",
                    Some("Aus Granola-Export importiert"),
                    item.started_at,
                )?;
            }

            if let Some(k) = ext_key {
                seen_ext_ids.insert(k);
            }
            seen_title_ts.entry(title_norm).or_default().push(ts);
            result.imported_meetings += 1;
            result.imported_segments += segments.len();
            result.imported_meeting_ids.push(meeting_id);

            let pct = (15 + ((item_idx + 1) * 83 / total_meetings.max(1))).min(98) as u8;
            on_progress(GranolaImportProgressUpdate {
                stage: "importing".into(),
                current_meeting: item_idx + 1,
                total_meetings,
                imported_meetings: result.imported_meetings,
                skipped_duplicates: result.skipped_duplicates,
                imported_segments: result.imported_segments,
                current_title: Some(item.title),
                progress_pct: pct,
                message: format!("Importiere Meeting {} / {}…", item_idx + 1, total_meetings),
            });
        }

        result.persons_linked = linked_person_ids.len();
        on_progress(GranolaImportProgressUpdate {
            stage: "done".into(),
            current_meeting: total_meetings,
            total_meetings,
            imported_meetings: result.imported_meetings,
            skipped_duplicates: result.skipped_duplicates,
            imported_segments: result.imported_segments,
            current_title: None,
            progress_pct: 100,
            message: format!(
                "{} Meeting{} erfolgreich importiert.",
                result.imported_meetings,
                if result.imported_meetings == 1 {
                    ""
                } else {
                    "s"
                }
            ),
        });
        Ok(result)
    }
}

fn looks_like_generic_speaker_tag(name: &str) -> bool {
    let low = name.trim().to_lowercase();
    low.starts_with("speaker ")
        || low.starts_with("sprecher ")
        || low.starts_with("spk_")
        || low == "them"
        || low == "other"
        || low == "gegenüber"
        || low == "system"
}

fn parse_single_text_file(
    filename: &str,
    raw_content: &str,
    folder_hint: Option<&str>,
    out: &mut Vec<ParsedGranolaMeeting>,
    warnings: &mut Vec<String>,
) {
    let content = raw_content.trim_start_matches('\u{feff}');
    if content.trim().is_empty() {
        return;
    }
    let lower = filename.to_lowercase();
    let trimmed = content.trim_start();

    if lower.ends_with(".csv") {
        let mut items = parse_granola_csv(content);
        if items.is_empty() {
            warnings.push(format!(
                "{filename}: Keine verwertbaren Zeilen im CSV erkannt."
            ));
        }
        apply_folder_hint(&mut items, folder_hint);
        out.extend(items);
    } else if lower.ends_with(".json") || trimmed.starts_with('{') || trimmed.starts_with('[') {
        match parse_granola_json(content) {
            Ok(mut items) => {
                if items.is_empty() {
                    warnings.push(format!("{filename}: Keine Meetings im JSON gefunden."));
                }
                apply_folder_hint(&mut items, folder_hint);
                out.extend(items);
            }
            Err(e) => warnings.push(format!("{filename}: JSON-Parsing fehlgeschlagen ({e})")),
        }
    } else if lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".txt") {
        if let Some(mut item) = parse_granola_markdown(filename, content) {
            if let Some(fh) = folder_hint {
                if !item.folders.iter().any(|f| f.eq_ignore_ascii_case(fh)) {
                    item.folders.push(fh.to_string());
                }
            }
            out.push(item);
        }
    } else {
        warnings.push(format!(
            "{filename}: Dateiformat übersprungen (unterstützt: .csv, .json, .md, .txt, .zip)."
        ));
    }
}

fn apply_folder_hint(items: &mut [ParsedGranolaMeeting], folder_hint: Option<&str>) {
    let Some(fh) = folder_hint else {
        return;
    };
    for item in items {
        if !item.folders.iter().any(|f| f.eq_ignore_ascii_case(fh)) {
            item.folders.push(fh.to_string());
        }
    }
}

fn folder_hint_from_zip_path(path: &str) -> Option<String> {
    let raw_parts: Vec<&str> = path
        .split(['/', '\\'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if raw_parts
        .iter()
        .any(|s| *s == "." || *s == ".." || s.contains(':'))
    {
        return None;
    }
    if raw_parts.len() < 2 {
        return None;
    }
    // Use immediate parent folder if it isn't a generic root archive folder like "granola-export"
    let parent = raw_parts[raw_parts.len() - 2];
    let low = parent.to_lowercase();
    if low.starts_with("granola") || low == "export" || low == "exports" || low == "notes" {
        return None;
    }
    Some(parent.to_string())
}

// =============================================================================
// 1. Official Granola CSV Parser (RFC-4180 multi-line quoted CSV)
// =============================================================================

fn detect_csv_delimiter(header_line: &str) -> char {
    let mut in_quotes = false;
    let mut commas = 0usize;
    let mut semis = 0usize;
    let mut tabs = 0usize;
    for ch in header_line.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes {
            if ch == ',' {
                commas += 1;
            } else if ch == ';' {
                semis += 1;
            } else if ch == '\t' {
                tabs += 1;
            }
        }
    }
    if tabs > commas && tabs > semis {
        '\t'
    } else if semis > commas {
        ';'
    } else {
        ','
    }
}

fn parse_csv_rows(input: &str) -> Vec<Vec<String>> {
    let first_line = input.lines().next().unwrap_or("");
    let delim = detect_csv_delimiter(first_line);

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == delim {
            row.push(std::mem::take(&mut field));
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            if row.iter().any(|c| !c.trim().is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            if row.iter().any(|c| !c.trim().is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else {
            field.push(ch);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|c| !c.trim().is_empty()) {
            rows.push(row);
        }
    }
    rows
}

fn strip_granola_footer(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.lines().collect();
    while let Some(last) = lines.last() {
        let t = last.trim();
        let low = t.to_lowercase();
        if t.is_empty()
            || low.contains("chat with meeting transcript:")
            || low.contains("notes.granola.ai/")
            || low.starts_with("generated by granola")
        {
            lines.pop();
        } else if t == "---" {
            // Only strip trailing divider if we already removed a Granola footer or it's at the very end
            if lines.len() < raw.lines().count() {
                lines.pop();
            } else {
                break;
            }
        } else {
            break;
        }
    }
    lines.join("\n").trim().to_string()
}

fn extract_first_markdown_heading(md: &str) -> Option<String> {
    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let clean = rest.trim().trim_matches('*').trim();
            if !clean.is_empty() && clean.len() <= 140 {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn parse_duration_hint_ms(raw: &str, col_name: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(ms) = parse_mmss_to_ms(s) {
        return Some(ms);
    }
    let cleaned = s.replace(',', ".");
    let num: f64 = cleaned.split_whitespace().next().and_then(|tok| {
        tok.trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.')
            .parse()
            .ok()
    })?;
    if num <= 0.0 {
        return None;
    }
    let low_col = col_name.to_lowercase();
    let low_val = s.to_lowercase();
    if low_col.contains("ms") || low_val.ends_with("ms") {
        Some(num as u64)
    } else if low_col.contains("min") || low_val.contains("min") || low_val.ends_with('m') {
        Some((num * 60_000.0) as u64)
    } else if low_col.contains("hour") || low_val.contains("hr") || low_val.ends_with('h') {
        Some((num * 3_600_000.0) as u64)
    } else {
        // Default: seconds if >= 120 or column says sec, otherwise if < 120 treat as seconds unless clearly minutes
        Some((num * 1_000.0) as u64)
    }
}

fn parse_granola_csv(content: &str) -> Vec<ParsedGranolaMeeting> {
    let rows = parse_csv_rows(content);
    if rows.len() < 2 {
        return Vec::new();
    }
    let headers: Vec<String> = rows[0]
        .iter()
        .map(|h| {
            h.trim()
                .trim_start_matches('\u{feff}')
                .trim_matches('"')
                .trim()
                .to_lowercase()
                .replace([' ', '-', '.', '/'], "_")
        })
        .collect();

    let find_col = |aliases: &[&str]| -> Option<usize> {
        // Check aliases in priority order so e.g. `document_title` beats generic `name`
        for alias in aliases {
            if let Some(pos) = headers.iter().position(|h| h == alias) {
                return Some(pos);
            }
        }
        None
    };

    let find_col_contains = |needle: &str, exclude: &[&str]| -> Option<usize> {
        headers
            .iter()
            .position(|h| h.contains(needle) && !exclude.iter().any(|ex| h.contains(ex)))
    };

    let idx_id = find_col(&[
        "document_id",
        "id",
        "granola_id",
        "note_id",
        "meeting_id",
        "doc_id",
    ]);
    let idx_title = find_col(&[
        "document_title",
        "title",
        "meeting_title",
        "note_title",
        "doc_title",
        "meeting_name",
        "calendar_event_title",
        "event_title",
        "calendar_title",
        "name",
        "subject",
    ])
    .or_else(|| find_col_contains("title", &["panel", "template", "job", "role"]));

    let idx_created = find_col(&[
        "document_created",
        "document_created_at",
        "meeting_date",
        "started_at",
        "start_time",
        "meeting_start",
        "start_date",
        "event_start",
        "created_at",
        "created",
        "created_date",
        "document_date",
        "date",
        "date_created",
        "timestamp",
        "datetime",
        "updated_at",
        "document_updated",
    ])
    .or_else(|| find_col_contains("created", &["by", "creator"]))
    .or_else(|| find_col_contains("date", &["updated", "end"]));

    let idx_ended = find_col(&[
        "ended_at",
        "end_time",
        "meeting_end",
        "end_date",
        "event_end",
        "document_ended",
    ]);
    let idx_duration = find_col(&[
        "duration",
        "duration_seconds",
        "duration_secs",
        "duration_minutes",
        "duration_mins",
        "duration_ms",
        "meeting_duration",
        "length",
    ]);
    let idx_notes = find_col(&[
        "my_notes",
        "raw_notes",
        "user_notes",
        "notes_markdown",
        "notes_plain",
        "private_notes",
        "personal_notes",
        "document_notes",
        "manual_notes",
        "human_notes",
        "notes_content",
        "my_note",
        "notes",
    ]);
    let idx_summary = find_col(&[
        "summary",
        "document_summary",
        "note_summary",
        "enhanced_notes",
        "enhanced_markdown",
        "enhanced_summary",
        "ai_notes",
        "ai_summary",
        "ai_summary_markdown",
        "panel_content",
        "generated_notes",
        "overview",
        "content",
        "markdown",
        "body",
    ])
    .or_else(|| find_col_contains("summary", &[]))
    .or_else(|| find_col_contains("enhanced", &[]));

    let idx_transcript = find_col(&[
        "transcript",
        "document_transcript",
        "full_transcript",
        "meeting_transcript",
        "utterances",
        "transcript_text",
        "raw_transcript",
        "transcription",
        "captions",
    ])
    .or_else(|| find_col_contains("transcript", &[]));

    let idx_attendees = find_col(&[
        "attendees",
        "meeting_attendees",
        "calendar_attendees",
        "participants",
        "people",
        "invitees",
        "attendee_emails",
        "attendee_names",
        "guests",
        "members",
        "speakers",
    ])
    .or_else(|| find_col_contains("attendee", &[]))
    .or_else(|| find_col_contains("participant", &[]))
    .or_else(|| find_col_contains("people", &[]));

    let idx_creator = find_col(&["creator", "organizer", "owner", "host", "created_by"]);
    let idx_folders = find_col(&[
        "folders",
        "folder",
        "folder_names",
        "lists",
        "document_lists",
        "list_names",
        "tags",
        "labels",
        "categories",
        "workspace",
        "workspace_name",
        "collection",
    ]);

    let mut out: Vec<ParsedGranolaMeeting> = Vec::new();
    let mut index_by_ext_id: HashMap<String, usize> = HashMap::new();

    for (row_idx, row) in rows.iter().skip(1).enumerate() {
        let get = |opt: Option<usize>| -> String {
            opt.and_then(|i| row.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };

        let raw_notes = strip_granola_footer(&normalize_maybe_html_or_prosemirror(&get(idx_notes)));
        let enhanced =
            strip_granola_footer(&normalize_maybe_html_or_prosemirror(&get(idx_summary)));
        let transcript_raw = get(idx_transcript);
        let raw_title = get(idx_title);

        if raw_notes.is_empty()
            && enhanced.is_empty()
            && transcript_raw.is_empty()
            && raw_title.is_empty()
        {
            continue;
        }

        let title = if !raw_title.is_empty() {
            raw_title
        } else {
            extract_first_markdown_heading(&enhanced)
                .or_else(|| extract_first_markdown_heading(&raw_notes))
                .unwrap_or_else(|| format!("Granola Meeting #{}", row_idx + 1))
        };

        let (segments, first_utterance_dt) = parse_transcript_with_origin_dt(&transcript_raw);
        let started_at = parse_flexible_datetime(&get(idx_created))
            .or(first_utterance_dt)
            .unwrap_or_else(Utc::now);

        let mut ended_at = parse_flexible_datetime(&get(idx_ended));
        if ended_at.is_none() {
            if let Some(d_idx) = idx_duration {
                if let Some(dur_ms) = parse_duration_hint_ms(&get(Some(d_idx)), &headers[d_idx]) {
                    ended_at = Some(started_at + chrono::Duration::milliseconds(dur_ms as i64));
                }
            }
        }

        let ext_id = {
            let raw = get(idx_id);
            if raw.is_empty() {
                None
            } else {
                Some(raw)
            }
        };

        let mut attendees = parse_attendees_string(&get(idx_attendees));
        if let Some(creator_col) = idx_creator {
            attendees.extend(parse_attendees_string(&get(Some(creator_col))));
        }
        dedup_attendees(&mut attendees);

        let folders = parse_folder_list_string(&get(idx_folders));

        let parsed_meeting = ParsedGranolaMeeting {
            external_id: ext_id.clone(),
            title,
            started_at,
            ended_at,
            raw_user_notes: raw_notes,
            enhanced_markdown: enhanced,
            executive_summary: String::new(),
            attendees,
            folders,
            segments,
        };

        // For duplicate document_id rows in the same CSV, the last occurrence wins
        if let Some(ref eid) = ext_id {
            if let Some(&prev_pos) = index_by_ext_id.get(eid) {
                out[prev_pos] = parsed_meeting;
                continue;
            }
            index_by_ext_id.insert(eid.clone(), out.len());
        }
        out.push(parsed_meeting);
    }
    out
}

// =============================================================================
// 2. Granola JSON & Desktop `cache-v3.json` / `cache-v4.json` Parser
// =============================================================================

fn parse_granola_json(content: &str) -> Result<Vec<ParsedGranolaMeeting>> {
    let root: Value = serde_json::from_str(content)?;

    // Case A: Granola desktop cache-v3.json / cache-v4.json (double-encoded `"cache"` string)
    let state_opt: Option<Value> =
        if let Some(cache_str) = root.get("cache").and_then(|v| v.as_str()) {
            serde_json::from_str::<Value>(cache_str)
                .ok()
                .and_then(|inner| inner.get("state").cloned().or(Some(inner)))
        } else if let Some(cache_obj) = root.get("cache").and_then(|v| v.as_object()) {
            cache_obj
                .get("state")
                .cloned()
                .or_else(|| Some(Value::Object(cache_obj.clone())))
        } else if root.get("state").is_some() {
            root.get("state").cloned()
        } else {
            None
        };

    if let Some(state) = state_opt {
        if let Some(docs_val) = state.get("documents") {
            return Ok(parse_granola_cache_state(&state, docs_val));
        }
    }

    // Case B: Direct `{ "documents": [...] / {...} }` or `{ "meetings": [...] }`
    if let Some(docs_val) = root.get("documents").or_else(|| root.get("meetings")) {
        return Ok(parse_granola_cache_state(&root, docs_val));
    }

    // Case C: Array of meeting JSON objects
    if let Some(arr) = root.as_array() {
        let mut out = Vec::new();
        for item in arr {
            if let Some(m) = parse_single_granola_json_doc(item, None, None, &HashMap::new()) {
                out.push(m);
            }
        }
        return Ok(out);
    }

    // Case D: Single meeting JSON object
    if root.is_object() {
        if let Some(m) = parse_single_granola_json_doc(&root, None, None, &HashMap::new()) {
            return Ok(vec![m]);
        }
    }

    Ok(Vec::new())
}

fn parse_granola_cache_state(state: &Value, docs_val: &Value) -> Vec<ParsedGranolaMeeting> {
    let transcripts_map = state.get("transcripts").and_then(|v| v.as_object());
    let panels_map = state.get("documentPanels").and_then(|v| v.as_object());

    // Map doc_id -> folder names from `documentLists` + `documentListsMetadata`
    let mut doc_folders: HashMap<String, Vec<String>> = HashMap::new();
    let list_meta = state
        .get("documentListsMetadata")
        .and_then(|v| v.as_object());
    if let Some(lists) = state.get("documentLists").and_then(|v| v.as_object()) {
        for (list_id, doc_ids_val) in lists {
            let folder_name = list_meta
                .and_then(|m| m.get(list_id))
                .and_then(|meta| {
                    meta.get("title")
                        .or_else(|| meta.get("name"))
                        .and_then(|v| v.as_str())
                })
                .unwrap_or(list_id)
                .trim()
                .to_string();
            if folder_name.is_empty() {
                continue;
            }
            if let Some(arr) = doc_ids_val.as_array() {
                for did in arr.iter().filter_map(|v| v.as_str()) {
                    doc_folders
                        .entry(did.to_string())
                        .or_default()
                        .push(folder_name.clone());
                }
            }
        }
    }

    let mut out = Vec::new();
    if let Some(docs_obj) = docs_val.as_object() {
        for (doc_id, doc) in docs_obj {
            if doc.get("deleted_at").map(|v| !v.is_null()).unwrap_or(false) {
                continue;
            }
            let tr = transcripts_map.and_then(|m| m.get(doc_id));
            let pn = panels_map.and_then(|m| m.get(doc_id));
            if let Some(mut m) = parse_single_granola_json_doc(doc, tr, pn, &doc_folders) {
                if m.external_id.is_none() {
                    m.external_id = Some(doc_id.clone());
                }
                if let Some(flist) = doc_folders.get(doc_id) {
                    for f in flist {
                        if !m.folders.iter().any(|x| x.eq_ignore_ascii_case(f)) {
                            m.folders.push(f.clone());
                        }
                    }
                }
                out.push(m);
            }
        }
    } else if let Some(docs_arr) = docs_val.as_array() {
        for doc in docs_arr {
            let doc_id = doc.get("id").and_then(|v| v.as_str());
            let tr = doc_id.and_then(|id| transcripts_map.and_then(|m| m.get(id)));
            let pn = doc_id.and_then(|id| panels_map.and_then(|m| m.get(id)));
            if let Some(m) = parse_single_granola_json_doc(doc, tr, pn, &doc_folders) {
                out.push(m);
            }
        }
    }
    out
}

fn parse_json_datetime_val(val: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = val.as_str() {
        return parse_flexible_datetime(s);
    }
    if let Some(n) = val.as_i64() {
        return parse_unix_timestamp_num(n);
    }
    if let Some(f) = val.as_f64() {
        if f.is_finite() {
            return parse_unix_timestamp_num(f as i64);
        }
    }
    None
}

fn parse_single_granola_json_doc(
    doc: &Value,
    external_transcript: Option<&Value>,
    external_panels: Option<&Value>,
    doc_folders: &HashMap<String, Vec<String>>,
) -> Option<ParsedGranolaMeeting> {
    let ext_id = doc
        .get("id")
        .or_else(|| doc.get("document_id"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // User raw notes: notes_markdown -> notes (ProseMirror or string) -> notes_plain
    let raw_user_notes = strip_granola_footer(
        &doc.get("notes_markdown")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .or_else(|| doc.get("notes").map(extract_rich_content_to_markdown))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                doc.get("notes_plain")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
            })
            .unwrap_or_default(),
    );

    // Enhanced AI notes: last_viewed_panel -> external documentPanels -> summary/enhanced_notes/overview
    let mut enhanced_markdown = String::new();
    if let Some(panel) = doc.get("last_viewed_panel") {
        let from_content = panel
            .get("content")
            .map(extract_rich_content_to_markdown)
            .unwrap_or_default();
        let from_orig = panel
            .get("original_content")
            .and_then(|v| v.as_str())
            .map(normalize_maybe_html_or_prosemirror)
            .unwrap_or_default();
        enhanced_markdown = if !from_content.is_empty() {
            from_content
        } else {
            from_orig
        };
    }
    if enhanced_markdown.is_empty() {
        if let Some(panels) = external_panels.and_then(|v| v.as_object()) {
            for panel in panels.values() {
                let candidate = panel
                    .get("content")
                    .map(extract_rich_content_to_markdown)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        panel
                            .get("original_content")
                            .and_then(|v| v.as_str())
                            .map(normalize_maybe_html_or_prosemirror)
                    })
                    .unwrap_or_default();
                if !candidate.is_empty() {
                    enhanced_markdown = candidate;
                    break;
                }
            }
        }
    }
    if enhanced_markdown.is_empty() {
        for key in [
            "enhanced_notes",
            "enhanced_markdown",
            "ai_notes",
            "summary",
            "document_summary",
            "overview",
        ] {
            if let Some(val) = doc.get(key) {
                let md = extract_rich_content_to_markdown(val);
                if !md.is_empty() {
                    enhanced_markdown = md;
                    break;
                }
            }
        }
    }
    enhanced_markdown = strip_granola_footer(&enhanced_markdown);

    let title = doc
        .get("title")
        .or_else(|| doc.get("document_title"))
        .or_else(|| doc.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            doc.get("google_calendar_event")
                .and_then(|ev| ev.get("summary").or_else(|| ev.get("title")))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            doc.get("calendar_event")
                .and_then(|ev| ev.get("title").or_else(|| ev.get("summary")))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| extract_first_markdown_heading(&enhanced_markdown))
        .or_else(|| extract_first_markdown_heading(&raw_user_notes))
        .unwrap_or_else(|| "Granola Meeting".to_string());

    // Transcript from external cache map OR inline `transcript` / `utterances`
    let tr_val = external_transcript
        .or_else(|| doc.get("transcript"))
        .or_else(|| doc.get("utterances"));
    let (segments, first_utt_dt) = tr_val
        .map(parse_json_transcript_value_with_origin)
        .unwrap_or_default();

    // Prefer actual calendar meeting start time when available, then explicit start/created timestamps
    let cal_start = doc
        .get("google_calendar_event")
        .or_else(|| doc.get("calendar_event"))
        .and_then(|ev| ev.get("start"))
        .and_then(|s| s.get("dateTime").or_else(|| s.get("date")).or(Some(s)))
        .and_then(parse_json_datetime_val);

    let started_at = cal_start
        .or_else(|| {
            for key in [
                "started_at",
                "meeting_date",
                "document_created",
                "created_at",
                "date",
                "updated_at",
            ] {
                if let Some(dt) = doc.get(key).and_then(parse_json_datetime_val) {
                    return Some(dt);
                }
            }
            None
        })
        .or(first_utt_dt)
        .unwrap_or_else(Utc::now);

    let ended_at = doc
        .get("ended_at")
        .or_else(|| {
            doc.get("google_calendar_event")
                .or_else(|| doc.get("calendar_event"))
                .and_then(|ev| ev.get("end"))
                .and_then(|s| s.get("dateTime").or_else(|| s.get("date")).or(Some(s)))
        })
        .and_then(parse_json_datetime_val)
        .or_else(|| {
            doc.get("duration_seconds")
                .or_else(|| doc.get("duration"))
                .and_then(|v| v.as_f64())
                .filter(|&d| d > 0.0)
                .map(|secs| started_at + chrono::Duration::milliseconds((secs * 1000.0) as i64))
        });

    // Attendees from `people` (object or array), `attendees`, `participants`, `google_calendar_event`
    let mut attendees = Vec::new();
    if let Some(people) = doc.get("people") {
        if let Some(arr) = people.as_array() {
            for a in arr {
                push_json_attendee(&mut attendees, a);
            }
        } else {
            if let Some(creator) = people.get("creator") {
                push_json_attendee(&mut attendees, creator);
            }
            if let Some(arr) = people.get("attendees").and_then(|v| v.as_array()) {
                for a in arr {
                    push_json_attendee(&mut attendees, a);
                }
            }
        }
    }
    for key in ["attendees", "participants"] {
        if let Some(val) = doc.get(key) {
            if let Some(arr) = val.as_array() {
                for a in arr {
                    push_json_attendee(&mut attendees, a);
                }
            } else if let Some(s) = val.as_str() {
                attendees.extend(parse_attendees_string(s));
            }
        }
    }
    for cal_key in ["google_calendar_event", "calendar_event"] {
        if let Some(ev) = doc.get(cal_key) {
            if let Some(org) = ev.get("organizer") {
                push_json_attendee(&mut attendees, org);
            }
            if let Some(cr) = ev.get("creator") {
                push_json_attendee(&mut attendees, cr);
            }
            if let Some(arr) = ev.get("attendees").and_then(|v| v.as_array()) {
                for a in arr {
                    push_json_attendee(&mut attendees, a);
                }
            }
        }
    }
    dedup_attendees(&mut attendees);

    // Folders / tags
    let mut folders: Vec<String> = Vec::new();
    if let Some(ref id) = ext_id {
        if let Some(fl) = doc_folders.get(id) {
            folders.extend(fl.iter().cloned());
        }
    }
    for key in ["folders", "folder", "lists", "tags"] {
        if let Some(val) = doc.get(key) {
            if let Some(arr) = val.as_array() {
                for f in arr.iter().filter_map(|v| {
                    v.as_str().or_else(|| {
                        v.get("title")
                            .or_else(|| v.get("name"))
                            .and_then(|n| n.as_str())
                    })
                }) {
                    let clean = f.trim();
                    if !clean.is_empty() && !folders.iter().any(|x| x.eq_ignore_ascii_case(clean)) {
                        folders.push(clean.to_string());
                    }
                }
            } else if let Some(s) = val.as_str() {
                for f in parse_folder_list_string(s) {
                    if !folders.iter().any(|x| x.eq_ignore_ascii_case(&f)) {
                        folders.push(f);
                    }
                }
            }
        }
    }

    if raw_user_notes.is_empty() && enhanced_markdown.is_empty() && segments.is_empty() {
        return None;
    }

    Some(ParsedGranolaMeeting {
        external_id: ext_id,
        title,
        started_at,
        ended_at,
        raw_user_notes,
        enhanced_markdown,
        executive_summary: String::new(),
        attendees,
        folders,
        segments,
    })
}

fn push_json_attendee(out: &mut Vec<ParsedAttendee>, val: &Value) {
    if let Some(s) = val.as_str() {
        out.extend(parse_attendees_string(s));
        return;
    }
    if val
        .get("resource")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return;
    }
    let email = val
        .get("email")
        .or_else(|| val.get("address"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| s.contains('@'));

    // Skip Google Calendar conference room resources
    if let Some(ref em) = email {
        let low = em.to_lowercase();
        if low.ends_with("@resource.calendar.google.com")
            || low.ends_with("@group.calendar.google.com")
        {
            return;
        }
    }

    let details_person = val.get("details").and_then(|d| d.get("person"));
    let composed_given_family = details_person.and_then(|p| p.get("name")).and_then(|n| {
        let given = n
            .get("givenName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let family = n
            .get("familyName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let full = format!("{given} {family}").trim().to_string();
        if full.is_empty() {
            None
        } else {
            Some(full)
        }
    });

    let name = val
        .get("name")
        .or_else(|| val.get("displayName"))
        .or_else(|| val.get("fullName"))
        .or_else(|| val.get("full_name"))
        .or_else(|| {
            details_person
                .and_then(|p| p.get("name"))
                .and_then(|n| n.get("fullName"))
        })
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.contains('@'))
        .or(composed_given_family)
        .or_else(|| {
            val.get("name")
                .or_else(|| val.get("displayName"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| email.as_deref().map(derive_name_from_email));

    let company = val
        .get("company")
        .and_then(|v| {
            v.as_str()
                .or_else(|| v.get("name").and_then(|n| n.as_str()))
        })
        .or_else(|| {
            val.get("details")
                .and_then(|d| d.get("company"))
                .and_then(|c| c.get("name"))
                .and_then(|v| v.as_str())
        })
        .or_else(|| {
            details_person
                .and_then(|p| p.get("employment"))
                .and_then(|e| e.get("name"))
                .and_then(|v| v.as_str())
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let role = val
        .get("role")
        .or_else(|| val.get("title"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            details_person
                .and_then(|p| p.get("employment"))
                .and_then(|e| e.get("title"))
                .and_then(|v| v.as_str())
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(n) = name {
        out.push(ParsedAttendee {
            name: n,
            email,
            company,
            role,
        });
    }
}

fn dedup_attendees(list: &mut Vec<ParsedAttendee>) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<ParsedAttendee> = Vec::with_capacity(list.len());
    for att in list.drain(..) {
        let key = att
            .email
            .as_deref()
            .map(|e| e.trim().to_lowercase())
            .unwrap_or_else(|| att.name.trim().to_lowercase());
        if let Some(&idx) = seen.get(&key) {
            // Merge richer metadata (e.g. full name, company, role) into existing entry
            let existing = &mut merged[idx];
            if existing.name.contains('@') && !att.name.contains('@') {
                existing.name = att.name;
            }
            if existing.email.is_none() && att.email.is_some() {
                existing.email = att.email;
            }
            if existing.company.is_none() && att.company.is_some() {
                existing.company = att.company;
            }
            if existing.role.is_none() && att.role.is_some() {
                existing.role = att.role;
            }
        } else {
            seen.insert(key, merged.len());
            merged.push(att);
        }
    }
    *list = merged;
}

fn parse_json_transcript_value_with_origin(
    val: &Value,
) -> (Vec<ParsedSegment>, Option<DateTime<Utc>>) {
    if let Some(s) = val.as_str() {
        return parse_transcript_with_origin_dt(s);
    }

    let items_vec: Vec<&Value> = if let Some(arr) = val.as_array() {
        arr.iter().collect()
    } else if let Some(obj) = val.as_object() {
        if let Some(arr) = obj
            .get("utterances")
            .or_else(|| obj.get("segments"))
            .or_else(|| obj.get("transcript"))
            .or_else(|| obj.get("entries"))
            .and_then(|v| v.as_array())
        {
            arr.iter().collect()
        } else {
            // Granola sometimes stores transcript chunks as an object map `{ chunk_id: { text, start_timestamp, ... } }`
            let mut vals: Vec<&Value> = obj.values().filter(|v| v.is_object()).collect();
            vals.sort_by_key(|v| {
                v.get("start_timestamp")
                    .or_else(|| v.get("start_time"))
                    .and_then(parse_json_datetime_val)
                    .map(|dt| dt.timestamp_millis())
                    .or_else(|| v.get("start_ms").and_then(|x| x.as_i64()))
                    .unwrap_or(0)
            });
            vals
        }
    } else {
        return (Vec::new(), None);
    };

    let mut out = Vec::new();
    let mut base_epoch_ms: Option<i64> = None;
    let mut first_dt: Option<DateTime<Utc>> = None;
    let mut fallback_cursor_ms = 0u64;

    for item in items_vec {
        let text = item
            .get("text")
            .or_else(|| item.get("content"))
            .or_else(|| item.get("utterance"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .unwrap_or("");
        if text.is_empty() {
            continue;
        }
        let source = item
            .get("source")
            .or_else(|| item.get("channel"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();

        let explicit_speaker = item
            .get("speaker")
            .or_else(|| item.get("speaker_name"))
            .or_else(|| item.get("speaker_label"))
            .or_else(|| item.get("participant"))
            .or_else(|| item.get("user"))
            .or_else(|| item.get("author"))
            .or_else(|| item.get("name"))
            .and_then(|v| {
                v.as_str()
                    .or_else(|| v.get("name").and_then(|n| n.as_str()))
                    .or_else(|| v.get("displayName").and_then(|n| n.as_str()))
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("speaker_id")
                    .and_then(|v| {
                        v.as_str()
                            .map(|s| s.to_string())
                            .or_else(|| v.as_i64().map(|n| format!("Sprecher {}", n + 1)))
                    })
                    .filter(|s| !s.is_empty())
            });

        let spk_low = explicit_speaker.as_deref().unwrap_or("").to_lowercase();
        let channel = if matches!(
            source.as_str(),
            "microphone" | "mic" | "me" | "local" | "user"
        ) || matches!(
            spk_low.as_str(),
            "me" | "ich" | "you" | "microphone" | "mic"
        ) {
            AudioChannel::Microphone
        } else {
            AudioChannel::System
        };

        let speaker_name = explicit_speaker.unwrap_or_else(|| {
            if channel == AudioChannel::Microphone {
                "Ich".to_string()
            } else {
                "system".to_string()
            }
        });

        let start_dt = item
            .get("start_timestamp")
            .or_else(|| item.get("start_time"))
            .or_else(|| item.get("timestamp"))
            .and_then(parse_json_datetime_val);
        let end_dt = item
            .get("end_timestamp")
            .or_else(|| item.get("end_time"))
            .and_then(parse_json_datetime_val);

        if first_dt.is_none() {
            first_dt = start_dt;
        }

        let (start_ms, end_ms) = if let Some(st_dt) = start_dt {
            let st = st_dt.timestamp_millis();
            let base = *base_epoch_ms.get_or_insert(st);
            let s_rel = (st - base).max(0) as u64;
            let e_rel = end_dt
                .map(|et| (et.timestamp_millis() - base).max(0) as u64)
                .unwrap_or(s_rel + 3_000)
                .max(s_rel + 1_000);
            fallback_cursor_ms = e_rel;
            (s_rel, e_rel)
        } else if let Some(s_num) = item
            .get("start_ms")
            .or_else(|| item.get("offset_ms"))
            .and_then(|v| v.as_u64())
        {
            let e_num = item
                .get("end_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(s_num + 3_000)
                .max(s_num + 1_000);
            fallback_cursor_ms = e_num;
            (s_num, e_num)
        } else if let Some(s_secs) = item.get("start").and_then(|v| v.as_f64()) {
            let s_num = (s_secs.max(0.0) * 1000.0) as u64;
            let e_num = item
                .get("end")
                .and_then(|v| v.as_f64())
                .map(|e| (e.max(0.0) * 1000.0) as u64)
                .unwrap_or(s_num + 3_000)
                .max(s_num + 1_000);
            fallback_cursor_ms = e_num;
            (s_num, e_num)
        } else {
            let s = fallback_cursor_ms;
            let dur = ((text.split_whitespace().count() as u64) * 420).clamp(2_000, 15_000);
            fallback_cursor_ms += dur;
            (s, s + dur)
        };

        out.push(ParsedSegment {
            speaker_name,
            channel,
            start_ms,
            end_ms,
            text: text.to_string(),
        });
    }
    (out, first_dt)
}

/// Converts a Granola ProseMirror JSON node tree, HTML string, or plain string into clean Markdown.
fn extract_rich_content_to_markdown(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return normalize_maybe_html_or_prosemirror(s);
    }
    if val.is_object() {
        let mut buf = String::new();
        render_prosemirror_node(val, &mut buf, 0, None);
        return buf.trim().to_string();
    }
    String::new()
}

fn render_prosemirror_node(
    node: &Value,
    out: &mut String,
    indent: usize,
    ordered_idx: Option<usize>,
) {
    let ntype = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let children = node.get("content").and_then(|v| v.as_array());

    match ntype {
        "doc" => {
            if let Some(ch) = children {
                for c in ch {
                    render_prosemirror_node(c, out, 0, None);
                }
            }
        }
        "heading" => {
            let level = node
                .get("attrs")
                .and_then(|a| a.get("level"))
                .and_then(|v| v.as_u64())
                .unwrap_or(2)
                .clamp(1, 6) as usize;
            if !out.is_empty() && !out.ends_with("\n\n") {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push('\n');
            }
            for _ in 0..level {
                out.push('#');
            }
            out.push(' ');
            if let Some(ch) = children {
                for c in ch {
                    render_prosemirror_inline(c, out);
                }
            }
            out.push_str("\n\n");
        }
        "paragraph" => {
            let mut line = String::new();
            if let Some(ch) = children {
                for c in ch {
                    render_prosemirror_inline(c, &mut line);
                }
            }
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if indent == 0 {
                    out.push_str(trimmed);
                    out.push_str("\n\n");
                } else {
                    out.push_str(trimmed);
                    out.push('\n');
                }
            }
        }
        "bulletList" => {
            if let Some(ch) = children {
                for c in ch {
                    render_prosemirror_node(c, out, indent + 1, None);
                }
            }
            if indent == 0 && !out.ends_with("\n\n") {
                out.push('\n');
            }
        }
        "orderedList" => {
            if let Some(ch) = children {
                for (i, c) in ch.iter().enumerate() {
                    render_prosemirror_node(c, out, indent + 1, Some(i + 1));
                }
            }
            if indent == 0 && !out.ends_with("\n\n") {
                out.push('\n');
            }
        }
        "listItem" => {
            let pad = "  ".repeat(indent.saturating_sub(1));
            let bullet = match ordered_idx {
                Some(n) => format!("{pad}{n}. "),
                None => format!("{pad}- "),
            };
            let mut first = true;
            if let Some(ch) = children {
                for c in ch {
                    let ctype = c.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if ctype == "paragraph" && first {
                        first = false;
                        out.push_str(&bullet);
                        if let Some(inlines) = c.get("content").and_then(|v| v.as_array()) {
                            for inl in inlines {
                                render_prosemirror_inline(inl, out);
                            }
                        }
                        out.push('\n');
                    } else {
                        render_prosemirror_node(c, out, indent, None);
                    }
                }
            }
        }
        "blockquote" => {
            let mut inner = String::new();
            if let Some(ch) = children {
                for c in ch {
                    render_prosemirror_node(c, &mut inner, 0, None);
                }
            }
            for line in inner.trim().lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        "codeBlock" => {
            out.push_str("```\n");
            if let Some(ch) = children {
                for c in ch {
                    if let Some(t) = c.get("text").and_then(|v| v.as_str()) {
                        out.push_str(t);
                    }
                }
            }
            out.push_str("\n```\n\n");
        }
        "horizontalRule" => {
            out.push_str("---\n\n");
        }
        _ => {
            if let Some(ch) = children {
                for c in ch {
                    render_prosemirror_node(c, out, indent, None);
                }
            } else {
                render_prosemirror_inline(node, out);
            }
        }
    }
}

fn render_prosemirror_inline(node: &Value, out: &mut String) {
    let ntype = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ntype == "hardBreak" {
        out.push('\n');
        return;
    }
    let Some(text) = node.get("text").and_then(|v| v.as_str()) else {
        if let Some(ch) = node.get("content").and_then(|v| v.as_array()) {
            for c in ch {
                render_prosemirror_inline(c, out);
            }
        }
        return;
    };
    let mut rendered = text.to_string();
    if let Some(marks) = node.get("marks").and_then(|v| v.as_array()) {
        for m in marks {
            match m.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                "bold" | "strong" => rendered = format!("**{rendered}**"),
                "italic" | "em" => rendered = format!("*{rendered}*"),
                "code" => rendered = format!("`{rendered}`"),
                "strike" => rendered = format!("~~{rendered}~~"),
                "link" => {
                    if let Some(href) = m
                        .get("attrs")
                        .and_then(|a| a.get("href"))
                        .and_then(|v| v.as_str())
                    {
                        rendered = format!("[{rendered}]({href})");
                    }
                }
                _ => {}
            }
        }
    }
    out.push_str(&rendered);
}

fn normalize_maybe_html_or_prosemirror(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Check if stringified ProseMirror JSON
    if trimmed.starts_with('{') && trimmed.contains("\"type\"") {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let md = extract_rich_content_to_markdown(&val);
            if !md.is_empty() {
                return md;
            }
        }
    }
    // Lightweight HTML -> Markdown conversion for Granola panel original_content
    if trimmed.contains("<p")
        || trimmed.contains("<li")
        || trimmed.contains("<h1")
        || trimmed.contains("<h2")
        || trimmed.contains("<h3")
    {
        return simple_html_to_markdown(trimmed);
    }
    trimmed.to_string()
}

fn simple_html_to_markdown(html: &str) -> String {
    let s = html
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("<h1>", "\n# ")
        .replace("</h1>", "\n\n")
        .replace("<h2>", "\n## ")
        .replace("</h2>", "\n\n")
        .replace("<h3>", "\n### ")
        .replace("</h3>", "\n\n")
        .replace("<li>", "\n- ")
        .replace("</li>", "")
        .replace("<p>", "")
        .replace("</p>", "\n\n")
        .replace("<strong>", "**")
        .replace("</strong>", "**")
        .replace("<b>", "**")
        .replace("</b>", "**")
        .replace("<em>", "*")
        .replace("</em>", "*")
        .replace("<i>", "*")
        .replace("</i>", "*");

    // Strip any remaining HTML tags `<...>` BEFORE decoding HTML entities so encoded
    // angle brackets (`&lt;` / `&gt;`) in math or text are preserved intact.
    let mut stripped = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            stripped.push(ch);
        }
    }

    let out = stripped
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    // Collapse excess blank lines
    let mut cleaned_lines: Vec<&str> = Vec::new();
    let mut blank_run = 0usize;
    for line in out.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                cleaned_lines.push("");
            }
        } else {
            blank_run = 0;
            cleaned_lines.push(line.trim_end());
        }
    }
    cleaned_lines.join("\n").trim().to_string()
}

// =============================================================================
// 3. Granola Markdown (`.md` / `.txt`) Parser with YAML Frontmatter
// =============================================================================

fn parse_granola_markdown(filename: &str, content: &str) -> Option<ParsedGranolaMeeting> {
    let mut frontmatter: HashMap<String, String> = HashMap::new();
    let mut list_fields: HashMap<String, Vec<String>> = HashMap::new();
    let mut body = content;

    // Parse YAML frontmatter if present (`--- ... ---`)
    if let Some(rest) = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))
    {
        if let Some(end_idx) = rest.find("\n---") {
            let fm_block = &rest[..end_idx];
            let after_fence = &rest[end_idx + 4..];
            body = after_fence
                .strip_prefix("\r\n")
                .or_else(|| after_fence.strip_prefix('\n'))
                .unwrap_or(after_fence);

            let mut current_list_key: Option<String> = None;
            for line in fm_block.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some(item) = trimmed.strip_prefix("- ") {
                    if let Some(ref k) = current_list_key {
                        list_fields
                            .entry(k.clone())
                            .or_default()
                            .push(strip_yaml_quotes(item));
                    }
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    let key = k.trim().to_lowercase();
                    let val = v.trim();
                    if val.is_empty() {
                        current_list_key = Some(key);
                    } else {
                        current_list_key = None;
                        if val.starts_with('[') && val.ends_with(']') {
                            let items: Vec<String> = val[1..val.len() - 1]
                                .split(',')
                                .map(strip_yaml_quotes)
                                .filter(|s| !s.is_empty())
                                .collect();
                            list_fields.insert(key, items);
                        } else {
                            frontmatter.insert(key, strip_yaml_quotes(val));
                        }
                    }
                }
            }
        }
    }

    let mut title = frontmatter
        .get("title")
        .or_else(|| frontmatter.get("name"))
        .cloned()
        .unwrap_or_default();

    let ext_id = frontmatter
        .get("granola_id")
        .or_else(|| frontmatter.get("id"))
        .or_else(|| frontmatter.get("document_id"))
        .cloned();

    let started_at = frontmatter
        .get("date")
        .or_else(|| frontmatter.get("created_at"))
        .or_else(|| frontmatter.get("created"))
        .or_else(|| frontmatter.get("started_at"))
        .and_then(|s| parse_flexible_datetime(s))
        .unwrap_or_else(Utc::now);

    let mut attendees = Vec::new();
    for key in ["attendees", "participants", "people"] {
        if let Some(items) = list_fields.get(key) {
            for item in items {
                attendees.extend(parse_attendees_string(item));
            }
        }
        if let Some(val) = frontmatter.get(key) {
            attendees.extend(parse_attendees_string(val));
        }
    }
    dedup_attendees(&mut attendees);

    let mut folders = Vec::new();
    for key in ["folders", "folder", "lists", "tags"] {
        if let Some(items) = list_fields.get(key) {
            for item in items {
                if !item.is_empty()
                    && !folders
                        .iter()
                        .any(|f: &String| f.eq_ignore_ascii_case(item))
                {
                    folders.push(item.clone());
                }
            }
        }
        if let Some(val) = frontmatter.get(key) {
            for f in parse_folder_list_string(val) {
                if !folders.iter().any(|x| x.eq_ignore_ascii_case(&f)) {
                    folders.push(f);
                }
            }
        }
    }

    // Split Markdown body into Enhanced Notes, Raw User Notes, and Transcript sections
    enum SectionKind {
        Enhanced,
        UserNotes,
        Transcript,
    }
    let mut mode = SectionKind::Enhanced;
    let mut enhanced_lines: Vec<String> = Vec::new();
    let mut user_note_lines: Vec<String> = Vec::new();
    let mut transcript_lines: Vec<String> = Vec::new();

    for line in body.lines() {
        let trimmed = line.trim();
        if title.is_empty() && trimmed.starts_with("# ") {
            title = trimmed[2..].trim().to_string();
            continue;
        }
        if trimmed.starts_with("## ") || trimmed.starts_with("# ") {
            let heading = trimmed.trim_start_matches('#').trim().to_lowercase();
            if heading.contains("transcript") || heading.contains("transkript") {
                mode = SectionKind::Transcript;
                continue;
            }
            if heading == "my notes"
                || heading == "user notes"
                || heading == "personal notes"
                || heading == "raw notes"
                || heading == "eigene notizen"
                || heading == "notes"
            {
                mode = SectionKind::UserNotes;
                continue;
            }
            if heading.contains("summary")
                || heading.contains("enhanced")
                || heading.contains("ai notes")
                || heading.contains("meeting notes")
                || heading.contains("zusammenfassung")
            {
                mode = SectionKind::Enhanced;
                continue;
            }
        }
        match mode {
            SectionKind::Enhanced => enhanced_lines.push(line.to_string()),
            SectionKind::UserNotes => user_note_lines.push(line.to_string()),
            SectionKind::Transcript => transcript_lines.push(line.to_string()),
        }
    }

    if title.is_empty() {
        let stem = std::path::Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Granola Meeting")
            .replace(['_', '-'], " ");
        title = stem.trim().to_string();
    }

    let enhanced_markdown = enhanced_lines.join("\n").trim().to_string();
    let raw_user_notes = user_note_lines.join("\n").trim().to_string();
    let segments = parse_transcript_text(&transcript_lines.join("\n"));

    if enhanced_markdown.is_empty() && raw_user_notes.is_empty() && segments.is_empty() {
        return None;
    }

    Some(ParsedGranolaMeeting {
        external_id: ext_id,
        title,
        started_at,
        ended_at: None,
        raw_user_notes,
        enhanced_markdown,
        executive_summary: String::new(),
        attendees,
        folders,
        segments,
    })
}

fn strip_yaml_quotes(s: &str) -> String {
    let t = s.trim();
    if ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
        && t.len() >= 2
    {
        return t[1..t.len() - 1].trim().to_string();
    }
    t.to_string()
}

// =============================================================================
// 4. Transcript, Attendee, Date & Pure-Rust ZIP Helpers
// =============================================================================

fn parse_transcript_text(raw: &str) -> Vec<ParsedSegment> {
    parse_transcript_with_origin_dt(raw).0
}

fn parse_transcript_with_origin_dt(raw: &str) -> (Vec<ParsedSegment>, Option<DateTime<Utc>>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (Vec::new(), None);
    }
    // Check if the transcript column itself is a JSON array or JSON object
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let (segs, dt) = parse_json_transcript_value_with_origin(&val);
            if !segs.is_empty() {
                return (segs, dt);
            }
        }
    }

    let mut out = Vec::new();
    let mut cursor_ms = 0u64;
    let mut current_speaker: Option<String> = None;
    let mut pending_ts: Option<u64> = None;
    let mut first_origin_dt: Option<DateTime<Utc>> = None;
    let mut base_origin_ms: Option<i64> = None;

    for raw_line in trimmed.lines() {
        let mut l = raw_line.trim();
        if l.is_empty() || l == "---" {
            continue;
        }

        // Optional leading timestamp: `[00:12]`, `(01:23)`, `00:12 -`, or ISO timestamp
        let mut parsed_ts: Option<u64> = None;
        if let Some((ts_ms, rest)) = strip_leading_timestamp(l) {
            parsed_ts = Some(ts_ms);
            l = rest
                .trim_start_matches(|c: char| {
                    c.is_whitespace() || c == '-' || c == '–' || c == '—' || c == '|'
                })
                .trim();
        } else if let Some((dt, rest)) = strip_leading_iso_timestamp(l) {
            let ms = dt.timestamp_millis();
            if first_origin_dt.is_none() {
                first_origin_dt = Some(dt);
            }
            let base = *base_origin_ms.get_or_insert(ms);
            parsed_ts = Some((ms - base).max(0) as u64);
            l = rest
                .trim_start_matches(|c: char| {
                    c.is_whitespace() || c == '-' || c == '–' || c == '—' || c == '|'
                })
                .trim();
        }

        if l.is_empty() {
            if parsed_ts.is_some() {
                pending_ts = parsed_ts;
            }
            continue;
        }

        // Check for standalone speaker header line like `Sarah:` or `**Me** (01:23)` or `Speaker 1 [00:12]:`
        if let Some((hdr_spk, hdr_ts)) = parse_standalone_speaker_header(l) {
            current_speaker = Some(hdr_spk);
            pending_ts = parsed_ts.or(hdr_ts);
            continue;
        }

        // Check for inline `Speaker: text` or `**Speaker** (01:23): text` or `Speaker [01:23]: text`
        let (speaker, text) = if let Some((spk, body)) = split_speaker_prefix(l) {
            let (clean_spk, trailing_ts) = clean_speaker_label_and_ts(spk);
            if parsed_ts.is_none() {
                parsed_ts = trailing_ts;
            }
            current_speaker = Some(clean_spk.clone());
            (clean_spk, body.trim().to_string())
        } else {
            let inherited = current_speaker
                .clone()
                .unwrap_or_else(|| "Sprecher 1".to_string());
            (inherited, l.to_string())
        };

        if text.is_empty() {
            continue;
        }

        let spk_low = speaker.to_lowercase();
        let channel = if matches!(
            spk_low.as_str(),
            "me" | "ich" | "you" | "microphone" | "mic" | "user" | "local"
        ) {
            AudioChannel::Microphone
        } else {
            AudioChannel::System
        };

        let start_ms_base = parsed_ts.or_else(|| pending_ts.take()).unwrap_or(cursor_ms);

        // If an unsegmented Granola CSV row dumped a huge paragraph (>120 words) onto one line,
        // split it cleanly into readable 2-4 sentence chunks with realistic speaking-rate timestamps.
        let word_count = text.split_whitespace().count();
        if word_count > 120 {
            let chunks = split_long_transcript_block(&text, 55);
            let mut local_cursor = start_ms_base;
            for chunk in chunks {
                let c_words = chunk.split_whitespace().count() as u64;
                let dur = (c_words * 415).clamp(2_500, 35_000);
                out.push(ParsedSegment {
                    speaker_name: speaker.clone(),
                    channel,
                    start_ms: local_cursor,
                    end_ms: local_cursor + dur,
                    text: chunk,
                });
                local_cursor += dur;
            }
            cursor_ms = local_cursor;
        } else {
            let dur = ((word_count as u64) * 415).clamp(2_000, 25_000);
            let end_ms = start_ms_base + dur;
            cursor_ms = end_ms;
            out.push(ParsedSegment {
                speaker_name: speaker,
                channel,
                start_ms: start_ms_base,
                end_ms,
                text,
            });
        }
    }
    (out, first_origin_dt)
}

fn split_long_transcript_block(text: &str, target_words: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_words = 0usize;

    for word in text.split_whitespace() {
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        current_words += 1;
        let ends_sentence = word.ends_with('.') || word.ends_with('?') || word.ends_with('!');
        if (current_words >= target_words && ends_sentence) || current_words >= target_words + 25 {
            chunks.push(std::mem::take(&mut current));
            current_words = 0;
        }
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

fn clean_speaker_label_and_ts(raw_spk: &str) -> (String, Option<u64>) {
    let mut clean = raw_spk.replace("**", "").trim().to_string();
    let mut ts_opt: Option<u64> = None;

    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(p_idx) = clean.rfind(open) {
            if clean.ends_with(close) {
                let inner = &clean[p_idx + 1..clean.len() - 1];
                if let Some(ms) = parse_mmss_to_ms(inner) {
                    if ts_opt.is_none() {
                        ts_opt = Some(ms);
                    }
                    clean = clean[..p_idx].trim().to_string();
                }
            }
        }
    }
    // Also strip trailing bare timestamp token like `Sarah 01:23`
    if let Some((prefix, last_tok)) = clean.rsplit_once(' ') {
        if let Some(ms) = parse_mmss_to_ms(last_tok) {
            if ts_opt.is_none() {
                ts_opt = Some(ms);
            }
            clean = prefix.trim().to_string();
        }
    }
    (clean, ts_opt)
}

fn parse_standalone_speaker_header(line: &str) -> Option<(String, Option<u64>)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    // Case 1: Ends with `:` (e.g. `Sarah:`, `**Me**:`, `Speaker 1 (00:12):`)
    if let Some(before_colon) = trimmed.strip_suffix(':') {
        let (clean, ts) = clean_speaker_label_and_ts(before_colon);
        if is_plausible_speaker_name(&clean) {
            return Some((clean, ts));
        }
    }
    // Case 2: Bold speaker name + timestamp without colon (e.g. `**Sarah** 01:23` or `**Me** (00:05)`)
    if trimmed.starts_with("**") {
        let (clean, ts) = clean_speaker_label_and_ts(trimmed);
        if (ts.is_some() || trimmed.ends_with("**")) && is_plausible_speaker_name(&clean) {
            return Some((clean, ts));
        }
    }
    // Case 3: `Speaker 1 [00:12]` or `Me (00:12)` without colon
    if trimmed.ends_with(')') || trimmed.ends_with(']') {
        let (clean, ts) = clean_speaker_label_and_ts(trimmed);
        if ts.is_some() && is_plausible_speaker_name(&clean) {
            return Some((clean, ts));
        }
    }
    None
}

fn is_plausible_speaker_name(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.len() > 42 {
        return false;
    }
    if t.starts_with("http") || t.contains("//") || t.starts_with('-') || t.starts_with('#') {
        return false;
    }
    // Speaker labels rarely exceed 5 words or end with sentence punctuation
    if t.split_whitespace().count() > 5 || t.ends_with('.') || t.ends_with('?') || t.ends_with('!')
    {
        return false;
    }
    t.chars().any(|c| c.is_alphabetic())
}

fn strip_leading_iso_timestamp(s: &str) -> Option<(DateTime<Utc>, &str)> {
    let first = s.split_whitespace().next()?;
    let cleaned = first.trim_matches(['[', ']', '(', ')', ',']);
    if cleaned.len() >= 19 && cleaned.contains('T') && cleaned.contains(':') {
        if let Some(dt) = parse_flexible_datetime(cleaned) {
            return Some((dt, s[first.len()..].trim_start()));
        }
    }
    None
}

fn strip_leading_timestamp(s: &str) -> Option<(u64, &str)> {
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((inside, after)) = rest.split_once(']') {
            if let Some(ms) = parse_mmss_to_ms(inside) {
                return Some((ms, after));
            }
        }
    }
    if let Some(rest) = s.strip_prefix('(') {
        if let Some((inside, after)) = rest.split_once(')') {
            if let Some(ms) = parse_mmss_to_ms(inside) {
                return Some((ms, after));
            }
        }
    }
    let first_tok = s.split_whitespace().next()?;
    if let Some(ms) = parse_mmss_to_ms(first_tok.trim_end_matches(':')) {
        let rest = s[first_tok.len()..].trim_start();
        return Some((ms, rest));
    }
    None
}

fn parse_mmss_to_ms(raw: &str) -> Option<u64> {
    let clean = raw.trim();
    let parts: Vec<&str> = clean.split(':').collect();
    if parts.len() == 2 {
        let m: u64 = parts[0].parse().ok()?;
        let s: u64 = parts[1].split('.').next()?.parse().ok()?;
        if s < 60 {
            return Some((m * 60 + s) * 1000);
        }
    } else if parts.len() == 3 {
        let h: u64 = parts[0].parse().ok()?;
        let m: u64 = parts[1].parse().ok()?;
        let s: u64 = parts[2].split('.').next()?.parse().ok()?;
        if m < 60 && s < 60 {
            return Some((h * 3600 + m * 60 + s) * 1000);
        }
    }
    None
}

fn split_speaker_prefix(line: &str) -> Option<(&str, &str)> {
    let mut paren_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    let mut colon_idx: Option<usize> = None;

    for (idx, ch) in line.char_indices() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            ':' if paren_depth == 0 && bracket_depth == 0 => {
                colon_idx = Some(idx);
                break;
            }
            _ => {}
        }
    }

    let idx = colon_idx?;
    let lhs_clean = line[..idx].trim();
    let rhs = &line[idx + 1..];
    let (spk_only, _) = clean_speaker_label_and_ts(lhs_clean);
    if !is_plausible_speaker_name(&spk_only) {
        return None;
    }
    if rhs.trim().is_empty() {
        return None;
    }
    Some((lhs_clean, rhs))
}

fn parse_attendees_string(raw: &str) -> Vec<ParsedAttendee> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "[]"
        || trimmed == "{}"
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.eq_ignore_ascii_case("none")
    {
        return Vec::new();
    }
    // Handle stringified JSON array OR JSON object (e.g. Granola `people` column `{"creator": ..., "attendees": [...]}`)
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let mut out = Vec::new();
            match val {
                Value::Array(arr) => {
                    for v in arr {
                        push_json_attendee(&mut out, &v);
                    }
                }
                Value::Object(ref map) => {
                    let mut found_nested = false;
                    if let Some(cr) = map.get("creator") {
                        push_json_attendee(&mut out, cr);
                        found_nested = true;
                    }
                    if let Some(org) = map.get("organizer") {
                        push_json_attendee(&mut out, org);
                        found_nested = true;
                    }
                    for key in ["attendees", "participants", "people", "members"] {
                        if let Some(arr) = map.get(key).and_then(|v| v.as_array()) {
                            for v in arr {
                                push_json_attendee(&mut out, v);
                            }
                            found_nested = true;
                        }
                    }
                    if !found_nested {
                        push_json_attendee(&mut out, &val);
                    }
                }
                _ => {}
            }
            dedup_attendees(&mut out);
            if !out.is_empty() {
                return out;
            }
        }
    }

    let mut out = Vec::new();
    for part in trimmed.split([',', ';', '\n']) {
        let p = part.trim().trim_matches('"').trim_matches('\'').trim();
        if p.is_empty() {
            continue;
        }
        // Handle `Jane Doe <jane@acme.com>`
        if let Some(lt) = p.find('<') {
            if let Some(gt) = p.find('>') {
                if gt > lt {
                    let name = p[..lt].trim().trim_matches('"').to_string();
                    let email = p[lt + 1..gt].trim().to_string();
                    let final_name = if name.is_empty() {
                        derive_name_from_email(&email)
                    } else {
                        name
                    };
                    out.push(ParsedAttendee {
                        name: final_name,
                        email: if email.contains('@') {
                            Some(email)
                        } else {
                            None
                        },
                        company: None,
                        role: None,
                    });
                    continue;
                }
            }
        }
        // Handle `Jane Doe (jane@acme.com)`
        if let Some(lp) = p.rfind('(') {
            if p.ends_with(')') && lp > 0 {
                let inside = p[lp + 1..p.len() - 1].trim();
                if inside.contains('@') && !inside.contains(' ') {
                    let name = p[..lp].trim().trim_matches('"').to_string();
                    out.push(ParsedAttendee {
                        name: if name.is_empty() {
                            derive_name_from_email(inside)
                        } else {
                            name
                        },
                        email: Some(inside.to_string()),
                        company: None,
                        role: None,
                    });
                    continue;
                }
            }
        }
        if p.contains('@') && !p.contains(' ') {
            out.push(ParsedAttendee {
                name: derive_name_from_email(p),
                email: Some(p.to_string()),
                company: None,
                role: None,
            });
        } else {
            out.push(ParsedAttendee {
                name: p.to_string(),
                email: None,
                company: None,
                role: None,
            });
        }
    }
    dedup_attendees(&mut out);
    out
}

fn parse_folder_list_string(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "[]" || trimmed == "{}" {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
            return arr
                .iter()
                .filter_map(|v| {
                    v.as_str().or_else(|| {
                        v.get("title")
                            .or_else(|| v.get("name"))
                            .and_then(|n| n.as_str())
                    })
                })
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    trimmed
        .split([',', ';', '|'])
        .map(|s| s.trim().trim_matches('"').trim_matches('#').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn derive_name_from_email(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    let words: Vec<String> = local
        .split(['.', '_', '-', '+'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase()),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        email.to_string()
    } else {
        words.join(" ")
    }
}

fn derive_company_from_email(email: &str) -> Option<String> {
    let domain = email.split('@').nth(1)?.trim().to_lowercase();
    if domain.is_empty() || FREEMAIL_DOMAINS.iter().any(|f| *f == domain) {
        return None;
    }
    let root = domain.split('.').next()?.trim();
    if root.len() < 2 {
        return None;
    }
    let mut chars = root.chars();
    let first = chars.next()?;
    Some(format!("{}{}", first.to_uppercase(), chars.as_str()))
}

fn parse_unix_timestamp_num(n: i64) -> Option<DateTime<Utc>> {
    // Plausible range: year 2000..2100 in seconds (~9.4e8..4.1e9) or milliseconds (~9.4e11..4.1e12)
    if (946_684_800..=4_102_444_800).contains(&n) {
        DateTime::from_timestamp(n, 0)
    } else if (946_684_800_000..=4_102_444_800_000).contains(&n) {
        DateTime::from_timestamp_millis(n)
    } else {
        None
    }
}

fn parse_flexible_datetime(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if s.is_empty() {
        return None;
    }
    // 1. Standard RFC3339 (`2026-11-10T10:00:00Z`, `2026-11-10T10:00:00.123+02:00`)
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    // 2. Unix epoch seconds or milliseconds
    if s.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(num) = s.parse::<i64>() {
            if let Some(dt) = parse_unix_timestamp_num(num) {
                return Some(dt);
            }
        }
    }
    // 3. RFC2822 (`Wed, 03 Dec 2025 14:30:00 GMT`)
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return Some(dt.with_timezone(&Utc));
    }
    // 4. PostgreSQL / Supabase timestamps (`2025-12-03 14:30:00.123456+00`, `2025-12-03 14:30:00+02`, `...Z`)
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f%#z",
        "%Y-%m-%d %H:%M:%S%#z",
        "%Y-%m-%dT%H:%M:%S%.f%#z",
        "%Y-%m-%dT%H:%M:%S%#z",
        "%Y-%m-%d %H:%M%#z",
        "%Y-%m-%dT%H:%M%#z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
            return Some(dt.with_timezone(&Utc));
        }
    }
    // 5. JavaScript Date.toString() (`Wed Dec 03 2025 14:30:00 GMT+0100 (Central European Standard Time)`)
    let no_paren = s.split('(').next().unwrap_or(s).trim();
    if let Ok(dt) = DateTime::parse_from_str(no_paren, "%a %b %e %Y %H:%M:%S GMT%z") {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(dt) = DateTime::parse_from_str(no_paren, "%a %b %d %Y %H:%M:%S GMT%z") {
        return Some(dt.with_timezone(&Utc));
    }
    // 6. Strip trailing `UTC` / `GMT` suffix for naive datetime parsing
    let stripped_tz = no_paren
        .trim_end_matches(" UTC")
        .trim_end_matches(" GMT")
        .trim_end_matches('Z')
        .trim();

    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
        "%d.%m.%Y %H:%M:%S",
        "%d.%m.%Y %H:%M",
        "%d.%m.%Y, %H:%M",
        "%m/%d/%Y %H:%M:%S",
        "%m/%d/%Y %H:%M",
        "%m/%d/%Y %I:%M:%S %p",
        "%m/%d/%Y %I:%M %p",
        "%m/%d/%Y, %I:%M %p",
        "%b %e, %Y, %I:%M %p",
        "%b %e, %Y %I:%M %p",
        "%b %e, %Y %H:%M",
        "%B %e, %Y, %I:%M %p",
        "%B %e, %Y %I:%M %p",
        "%B %e, %Y %H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(stripped_tz, fmt) {
            return Some(DateTime::from_naive_utc_and_offset(ndt, Utc));
        }
    }
    for fmt in [
        "%Y-%m-%d",
        "%Y/%m/%d",
        "%d.%m.%Y",
        "%m/%d/%Y",
        "%b %e, %Y",
        "%B %e, %Y",
        "%e %b %Y",
    ] {
        if let Ok(nd) = NaiveDate::parse_from_str(stripped_tz, fmt) {
            if let Some(ndt) = nd.and_hms_opt(10, 0, 0) {
                return Some(DateTime::from_naive_utc_and_offset(ndt, Utc));
            }
        }
    }
    None
}

fn extract_executive_summary(enhanced_md: &str, raw_notes: &str) -> String {
    let source = if !enhanced_md.trim().is_empty() {
        enhanced_md
    } else {
        raw_notes
    };
    source
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#') && *l != "---")
        .map(|l| l.trim_start_matches(['-', '*', '•', ' ']))
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(280)
        .collect()
}

const MAX_ZIP_ENTRIES: usize = 5_000;
const MAX_ENTRY_UNCOMPRESSED_BYTES: usize = 25 * 1024 * 1024;
const MAX_TOTAL_UNCOMPRESSED_BYTES: usize = 200 * 1024 * 1024;

fn is_supported_zip_text_entry(name: &str) -> bool {
    let low = name.to_lowercase();
    [".md", ".markdown", ".txt", ".json", ".html", ".htm", ".csv"]
        .iter()
        .any(|ext| low.ends_with(ext))
}

/// Pure-Rust ZIP archive reader (supports Stored method 0 & Deflate method 8 via `flate2`)
/// using the Central Directory so data descriptors (bit 3) work reliably.
fn extract_zip_text_entries(bytes: &[u8]) -> Result<Vec<(String, String)>> {
    if bytes.len() < 22 {
        anyhow::bail!("Datei ist zu klein für ein ZIP-Archiv");
    }
    // Locate End of Central Directory record (0x06054b50)
    let search_start = bytes.len().saturating_sub(65_557);
    let mut eocd_pos: Option<usize> = None;
    for i in (search_start..=bytes.len() - 22).rev() {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd_pos = Some(i);
            break;
        }
    }
    let eocd = eocd_pos.ok_or_else(|| anyhow::anyhow!("Kein gültiges ZIP-Inhaltsverzeichnis"))?;
    let total_entries = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    if total_entries > MAX_ZIP_ENTRIES {
        anyhow::bail!("ZIP-Archiv enthält zu viele Einträge ({total_entries} > {MAX_ZIP_ENTRIES})");
    }
    let cd_offset = u32::from_le_bytes([
        bytes[eocd + 16],
        bytes[eocd + 17],
        bytes[eocd + 18],
        bytes[eocd + 19],
    ]) as usize;

    let mut pos = cd_offset;
    let mut entries = Vec::new();
    let mut total_uncompressed: usize = 0;
    let mut used_ranges: Vec<(usize, usize)> = Vec::new();

    for _ in 0..total_entries {
        if pos + 46 > bytes.len() || bytes[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let expected_crc = u32::from_le_bytes([
            bytes[pos + 16],
            bytes[pos + 17],
            bytes[pos + 18],
            bytes[pos + 19],
        ]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
        ]) as usize;
        let declared_uncomp_size = u32::from_le_bytes([
            bytes[pos + 24],
            bytes[pos + 25],
            bytes[pos + 26],
            bytes[pos + 27],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let local_offset = u32::from_le_bytes([
            bytes[pos + 42],
            bytes[pos + 43],
            bytes[pos + 44],
            bytes[pos + 45],
        ]) as usize;

        if pos + 46 + name_len > bytes.len() {
            break;
        }
        let entry_name =
            String::from_utf8_lossy(&bytes[pos + 46..pos + 46 + name_len]).into_owned();
        pos += 46 + name_len + extra_len + comment_len;

        // Skip directories, macOS AppleDouble resource forks, and non-text binaries before inflating
        if entry_name.ends_with('/')
            || entry_name.starts_with("__MACOSX/")
            || entry_name.contains("/._")
            || entry_name.starts_with("._")
            || !is_supported_zip_text_entry(&entry_name)
        {
            continue;
        }

        if declared_uncomp_size > MAX_ENTRY_UNCOMPRESSED_BYTES {
            anyhow::bail!("ZIP-Eintrag '{entry_name}' überschreitet das Größenlimit von 25 MiB");
        }

        if local_offset + 30 > bytes.len()
            || bytes[local_offset..local_offset + 4] != [0x50, 0x4b, 0x03, 0x04]
        {
            continue;
        }
        let lh_name_len =
            u16::from_le_bytes([bytes[local_offset + 26], bytes[local_offset + 27]]) as usize;
        let lh_extra_len =
            u16::from_le_bytes([bytes[local_offset + 28], bytes[local_offset + 29]]) as usize;
        let data_start = local_offset
            .saturating_add(30)
            .saturating_add(lh_name_len)
            .saturating_add(lh_extra_len);
        let Some(data_end) = data_start.checked_add(comp_size) else {
            anyhow::bail!("Ungültige ZIP-Dateigröße für '{entry_name}'");
        };
        if data_end > bytes.len() {
            anyhow::bail!("Unvollständiger ZIP-Eintrag '{entry_name}'");
        }
        if used_ranges
            .iter()
            .any(|(s, e)| local_offset < *e && data_end > *s)
        {
            anyhow::bail!("Überlappender ZIP-Eintrag erkannt: '{entry_name}'");
        }
        used_ranges.push((local_offset, data_end));

        let raw_slice = &bytes[data_start..data_end];
        let decoded = match method {
            0 => {
                if raw_slice.len() > MAX_ENTRY_UNCOMPRESSED_BYTES {
                    anyhow::bail!(
                        "ZIP-Eintrag '{entry_name}' überschreitet das Größenlimit von 25 MiB"
                    );
                }
                raw_slice.to_vec()
            }
            8 => {
                let mut dec =
                    DeflateDecoder::new(raw_slice).take((MAX_ENTRY_UNCOMPRESSED_BYTES + 1) as u64);
                let mut out = Vec::new();
                dec.read_to_end(&mut out).map_err(|err| {
                    anyhow::anyhow!("Fehler beim Entpacken von '{entry_name}': {err}")
                })?;
                if out.len() > MAX_ENTRY_UNCOMPRESSED_BYTES {
                    anyhow::bail!(
                        "ZIP-Eintrag '{entry_name}' überschreitet das entpackte Größenlimit von 25 MiB"
                    );
                }
                out
            }
            _ => continue,
        };

        total_uncompressed = total_uncompressed
            .checked_add(decoded.len())
            .filter(|&tot| tot <= MAX_TOTAL_UNCOMPRESSED_BYTES)
            .ok_or_else(|| {
                anyhow::anyhow!("Entpacktes ZIP-Archiv überschreitet Gesamtlimit von 200 MiB")
            })?;

        let mut crc = flate2::Crc::new();
        crc.update(&decoded);
        if crc.sum() != expected_crc {
            anyhow::bail!("CRC32-Prüfsummenfehler in ZIP-Eintrag '{entry_name}'");
        }

        entries.push((entry_name, String::from_utf8_lossy(&decoded).into_owned()));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write;

    fn build_minimal_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for (name, data) in files {
            let local_offset = out.len() as u32;
            let mut crc_hasher = flate2::Crc::new();
            crc_hasher.update(data);
            let crc = crc_hasher.sum();

            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data).unwrap();
            let compressed = enc.finish().unwrap();

            // Local file header
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&8u16.to_le_bytes()); // deflate
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&crc.to_le_bytes()); // crc
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&compressed);

            // Central directory entry
            cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&8u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_offset.to_le_bytes());
            cd.extend_from_slice(name.as_bytes());
        }

        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);

        // End of central directory
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn imports_granola_csv_with_multiline_notes_and_deduplicates() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let csv = concat!(
            "id,title,created_at,notes,summary,transcript,attendees,folders\n",
            "grn_001,\"Q4 Roadmap Sync\",2026-11-10T10:00:00Z,\"- Launch CoreML\n- Check latency\",\"### Summary\nWe agreed to ship v1.3 on Friday.\",\"[00:05] Lena Meyer: Let us finalize the Q4 roadmap.\n[00:14] Me: Sounds great, CoreML is ready.\",\"Lena Meyer <lena@acme.io>, Max Mustermann\",\"Product, Roadmap\"\n"
        );
        let file = GranolaImportFile {
            name: "granola_export.csv".into(),
            content_utf8: Some(csv.into()),
            content_base64: None,
        };

        let first = storage
            .import_granola_files(std::slice::from_ref(&file), None)
            .unwrap();
        assert_eq!(first.imported_meetings, 1);
        assert_eq!(first.skipped_duplicates, 0);
        assert_eq!(first.imported_segments, 2);
        assert_eq!(first.folders_created, 2);
        assert!(first.persons_linked >= 2);

        let detail = storage
            .get_meeting_detail(&first.imported_meeting_ids[0])
            .unwrap()
            .unwrap();
        assert_eq!(detail.meeting.title, "Q4 Roadmap Sync");
        assert_eq!(detail.meeting.detected_app, "Granola Import");
        assert!(detail.meeting.raw_user_notes.contains("Launch CoreML"));
        assert!(detail.meeting.enhanced_markdown.contains("ship v1.3"));
        assert_eq!(detail.transcript.len(), 2);
        assert_eq!(detail.note_revisions.len(), 1);
        assert_eq!(detail.note_revisions[0].provider_model, "Granola Import");

        // Re-importing the exact same CSV skips duplicates cleanly
        let second = storage.import_granola_files(&[file], None).unwrap();
        assert_eq!(second.imported_meetings, 0);
        assert_eq!(second.skipped_duplicates, 1);
    }

    #[test]
    fn imports_granola_cache_v3_prosemirror_json_and_transcripts() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let inner = serde_json::json!({
            "state": {
                "documents": {
                    "doc-abc": {
                        "id": "doc-abc",
                        "title": "Design Critique: Privacy Shield",
                        "created_at": "2026-11-20T14:30:00Z",
                        "notes": {
                            "type": "doc",
                            "content": [
                                { "type": "paragraph", "content": [{ "type": "text", "text": "Keep controls simple" }] }
                            ]
                        },
                        "last_viewed_panel": {
                            "content": {
                                "type": "doc",
                                "content": [
                                    { "type": "heading", "attrs": { "level": 3 }, "content": [{ "type": "text", "text": "Key Decisions" }] },
                                    { "type": "bulletList", "content": [
                                        { "type": "listItem", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Move Privacy Shield to its own tab", "marks": [{ "type": "bold" }] }] }] }
                                    ]}
                                ]
                            }
                        },
                        "people": {
                            "attendees": [{ "name": "Clara Hoffmann", "email": "clara@designstudio.de" }]
                        }
                    }
                },
                "transcripts": {
                    "doc-abc": [
                        { "source": "system", "text": "Privacy Shield deserves a dedicated page.", "start_timestamp": "2026-11-20T14:30:05Z", "end_timestamp": "2026-11-20T14:30:10Z" },
                        { "source": "microphone", "text": "Agreed, let us build that cleanly.", "start_timestamp": "2026-11-20T14:30:12Z", "end_timestamp": "2026-11-20T14:30:16Z" }
                    ]
                },
                "documentLists": {
                    "list-1": ["doc-abc"]
                },
                "documentListsMetadata": {
                    "list-1": { "title": "Design Reviews" }
                }
            }
        });
        let outer = serde_json::json!({ "cache": inner.to_string() }).to_string();

        let res = storage
            .import_granola_files(
                &[GranolaImportFile {
                    name: "cache-v3.json".into(),
                    content_utf8: Some(outer),
                    content_base64: None,
                }],
                None,
            )
            .unwrap();

        assert_eq!(res.imported_meetings, 1);
        assert_eq!(res.imported_segments, 2);
        assert_eq!(res.folders_created, 1);

        let detail = storage
            .get_meeting_detail(&res.imported_meeting_ids[0])
            .unwrap()
            .unwrap();
        assert_eq!(detail.meeting.title, "Design Critique: Privacy Shield");
        assert!(detail
            .meeting
            .raw_user_notes
            .contains("Keep controls simple"));
        assert!(detail
            .meeting
            .enhanced_markdown
            .contains("**Move Privacy Shield to its own tab**"));
        assert_eq!(detail.transcript[1].channel, AudioChannel::Microphone);
    }

    #[test]
    fn imports_granola_markdown_inside_zip_preserving_folder() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let md = concat!(
            "---\n",
            "title: Customer Discovery Call\n",
            "date: 2026-11-22T09:00:00Z\n",
            "granola_id: md-zip-99\n",
            "attendees:\n",
            "  - Jonas Weber <jonas@nordcloud.de>\n",
            "---\n\n",
            "## Summary\n",
            "Customer wants local-first privacy controls.\n\n",
            "## My Notes\n",
            "- Follow up with demo link\n\n",
            "## Transcript\n",
            "[00:08] Jonas Weber: Local storage is mandatory for us.\n"
        );
        let zip_bytes = build_minimal_zip(&[("Enterprise/discovery.md", md.as_bytes())]);
        let zip_b64 = base64::engine::general_purpose::STANDARD.encode(&zip_bytes);

        let res = storage
            .import_granola_files(
                &[GranolaImportFile {
                    name: "granola-export.zip".into(),
                    content_utf8: None,
                    content_base64: Some(zip_b64),
                }],
                None,
            )
            .unwrap();

        assert_eq!(res.imported_meetings, 1);
        assert_eq!(res.imported_segments, 1);
        assert_eq!(res.folders_created, 1);
        let folders = storage.list_meeting_folders().unwrap();
        assert!(folders.iter().any(|f| f.name == "Enterprise"));
    }

    #[test]
    fn imports_official_granola_csv_headers_pg_dates_json_people_and_multispeaker_progress() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let people_json = r#"{""creator"":{""name"":""Sarah Lindner"",""email"":""sarah@velox.de"",""details"":{""company"":{""name"":""Velox GmbH""},""person"":{""employment"":{""title"":""VP Product""}}}},""attendees"":[{""name"":""Tom Berg"",""email"":""tom@velox.de""}]}"#;
        let csv = format!(
            concat!(
                "document_id,document_title,document_created,notes,summary,transcript,people,folders\n",
                "doc_pg_42,\"Enterprise Kickoff\",2025-12-03 14:30:00.123456+00,\"- Verify SSO\",\"### Overview\nApproved Q1 rollout.\n---\nChat with meeting transcript: https://notes.granola.ai/d/doc_pg_42\",\"Sarah:\nWelcome everyone to kickoff.\nLet us review the timeline.\n\nMe:\nSounds great, SSO is ready.\n\nTom (00:25): I will send the security docs today.\",\"{}\",\"Enterprise\"\n"
            ),
            people_json
        );

        let mut progress_stages: Vec<String> = Vec::new();
        let res = storage
            .import_granola_files_with_progress(
                &[GranolaImportFile {
                    name: "granola_official.csv".into(),
                    content_utf8: Some(csv),
                    content_base64: None,
                }],
                None,
                |p| progress_stages.push(p.stage),
            )
            .unwrap();

        assert_eq!(res.imported_meetings, 1);
        assert_eq!(res.imported_segments, 4);
        assert!(progress_stages.iter().any(|s| s == "parsing"));
        assert!(progress_stages.iter().any(|s| s == "importing"));
        assert_eq!(progress_stages.last().map(|s| s.as_str()), Some("done"));

        let detail = storage
            .get_meeting_detail(&res.imported_meeting_ids[0])
            .unwrap()
            .unwrap();
        assert_eq!(detail.meeting.title, "Enterprise Kickoff");
        assert_eq!(
            detail
                .meeting
                .started_at
                .format("%Y-%m-%d %H:%M")
                .to_string(),
            "2025-12-03 14:30"
        );
        assert!(!detail
            .meeting
            .enhanced_markdown
            .contains("notes.granola.ai"));

        // Verify multi-speaker attribution including continuation line & first-name matching!
        assert_eq!(detail.transcript[0].speaker_name, "Sarah Lindner");
        assert_eq!(detail.transcript[1].speaker_name, "Sarah Lindner"); // continuation line preserved!
        assert_eq!(detail.transcript[2].channel, AudioChannel::Microphone);
        assert_eq!(detail.transcript[3].speaker_name, "Tom Berg");
        assert_eq!(detail.transcript[3].start_ms, 25_000);

        let persons = storage.list_persons().unwrap();
        let sarah = persons
            .iter()
            .find(|p| p.full_name == "Sarah Lindner")
            .unwrap();
        assert_eq!(sarah.company.as_deref(), Some("Velox GmbH"));
        assert_eq!(sarah.role_notes, "VP Product");

        // Verify fast indexed delete_meeting cleans up meeting, transcript & search index
        assert!(storage.delete_meeting(&detail.meeting.id).unwrap());
        assert!(storage
            .get_meeting_detail(&detail.meeting.id)
            .unwrap()
            .is_none());
        let hits = storage
            .search_hybrid("Enterprise Kickoff", 10, None, None, None)
            .unwrap();
        assert!(!hits.iter().any(|h| h.id.contains(&detail.meeting.id)));
    }

    #[test]
    fn maps_cache_v3_calendar_title_dates_and_1on1_remote_speaker() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let inner = serde_json::json!({
            "state": {
                "documents": {
                    "doc-1on1": {
                        "id": "doc-1on1",
                        "title": "",
                        "created_at": "2026-06-01T12:00:00Z",
                        "google_calendar_event": {
                            "summary": "1:1 Luka / Clara",
                            "start": { "dateTime": "2026-05-15T09:00:00Z" },
                            "end": { "dateTime": "2026-05-15T09:45:00Z" },
                            "attendees": [
                                { "displayName": "Clara Hoffmann", "email": "clara@designstudio.de" },
                                { "displayName": "Room 4A", "email": "room4a@resource.calendar.google.com", "resource": true }
                            ]
                        },
                        "last_viewed_panel": {
                            "content": "### Notes\nDiscussed design tokens."
                        }
                    }
                },
                "transcripts": {
                    "doc-1on1": [
                        { "source": "system", "text": "Let us ship the new onboarding tour.", "start_timestamp": "2026-05-15T09:01:00Z", "end_timestamp": "2026-05-15T09:01:05Z" },
                        { "source": "microphone", "text": "Agreed, let us make it interactive.", "start_timestamp": "2026-05-15T09:01:06Z", "end_timestamp": "2026-05-15T09:01:10Z" }
                    ]
                }
            }
        });
        let outer = serde_json::json!({ "cache": inner.to_string() }).to_string();
        let res = storage
            .import_granola_files(
                &[GranolaImportFile {
                    name: "cache-v3.json".into(),
                    content_utf8: Some(outer),
                    content_base64: None,
                }],
                None,
            )
            .unwrap();
        assert_eq!(res.imported_meetings, 1);

        let detail = storage
            .get_meeting_detail(&res.imported_meeting_ids[0])
            .unwrap()
            .unwrap();
        assert_eq!(detail.meeting.title, "1:1 Luka / Clara");
        assert_eq!(
            detail
                .meeting
                .started_at
                .format("%Y-%m-%d %H:%M")
                .to_string(),
            "2026-05-15 09:00"
        );
        assert_eq!(detail.meeting.duration_ms, Some(45 * 60 * 1000));
        // 1:1 system utterance attributed to Clara Hoffmann instead of phantom "Sprecher 1"
        assert_eq!(detail.transcript[0].speaker_name, "Clara Hoffmann");
        assert_eq!(detail.transcript[1].channel, AudioChannel::Microphone);
        // Conference room resource was filtered out
        assert!(!detail
            .meeting
            .participants
            .iter()
            .any(|p| p.display_name.contains("Room 4A")));
        // Built-in detailed template is present
        let templates = storage.list_meeting_templates().unwrap();
        assert!(templates.iter().any(|t| t.id == "detailed"));
    }

    #[test]
    fn zip_extractor_rejects_bad_crc_and_overlapping_entries() {
        let mut bad_crc_zip = build_minimal_zip(&[("notes/test.md", b"# Hello\nWorld")]);
        // Corrupt CRC32 field in central directory
        let cd_sig = bad_crc_zip
            .windows(4)
            .rposition(|w| w == [0x50, 0x4b, 0x01, 0x02])
            .unwrap();
        bad_crc_zip[cd_sig + 16] ^= 0xff;
        assert!(
            extract_zip_text_entries(&bad_crc_zip).is_err(),
            "Corrupt CRC32 must be rejected"
        );

        // Two central directory entries pointing to the same local header offset
        let overlap_zip = build_minimal_zip(&[("notes/a.md", b"# Same")]);
        let cd_pos = overlap_zip
            .windows(4)
            .position(|w| w == [0x50, 0x4b, 0x01, 0x02])
            .unwrap();
        let eocd_pos = overlap_zip
            .windows(4)
            .rposition(|w| w == [0x50, 0x4b, 0x05, 0x06])
            .unwrap();
        let cd_entry = overlap_zip[cd_pos..eocd_pos].to_vec();
        let mut forged = overlap_zip[..cd_pos].to_vec();
        forged.extend_from_slice(&cd_entry);
        forged.extend_from_slice(&cd_entry);
        let new_cd_size = (cd_entry.len() * 2) as u32;
        let mut eocd = overlap_zip[eocd_pos..].to_vec();
        eocd[8..10].copy_from_slice(&2u16.to_le_bytes());
        eocd[10..12].copy_from_slice(&2u16.to_le_bytes());
        eocd[12..16].copy_from_slice(&new_cd_size.to_le_bytes());
        eocd[16..20].copy_from_slice(&(cd_pos as u32).to_le_bytes());
        forged.extend_from_slice(&eocd);
        assert!(
            extract_zip_text_entries(&forged).is_err(),
            "Overlapping ZIP payload offsets must be rejected"
        );
    }

    #[test]
    fn zip_extractor_enforces_uncompressed_entry_limit() {
        let big = vec![b'a'; 26 * 1024 * 1024];
        let zip = build_minimal_zip(&[("notes/huge.txt", &big)]);
        assert!(
            extract_zip_text_entries(&zip).is_err(),
            "Oversized uncompressed entry (>25 MiB) must be rejected"
        );
    }

    #[test]
    fn folder_hint_rejects_traversal_and_drive_prefixes() {
        assert_eq!(folder_hint_from_zip_path("notes/../secret/file.md"), None);
        assert_eq!(folder_hint_from_zip_path("C:\\evil\\file.md"), None);
        assert_eq!(
            folder_hint_from_zip_path("granola-export/Product\\meeting.md"),
            Some("Product".to_string())
        );
        assert_eq!(folder_hint_from_zip_path("./meeting.md"), None);
    }

    #[test]
    fn simple_html_to_markdown_preserves_encoded_entities_without_stripping_math() {
        let md = simple_html_to_markdown("<p><strong>Decision:</strong> x &lt; y and 2 &gt; 1 &amp; &lt;script&gt;alert(1)&lt;/script&gt;</p><unknown-tag attr=\"1\">tail</unknown-tag>");
        assert!(md.contains("**Decision:**"));
        assert!(md.contains("x < y and 2 > 1 & <script>alert(1)</script>"));
        assert!(md.contains("tail"));
        assert!(!md.contains("unknown-tag"));
    }
}
