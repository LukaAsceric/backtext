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

const FREEMAIL_DOMAINS: &[&str] = &[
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
struct ParsedAttendee {
    name: String,
    email: Option<String>,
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
        let mut parsed: Vec<ParsedGranolaMeeting> = Vec::new();
        let mut result = GranolaImportResult::default();

        for file in files {
            let lower = file.name.to_lowercase();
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
                        result
                            .warnings
                            .push(format!("{}: ZIP konnte nicht entpackt werden ({e})", file.name));
                    }
                }
            } else {
                let text = if let Some(ref s) = file.content_utf8 {
                    s.clone()
                } else if let Some(ref b64) = file.content_base64 {
                    match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                        Err(e) => {
                            result
                                .warnings
                                .push(format!("{}: Datei konnte nicht dekodiert werden ({e})", file.name));
                            continue;
                        }
                    }
                } else {
                    continue;
                };
                parse_single_text_file(
                    &file.name,
                    &text,
                    None,
                    &mut parsed,
                    &mut result.warnings,
                );
            }
        }

        if parsed.is_empty() && result.warnings.is_empty() {
            result
                .warnings
                .push("Keine Granola-Meetings in den ausgewählten Dateien gefunden.".to_string());
            return Ok(result);
        }

        // Load existing meetings & folders for deduplication and folder reuse
        let existing_meetings = self.list_meetings()?;
        let mut seen_ext_ids: HashSet<String> = existing_meetings
            .iter()
            .filter_map(|m| m.calendar_event_id.clone())
            .collect();
        let mut seen_title_ts: Vec<(String, i64)> = existing_meetings
            .iter()
            .map(|m| (m.title.trim().to_lowercase(), m.started_at.timestamp()))
            .collect();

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

        for item in parsed {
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
            let is_dup_title_ts = seen_title_ts
                .iter()
                .any(|(t, t_ts)| t == &title_norm && (t_ts - ts).abs() <= 300);

            if is_dup_ext || is_dup_title_ts {
                result.skipped_duplicates += 1;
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
            let mut speaker_person_map: HashMap<String, (String, Option<String>)> = HashMap::new();

            for (idx, att) in item.attendees.iter().enumerate() {
                let clean_name = att.name.trim();
                if clean_name.is_empty() {
                    continue;
                }
                let email_low = att.email.as_deref().map(|e| e.trim().to_lowercase());
                let name_low = clean_name.to_lowercase();

                let is_self = name_low == self_name.to_lowercase()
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
                            email: profile.email.clone(),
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

                let person = if let Some(p) = existing_person {
                    p
                } else {
                    let company = att.email.as_deref().and_then(derive_company_from_email);
                    let new_p = Person {
                        id: format!("per_{}", uuid::Uuid::new_v4().simple()),
                        full_name: clean_name.to_string(),
                        email: att.email.clone(),
                        company,
                        role_notes: "Aus Granola-Export importiert.".to_string(),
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
                speaker_person_map.insert(name_low, (label.clone(), Some(person.id.clone())));

                if !participants
                    .iter()
                    .any(|p| p.person_id.as_deref() == Some(person.id.as_str()))
                {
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
            let mut extra_speaker_labels: HashMap<String, String> = HashMap::new();
            let mut talk_ms_by_label: HashMap<String, u64> = HashMap::new();

            for seg in &item.segments {
                let text = seg.text.trim();
                if text.is_empty() {
                    continue;
                }
                let spk_clean = seg.speaker_name.trim();
                let spk_low = spk_clean.to_lowercase();
                let is_mic_self = seg.channel == AudioChannel::Microphone
                    || spk_low == "me"
                    || spk_low == "ich"
                    || spk_low == self_name.to_lowercase();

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
                } else if let Some((lbl, pid)) = speaker_person_map.get(&spk_low) {
                    (
                        lbl.clone(),
                        spk_clean.to_string(),
                        pid.clone(),
                        AudioChannel::System,
                    )
                } else {
                    let display = if spk_clean.is_empty()
                        || spk_low == "system"
                        || spk_low == "them"
                        || spk_low == "other"
                    {
                        "Sprecher 1".to_string()
                    } else {
                        spk_clean.to_string()
                    };
                    let key = display.to_lowercase();
                    let lbl = if let Some(existing_lbl) = extra_speaker_labels.get(&key) {
                        existing_lbl.clone()
                    } else {
                        let next_lbl = format!("SPK_{}", extra_speaker_labels.len() + 1);
                        extra_speaker_labels.insert(key, next_lbl.clone());
                        participants.push(MeetingParticipant {
                            speaker_label: next_lbl.clone(),
                            display_name: display.clone(),
                            person_id: None,
                            email: None,
                            is_self: false,
                            identification_source: IdentificationSource::UnidentifiedCluster,
                            confidence: 0.85,
                            talk_time_ms: 0,
                        });
                        next_lbl
                    };
                    (lbl, display, None, AudioChannel::System)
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

            let ended_at = item.ended_at.or_else(|| {
                segments
                    .iter()
                    .map(|s| s.end_ms)
                    .max()
                    .map(|max_ms| item.started_at + chrono::Duration::milliseconds(max_ms as i64))
                    .or_else(|| Some(item.started_at + chrono::Duration::minutes(30)))
            });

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
                raw_user_notes: item.raw_user_notes.clone(),
                executive_summary: exec_summary.clone(),
                enhanced_markdown: item.enhanced_markdown.clone(),
                action_items: vec![],
                participants,
                transcript_count: segments.len(),
                screenshare_count: 0,
                folder_ids,
                series_key,
            };

            self.save_meeting(&meeting)?;
            for seg in &segments {
                self.insert_transcript_segment(seg)?;
            }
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
            seen_title_ts.push((title_norm, ts));
            result.imported_meetings += 1;
            result.imported_segments += segments.len();
            result.imported_meeting_ids.push(meeting_id);
        }

        result.persons_linked = linked_person_ids.len();
        Ok(result)
    }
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
    let parts: Vec<&str> = path
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    // Use immediate parent folder if it isn't a generic root archive folder like "granola-export"
    let parent = parts[parts.len() - 2];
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
    for ch in header_line.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes {
            if ch == ',' {
                commas += 1;
            } else if ch == ';' {
                semis += 1;
            }
        }
    }
    if semis > commas {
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

fn parse_granola_csv(content: &str) -> Vec<ParsedGranolaMeeting> {
    let rows = parse_csv_rows(content);
    if rows.len() < 2 {
        return Vec::new();
    }
    let headers: Vec<String> = rows[0]
        .iter()
        .map(|h| h.trim().to_lowercase().replace([' ', '-'], "_"))
        .collect();

    let find_col = |aliases: &[&str]| -> Option<usize> {
        headers
            .iter()
            .position(|h| aliases.iter().any(|a| h == a))
    };

    let idx_id = find_col(&["id", "document_id", "granola_id", "note_id"]);
    let idx_title = find_col(&["title", "meeting_title", "name", "subject"]);
    let idx_created = find_col(&[
        "created_at",
        "date",
        "started_at",
        "start_time",
        "meeting_date",
        "timestamp",
    ]);
    let idx_ended = find_col(&["ended_at", "end_time"]);
    let idx_notes = find_col(&[
        "notes",
        "raw_notes",
        "my_notes",
        "user_notes",
        "notes_markdown",
        "notes_plain",
        "private_notes",
    ]);
    let idx_summary = find_col(&[
        "summary",
        "enhanced_notes",
        "ai_notes",
        "enhanced_markdown",
        "panel_content",
        "ai_summary",
        "content",
    ]);
    let idx_transcript = find_col(&["transcript", "full_transcript", "utterances"]);
    let idx_attendees = find_col(&["attendees", "participants", "people", "invitees"]);
    let idx_folders = find_col(&["folders", "folder", "lists", "tags", "workspace"]);

    let mut out = Vec::new();
    for (row_idx, row) in rows.iter().skip(1).enumerate() {
        let get = |opt: Option<usize>| -> String {
            opt.and_then(|i| row.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };

        let title = {
            let t = get(idx_title);
            if t.is_empty() {
                format!("Granola Meeting #{}", row_idx + 1)
            } else {
                t
            }
        };
        let raw_notes = normalize_maybe_html_or_prosemirror(&get(idx_notes));
        let enhanced = normalize_maybe_html_or_prosemirror(&get(idx_summary));
        let transcript_raw = get(idx_transcript);

        if raw_notes.is_empty() && enhanced.is_empty() && transcript_raw.is_empty() {
            continue;
        }

        let started_at = parse_flexible_datetime(&get(idx_created)).unwrap_or_else(Utc::now);
        let ended_at = parse_flexible_datetime(&get(idx_ended));
        let ext_id = {
            let raw = get(idx_id);
            if raw.is_empty() {
                None
            } else {
                Some(raw)
            }
        };
        let attendees = parse_attendees_string(&get(idx_attendees));
        let folders = parse_folder_list_string(&get(idx_folders));
        let segments = parse_transcript_text(&transcript_raw);

        out.push(ParsedGranolaMeeting {
            external_id: ext_id,
            title,
            started_at,
            ended_at,
            raw_user_notes: raw_notes,
            enhanced_markdown: enhanced,
            executive_summary: String::new(),
            attendees,
            folders,
            segments,
        });
    }
    out
}

// =============================================================================
// 2. Granola JSON & Desktop `cache-v3.json` / `cache-v4.json` Parser
// =============================================================================

fn parse_granola_json(content: &str) -> Result<Vec<ParsedGranolaMeeting>> {
    let root: Value = serde_json::from_str(content)?;

    // Case A: Granola desktop cache-v3.json / cache-v4.json (double-encoded `"cache"` string)
    let state_opt: Option<Value> = if let Some(cache_str) = root.get("cache").and_then(|v| v.as_str())
    {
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
            if doc
                .get("deleted_at")
                .map(|v| !v.is_null())
                .unwrap_or(false)
            {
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

    let title = doc
        .get("title")
        .or_else(|| doc.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Granola Meeting".to_string());

    let started_at = doc
        .get("created_at")
        .or_else(|| doc.get("date"))
        .or_else(|| doc.get("started_at"))
        .or_else(|| {
            doc.get("google_calendar_event")
                .and_then(|ev| ev.get("start"))
                .and_then(|s| s.get("dateTime").or_else(|| s.get("date")))
        })
        .and_then(|v| v.as_str())
        .and_then(parse_flexible_datetime)
        .unwrap_or_else(Utc::now);

    let ended_at = doc
        .get("ended_at")
        .or_else(|| {
            doc.get("google_calendar_event")
                .and_then(|ev| ev.get("end"))
                .and_then(|s| s.get("dateTime").or_else(|| s.get("date")))
        })
        .and_then(|v| v.as_str())
        .and_then(parse_flexible_datetime);

    // User raw notes: notes_markdown -> notes (ProseMirror or string) -> notes_plain
    let raw_user_notes = doc
        .get("notes_markdown")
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
        .unwrap_or_default();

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

    // Attendees from `people.attendees`, `people.creator`, `attendees`, `participants`, `google_calendar_event.attendees`
    let mut attendees = Vec::new();
    if let Some(people) = doc.get("people") {
        if let Some(creator) = people.get("creator") {
            push_json_attendee(&mut attendees, creator);
        }
        if let Some(arr) = people.get("attendees").and_then(|v| v.as_array()) {
            for a in arr {
                push_json_attendee(&mut attendees, a);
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
    if let Some(arr) = doc
        .get("google_calendar_event")
        .and_then(|ev| ev.get("attendees"))
        .and_then(|v| v.as_array())
    {
        for a in arr {
            push_json_attendee(&mut attendees, a);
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
                for f in arr.iter().filter_map(|v| v.as_str()) {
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

    // Transcript from external cache map OR inline `transcript` / `utterances`
    let tr_val = external_transcript
        .or_else(|| doc.get("transcript"))
        .or_else(|| doc.get("utterances"));
    let segments = tr_val.map(parse_json_transcript_value).unwrap_or_default();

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
    let email = val
        .get("email")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| s.contains('@'));
    let name = val
        .get("name")
        .or_else(|| val.get("displayName"))
        .or_else(|| {
            val.get("details")
                .and_then(|d| d.get("person"))
                .and_then(|p| p.get("name"))
                .and_then(|n| n.get("fullName"))
        })
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| email.as_deref().map(derive_name_from_email));
    if let Some(n) = name {
        out.push(ParsedAttendee { name: n, email });
    }
}

fn dedup_attendees(list: &mut Vec<ParsedAttendee>) {
    let mut seen: HashSet<String> = HashSet::new();
    list.retain(|a| {
        let key = a
            .email
            .as_deref()
            .map(|e| e.to_lowercase())
            .unwrap_or_else(|| a.name.to_lowercase());
        seen.insert(key)
    });
}

fn parse_json_transcript_value(val: &Value) -> Vec<ParsedSegment> {
    if let Some(s) = val.as_str() {
        return parse_transcript_text(s);
    }
    let arr = match val.as_array() {
        Some(a) => a,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut base_epoch_ms: Option<i64> = None;
    let mut fallback_cursor_ms = 0u64;

    for item in arr {
        let text = item
            .get("text")
            .or_else(|| item.get("content"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .unwrap_or("");
        if text.is_empty() {
            continue;
        }
        let source = item
            .get("source")
            .and_then(|v| v.as_str())
            .unwrap_or("system")
            .to_lowercase();
        let channel = if source == "microphone" || source == "mic" || source == "me" {
            AudioChannel::Microphone
        } else {
            AudioChannel::System
        };
        let speaker_name = item
            .get("speaker")
            .or_else(|| item.get("speaker_name"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if channel == AudioChannel::Microphone {
                    "Ich".to_string()
                } else {
                    "Sprecher 1".to_string()
                }
            });

        let start_ts = item
            .get("start_timestamp")
            .and_then(|v| v.as_str())
            .and_then(parse_flexible_datetime)
            .map(|dt| dt.timestamp_millis());
        let end_ts = item
            .get("end_timestamp")
            .and_then(|v| v.as_str())
            .and_then(parse_flexible_datetime)
            .map(|dt| dt.timestamp_millis());

        let (start_ms, end_ms) = if let Some(st) = start_ts {
            let base = *base_epoch_ms.get_or_insert(st);
            let s_rel = (st - base).max(0) as u64;
            let e_rel = end_ts
                .map(|et| (et - base).max(0) as u64)
                .unwrap_or(s_rel + 3_000)
                .max(s_rel + 1_000);
            fallback_cursor_ms = e_rel;
            (s_rel, e_rel)
        } else if let Some(s_num) = item.get("start_ms").and_then(|v| v.as_u64()) {
            let e_num = item
                .get("end_ms")
                .and_then(|v| v.as_u64())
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
    out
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

fn render_prosemirror_node(node: &Value, out: &mut String, indent: usize, ordered_idx: Option<usize>) {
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
    if trimmed.contains("<p") || trimmed.contains("<li") || trimmed.contains("<h1") || trimmed.contains("<h2") || trimmed.contains("<h3") {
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
        .replace("</i>", "*")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");

    // Strip any remaining tags `<...>`
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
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
                if !item.is_empty() && !folders.iter().any(|f: &String| f.eq_ignore_ascii_case(item))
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
    if (t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')) {
        if t.len() >= 2 {
            return t[1..t.len() - 1].trim().to_string();
        }
    }
    t.to_string()
}

// =============================================================================
// 4. Transcript, Attendee, Date & Pure-Rust ZIP Helpers
// =============================================================================

fn parse_transcript_text(raw: &str) -> Vec<ParsedSegment> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    // Check if the transcript column itself is a JSON array
    if trimmed.starts_with('[') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let segs = parse_json_transcript_value(&val);
            if !segs.is_empty() {
                return segs;
            }
        }
    }

    let mut out = Vec::new();
    let mut cursor_ms = 0u64;

    for line in trimmed.lines() {
        let mut l = line.trim();
        if l.is_empty() || l == "---" {
            continue;
        }
        // Optional leading timestamp like `[00:12]` or `(01:23)` or `00:12`
        let mut parsed_ts: Option<u64> = None;
        if let Some((ts_ms, rest)) = strip_leading_timestamp(l) {
            parsed_ts = Some(ts_ms);
            l = rest.trim();
        }

        // Optional `Speaker:` or `**Speaker**:` or `**Speaker** (01:23):`
        let (speaker, text) = if let Some((spk, body)) = split_speaker_prefix(l) {
            // Check if speaker part itself contains trailing `(MM:SS)`
            let mut clean_spk = spk.replace("**", "").trim().to_string();
            if let Some(p_idx) = clean_spk.rfind('(') {
                if clean_spk.ends_with(')') {
                    let inner = &clean_spk[p_idx + 1..clean_spk.len() - 1];
                    if let Some(ms) = parse_mmss_to_ms(inner) {
                        if parsed_ts.is_none() {
                            parsed_ts = Some(ms);
                        }
                        clean_spk = clean_spk[..p_idx].trim().to_string();
                    }
                }
            }
            (clean_spk, body.trim().to_string())
        } else {
            ("Sprecher 1".to_string(), l.to_string())
        };

        if text.is_empty() {
            continue;
        }
        let spk_low = speaker.to_lowercase();
        let channel = if spk_low == "me" || spk_low == "ich" || spk_low == "microphone" {
            AudioChannel::Microphone
        } else {
            AudioChannel::System
        };
        let start_ms = parsed_ts.unwrap_or(cursor_ms);
        let dur = ((text.split_whitespace().count() as u64) * 420).clamp(2_000, 15_000);
        let end_ms = start_ms + dur;
        cursor_ms = end_ms;

        out.push(ParsedSegment {
            speaker_name: speaker,
            channel,
            start_ms,
            end_ms,
            text,
        });
    }
    out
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
    let (lhs, rhs) = line.split_once(':')?;
    let lhs_clean = lhs.trim();
    if lhs_clean.is_empty()
        || lhs_clean.len() > 48
        || lhs_clean.starts_with("http")
        || lhs_clean.contains("//")
    {
        return None;
    }
    if rhs.trim().is_empty() {
        return None;
    }
    Some((lhs_clean, rhs))
}

fn parse_attendees_string(raw: &str) -> Vec<ParsedAttendee> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
            let mut out = Vec::new();
            for v in arr {
                push_json_attendee(&mut out, &v);
            }
            dedup_attendees(&mut out);
            return out;
        }
    }
    let mut out = Vec::new();
    for part in trimmed.split([',', ';', '\n']) {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        // Handle `Jane Doe <jane@acme.com>` or `Jane Doe (jane@acme.com)`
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
                        email: if email.contains('@') { Some(email) } else { None },
                    });
                    continue;
                }
            }
        }
        if p.contains('@') && !p.contains(' ') {
            out.push(ParsedAttendee {
                name: derive_name_from_email(p),
                email: Some(p.to_string()),
            });
        } else {
            out.push(ParsedAttendee {
                name: p.trim_matches('"').to_string(),
                email: None,
            });
        }
    }
    dedup_attendees(&mut out);
    out
}

fn parse_folder_list_string(raw: &str) -> Vec<String> {
    raw.split([',', ';', '|'])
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

fn parse_flexible_datetime(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%d.%m.%Y %H:%M",
        "%m/%d/%Y %H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(DateTime::from_naive_utc_and_offset(ndt, Utc));
        }
    }
    for fmt in ["%Y-%m-%d", "%d.%m.%Y", "%m/%d/%Y"] {
        if let Ok(nd) = NaiveDate::parse_from_str(s, fmt) {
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
    let cd_offset = u32::from_le_bytes([
        bytes[eocd + 16],
        bytes[eocd + 17],
        bytes[eocd + 18],
        bytes[eocd + 19],
    ]) as usize;

    let mut pos = cd_offset;
    let mut entries = Vec::new();
    for _ in 0..total_entries {
        if pos + 46 > bytes.len() || bytes[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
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
        let entry_name = String::from_utf8_lossy(&bytes[pos + 46..pos + 46 + name_len]).into_owned();
        pos += 46 + name_len + extra_len + comment_len;

        // Skip directories and macOS AppleDouble resource forks
        if entry_name.ends_with('/')
            || entry_name.starts_with("__MACOSX/")
            || entry_name.contains("/._")
            || entry_name.starts_with("._")
        {
            continue;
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
        let data_start = local_offset + 30 + lh_name_len + lh_extra_len;
        let data_end = data_start.saturating_add(comp_size);
        if data_end > bytes.len() {
            continue;
        }
        let raw_slice = &bytes[data_start..data_end];
        let decoded = match method {
            0 => raw_slice.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(raw_slice);
                let mut out = Vec::new();
                if dec.read_to_end(&mut out).is_err() {
                    continue;
                }
                out
            }
            _ => continue,
        };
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
            out.extend_from_slice(&0u32.to_le_bytes()); // crc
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
            cd.extend_from_slice(&0u32.to_le_bytes());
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

        let first = storage.import_granola_files(&[file.clone()], None).unwrap();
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
        assert!(detail.meeting.raw_user_notes.contains("Keep controls simple"));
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
}
