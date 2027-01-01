use crate::search::{
    encode_f32_vec, index_memory_document_precomputed_in_conn, prepare_transcript_index_batch,
    write_precomputed_segments_in_tx, PrecomputedTranscriptDoc,
};
use crate::StorageEngine;
use anyhow::{bail, Context, Result};
use backtext_core::*;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const KV_CLOUD_SYNC_SETTINGS: &str = "cloud_sync_settings";
const KV_CLOUD_SYNC_STATUS: &str = "cloud_sync_status";
const KV_CLOUD_SYNC_REPLICA_META: &str = "cloud_sync_replica_meta";
const KV_MCP_POLICY: &str = "mcp_policy";

const MAX_SYNC_SNAPSHOTS: usize = 1_000;
const MAX_SYNC_EPISODES: usize = 500;
const MAX_SYNC_CLIPBOARD: usize = 500;
const MAX_SYNC_DICTATIONS: usize = 500;
const MAX_SYNC_TASKS: usize = 500;

/// Tables cleared before importing a new replica snapshot (preserving `mcp_audit_logs`
/// and `kv_settings` so remote audit visibility survives normal snapshot refreshes).
const REPLICA_DATA_TABLES: &[&str] = &[
    "memory_fts",
    "memory_vectors",
    "meeting_folder_links",
    "meeting_folders",
    "meeting_participants",
    "transcript_segments",
    "screenshare_frames",
    "meetings",
    "context_tasks",
    "context_snapshots",
    "context_episodes",
    "clipboard_items",
    "dictation_history",
    "persons",
    "custom_vocabulary",
    "learned_preferences",
    "user_profile",
    "recipes",
    // Local-only tables that must never linger in a replica DB:
    "chat_messages",
    "privacy_rules",
    "meeting_note_revisions",
    "speaker_merge_history",
    "meeting_templates",
];

#[derive(serde::Serialize)]
struct HashEnvelope<'a> {
    format_version: u32,
    policy: &'a CloudSyncPolicyProjection,
    payload: &'a CloudSyncPayload,
}

pub fn compute_cloud_sync_hash(
    format_version: u32,
    policy: &CloudSyncPolicyProjection,
    payload: &CloudSyncPayload,
) -> Result<String> {
    let bytes = serde_json::to_vec(&HashEnvelope {
        format_version,
        policy,
        payload,
    })
    .context("Failed to serialize canonical cloud sync payload for hashing")?;
    let digest = Sha256::digest(&bytes);
    Ok(hex::encode(digest))
}

struct PrecomputedIndexDoc {
    doc_id: String,
    source_kind: &'static str,
    title: String,
    body: String,
    snippet: String,
    timestamp: DateTime<Utc>,
    project_tag: Option<String>,
    meta_str: String,
    emb_blob: Vec<u8>,
}

fn sanitize_profile_for_sync(mut profile: UserProfile) -> UserProfile {
    profile.self_voiceprint = None;
    profile.has_self_voiceprint = false;
    profile.self_voiceprint_model = default_voiceprint_model();
    profile
}

fn sanitize_person_for_sync(mut person: Person) -> Person {
    person.voiceprint_samples = 0;
    person.voiceprint_confidence = 0.0;
    person.voiceprint_model = default_voiceprint_model();
    person
}

fn sanitize_meeting_for_sync(mut meeting: Meeting) -> Meeting {
    meeting.raw_user_notes = strip_inline_data_images(&meeting.raw_user_notes);
    meeting.enhanced_markdown = strip_inline_data_images(&meeting.enhanced_markdown);
    meeting.executive_summary = strip_inline_data_images(&meeting.executive_summary);
    meeting
        .participants
        .sort_by(|a, b| a.speaker_label.cmp(&b.speaker_label));
    meeting.folder_ids.sort();
    meeting.folder_ids.dedup();
    meeting
}

fn sanitize_screenshare_for_sync(mut frame: ScreenShareFrame) -> ScreenShareFrame {
    frame.image_data_url = None;
    frame
}

fn sanitize_and_sort_payload(
    payload: &CloudSyncPayload,
    policy: &CloudSyncPolicyProjection,
) -> CloudSyncPayload {
    let mut out = CloudSyncPayload::default();

    if policy.include_profile {
        out.profile = payload.profile.clone().map(sanitize_profile_for_sync);
        out.vocabulary = payload.vocabulary.clone();
        for entry in &mut out.vocabulary {
            // Usage counters are local-only and must not trigger a new push after every dictation.
            entry.use_count = 0;
            entry.last_used_at = None;
        }
        out.vocabulary.sort_by(|a, b| a.id.cmp(&b.id));
        out.learned_preferences = payload
            .learned_preferences
            .iter()
            .filter(|p| p.is_active)
            .cloned()
            .collect();
        out.learned_preferences.sort_by(|a, b| a.id.cmp(&b.id));
    }

    if policy.include_persons {
        out.persons = payload
            .persons
            .iter()
            .cloned()
            .map(sanitize_person_for_sync)
            .collect();
        out.persons.sort_by(|a, b| a.id.cmp(&b.id));
    }

    if policy.include_meetings {
        out.folders = payload.folders.clone();
        out.folders.sort_by(|a, b| a.id.cmp(&b.id));
        for f in &mut out.folders {
            f.auto_series_keys.sort();
            f.auto_series_keys.dedup();
        }

        let mut meetings = Vec::with_capacity(payload.meetings.len());
        for entry in &payload.meetings {
            let mut m = sanitize_meeting_for_sync(entry.meeting.clone());
            let mut transcript = if policy.include_transcripts {
                entry.transcript.clone()
            } else {
                Vec::new()
            };
            transcript.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then_with(|| a.id.cmp(&b.id)));
            let mut screenshares = if policy.include_screenshare_ocr {
                entry
                    .screenshares
                    .iter()
                    .cloned()
                    .map(sanitize_screenshare_for_sync)
                    .collect()
            } else {
                Vec::new()
            };
            screenshares.sort_by(|a, b| {
                a.captured_at_ms
                    .cmp(&b.captured_at_ms)
                    .then_with(|| a.id.cmp(&b.id))
            });
            m.transcript_count = transcript.len();
            m.screenshare_count = screenshares.len();
            meetings.push(CloudSyncMeeting {
                meeting: m,
                transcript,
                screenshares,
            });
        }
        meetings.sort_by(|a, b| {
            a.meeting
                .started_at
                .cmp(&b.meeting.started_at)
                .then_with(|| a.meeting.id.cmp(&b.meeting.id))
        });
        out.meetings = meetings;
    }

    if policy.include_tasks {
        out.context_tasks = payload
            .context_tasks
            .iter()
            .filter(|t| t.status != "dismissed")
            .cloned()
            .collect();
        out.context_tasks.sort_by(|a, b| a.id.cmp(&b.id));
    }

    if policy.include_dictations {
        out.dictations = payload.dictations.clone();
        out.dictations.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    if policy.include_context_snapshots {
        out.context_snapshots = payload.context_snapshots.clone();
        out.context_snapshots.sort_by(|a, b| {
            a.captured_at
                .cmp(&b.captured_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        out.context_episodes = payload.context_episodes.clone();
        out.context_episodes
            .sort_by(|a, b| a.ended_at.cmp(&b.ended_at).then_with(|| a.id.cmp(&b.id)));
    }

    if policy.include_clipboard {
        out.clipboard_items = payload.clipboard_items.clone();
        out.clipboard_items.sort_by(|a, b| {
            a.captured_at
                .cmp(&b.captured_at)
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    if policy.include_recipes {
        out.recipes = payload.recipes.clone();
        out.recipes.sort_by(|a, b| a.id.cmp(&b.id));
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn precompute_doc(
    doc_id: String,
    source_kind: &'static str,
    title: String,
    body: String,
    snippet: String,
    timestamp: DateTime<Utc>,
    project_tag: Option<String>,
    metadata: &serde_json::Value,
) -> Result<PrecomputedIndexDoc> {
    let combined = format!("{title}\n{body}");
    let emb_blob = encode_f32_vec(&embed_text_local_256(&combined));
    let meta_str = serde_json::to_string(metadata)?;
    Ok(PrecomputedIndexDoc {
        doc_id,
        source_kind,
        title,
        body,
        snippet,
        timestamp,
        project_tag,
        meta_str,
        emb_blob,
    })
}

impl StorageEngine {
    pub(crate) fn ensure_replica_policy_initialized(&self) -> Result<()> {
        let has_policy: bool = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM kv_settings WHERE key = ?1)",
                params![KV_MCP_POLICY],
                |r| r.get::<_, i64>(0),
            )? != 0
        };
        if !has_policy {
            self.save_mcp_policy(&empty_replica_mcp_policy())?;
        }
        Ok(())
    }

    pub fn get_cloud_sync_settings(&self) -> Result<CloudSyncSettings> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = ?1",
                params![KV_CLOUD_SYNC_SETTINGS],
                |r| r.get(0),
            )
            .optional()?;
        let settings = match opt {
            Some(raw) => match serde_json::from_str::<CloudSyncSettings>(&raw) {
                Ok(parsed) => parsed.normalized(),
                Err(err) => {
                    eprintln!(
                        "[backtext-storage] Corrupt cloud_sync_settings JSON, failing closed: {err}"
                    );
                    CloudSyncSettings::fail_closed()
                }
            },
            None => CloudSyncSettings::default(),
        };
        Ok(settings)
    }

    pub fn save_cloud_sync_settings(&self, settings: &CloudSyncSettings) -> Result<()> {
        let normalized = settings.normalized();
        let val = serde_json::to_string(&normalized)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![KV_CLOUD_SYNC_SETTINGS, val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_cloud_sync_status(&self) -> Result<CloudSyncStatus> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = ?1",
                params![KV_CLOUD_SYNC_STATUS],
                |r| r.get(0),
            )
            .optional()?;
        let status = opt
            .and_then(|raw| serde_json::from_str::<CloudSyncStatus>(&raw).ok())
            .unwrap_or_default();
        Ok(status)
    }

    pub fn save_cloud_sync_status(&self, status: &CloudSyncStatus) -> Result<()> {
        let val = serde_json::to_string(status)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![KV_CLOUD_SYNC_STATUS, val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_cloud_sync_replica_meta(&self) -> Result<Option<CloudSyncReplicaMeta>> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = ?1",
                params![KV_CLOUD_SYNC_REPLICA_META],
                |r| r.get(0),
            )
            .optional()?;
        Ok(opt.and_then(|raw| serde_json::from_str::<CloudSyncReplicaMeta>(&raw).ok()))
    }

    pub fn set_cloud_sync_replica_meta(&self, meta: &CloudSyncReplicaMeta) -> Result<()> {
        let val = serde_json::to_string(meta)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![KV_CLOUD_SYNC_REPLICA_META, val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Exports a pre-filtered, deterministically hashed snapshot of local data according to
    /// `settings`. Never includes secrets, voiceprints, raw screenshots, inline data images,
    /// chat threads, privacy rules, or local undo histories.
    pub fn export_cloud_sync_snapshot(
        &self,
        settings: &CloudSyncSettings,
        app_version: &str,
        device_name: &str,
    ) -> Result<CloudSyncSnapshot> {
        let policy = settings.policy_projection();
        let now = Utc::now();
        let cutoff = if policy.max_history_days > 0 {
            Some(now - Duration::days(policy.max_history_days as i64))
        } else {
            None
        };

        let mut raw_payload = CloudSyncPayload::default();

        if policy.include_profile {
            raw_payload.profile = Some(self.get_user_profile()?);
            raw_payload.vocabulary = self.list_vocabulary()?;
            raw_payload.learned_preferences = self.list_learned_preferences()?;
        }

        if policy.include_persons {
            raw_payload.persons = self.list_persons()?;
        }

        if policy.include_meetings {
            let all_meetings = self.list_meetings()?;
            let mut linked_folders: HashSet<String> = HashSet::new();
            for m in all_meetings {
                if cutoff.map(|c| m.started_at < c).unwrap_or(false) {
                    continue;
                }
                let Some(detail) = self.get_meeting_detail(&m.id)? else {
                    continue;
                };
                for fid in &detail.meeting.folder_ids {
                    linked_folders.insert(fid.clone());
                }
                raw_payload.meetings.push(CloudSyncMeeting {
                    meeting: detail.meeting,
                    transcript: if policy.include_transcripts {
                        detail.transcript
                    } else {
                        Vec::new()
                    },
                    screenshares: if policy.include_screenshare_ocr {
                        detail.screenshares
                    } else {
                        Vec::new()
                    },
                });
            }
            raw_payload.folders = self
                .list_meeting_folders()?
                .into_iter()
                .filter(|f| linked_folders.contains(&f.id))
                .collect();
        }

        if policy.include_tasks {
            raw_payload.context_tasks = self
                .list_context_tasks(None, MAX_SYNC_TASKS)?
                .into_iter()
                .filter(|t| {
                    t.status != "dismissed"
                        && (t.status == "accepted"
                            || cutoff.map(|c| t.created_at >= c).unwrap_or(true))
                })
                .collect();
        }

        if policy.include_dictations {
            raw_payload.dictations = self
                .list_dictation_history(MAX_SYNC_DICTATIONS)?
                .into_iter()
                .filter(|d| cutoff.map(|c| d.created_at >= c).unwrap_or(true))
                .map(|d| DictationEntry { context: None, ..d })
                .collect();
        }

        if policy.include_context_snapshots {
            raw_payload.context_snapshots = self
                .list_recent_snapshots(MAX_SYNC_SNAPSHOTS)?
                .into_iter()
                .filter(|s| cutoff.map(|c| s.captured_at >= c).unwrap_or(true))
                .collect();
            raw_payload.context_episodes = self
                .list_context_episodes(MAX_SYNC_EPISODES)?
                .into_iter()
                .filter(|e| cutoff.map(|c| e.ended_at >= c).unwrap_or(true))
                .collect();
        }

        if policy.include_clipboard {
            raw_payload.clipboard_items = self
                .list_clipboard_items(MAX_SYNC_CLIPBOARD)?
                .into_iter()
                .filter(|c| cutoff.map(|cut| c.captured_at >= cut).unwrap_or(true))
                .collect();
        }

        if policy.include_recipes {
            raw_payload.recipes = self.list_recipes()?;
        }

        let payload = sanitize_and_sort_payload(&raw_payload, &policy);
        let counts = payload.counts();
        let content_hash = compute_cloud_sync_hash(CLOUD_SYNC_FORMAT_VERSION, &policy, &payload)?;
        let clean_device: String = device_name.trim().chars().take(80).collect();

        Ok(CloudSyncSnapshot {
            format_version: CLOUD_SYNC_FORMAT_VERSION,
            app_version: app_version.to_string(),
            exported_at: now,
            device_name: if clean_device.is_empty() {
                "Mac".to_string()
            } else {
                clean_device
            },
            content_hash,
            policy,
            counts,
            payload,
        })
    }

    /// Atomically replaces all data inside a replica DB with `snapshot` (verifying format version
    /// and SHA-256 `content_hash`, precomputing embeddings outside the SQLite lock, and preserving
    /// `mcp_audit_logs`).
    pub fn import_cloud_sync_snapshot(
        &self,
        snapshot: &CloudSyncSnapshot,
    ) -> Result<CloudSyncReplicaMeta> {
        if snapshot.format_version != CLOUD_SYNC_FORMAT_VERSION {
            bail!(
                "Unsupported cloud sync format_version {} (expected {})",
                snapshot.format_version,
                CLOUD_SYNC_FORMAT_VERSION
            );
        }

        let wire_hash =
            compute_cloud_sync_hash(snapshot.format_version, &snapshot.policy, &snapshot.payload)?;
        if !snapshot.content_hash.eq_ignore_ascii_case(&wire_hash) {
            bail!("Cloud sync snapshot content_hash mismatch (expected {wire_hash})");
        }

        // Defense-in-depth re-sanitization against unexpected voiceprints, images, or disabled categories.
        let payload = sanitize_and_sort_payload(&snapshot.payload, &snapshot.policy);
        let counts = payload.counts();
        let now = Utc::now();

        // Precompute all FTS5/vector embeddings and task embeddings before acquiring the DB mutex.
        let mut index_docs: Vec<PrecomputedIndexDoc> = Vec::new();
        let mut all_segments: Vec<TranscriptSegment> = Vec::new();

        for entry in &payload.meetings {
            let m = &entry.meeting;
            if !m.executive_summary.is_empty()
                || !m.enhanced_markdown.is_empty()
                || !m.raw_user_notes.is_empty()
            {
                let body = format!(
                    "{}\n{}\n{}",
                    m.executive_summary, m.enhanced_markdown, m.raw_user_notes
                );
                let snippet = if !m.executive_summary.is_empty() {
                    m.executive_summary.clone()
                } else {
                    m.raw_user_notes.chars().take(220).collect()
                };
                index_docs.push(precompute_doc(
                    format!("meeting:{}", m.id),
                    "meeting",
                    m.title.clone(),
                    body,
                    snippet,
                    m.started_at,
                    m.project_tag.clone(),
                    &serde_json::json!({ "meeting_id": m.id, "app": m.detected_app }),
                )?);
            }
            all_segments.extend(entry.transcript.iter().cloned());
            for frame in &entry.screenshares {
                index_docs.push(precompute_doc(
                    format!("screenshare:{}", frame.id),
                    "screenshare",
                    frame.slide_title.clone(),
                    frame.ocr_text.clone(),
                    frame.ocr_text.chars().take(240).collect(),
                    m.started_at,
                    m.project_tag.clone(),
                    &serde_json::json!({
                        "meeting_id": frame.meeting_id,
                        "captured_at_ms": frame.captured_at_ms,
                        "presenter": frame.presenter_name,
                    }),
                )?);
            }
        }

        let precomputed_segments: Vec<Option<PrecomputedTranscriptDoc>> =
            prepare_transcript_index_batch(&all_segments)?;

        for snap in &payload.context_snapshots {
            index_docs.push(precompute_doc(
                format!("snapshot:{}", snap.id),
                "screen_context",
                format!("{} — {}", snap.app_name, snap.window_title),
                snap.extracted_text.clone(),
                snap.extracted_text.chars().take(220).collect(),
                snap.captured_at,
                snap.project_tag.clone(),
                &serde_json::json!({
                    "app": snap.app_name,
                    "url": snap.browser_url,
                    "method": snap.extraction_method.as_str(),
                }),
            )?);
        }

        for ep in &payload.context_episodes {
            index_docs.push(precompute_doc(
                format!("episode:{}", ep.id),
                "episode",
                ep.title.clone(),
                format!(
                    "{}\nApps: {}\nURLs: {}",
                    ep.summary,
                    ep.primary_apps.join(", "),
                    ep.urls.join(" ")
                ),
                ep.summary.clone(),
                ep.ended_at,
                ep.project_tag.clone(),
                &serde_json::json!({ "apps": ep.primary_apps, "urls": ep.urls }),
            )?);
        }

        for clip in &payload.clipboard_items {
            index_docs.push(precompute_doc(
                format!("clipboard:{}", clip.id),
                "clipboard",
                format!("Clipboard ({})", clip.source_app),
                clip.text_preview.clone(),
                clip.text_preview.chars().take(200).collect(),
                clip.captured_at,
                clip.project_tag.clone(),
                &serde_json::json!({ "source_app": clip.source_app, "kind": clip.content_kind }),
            )?);
        }

        let task_embeddings: Vec<Vec<u8>> = payload
            .context_tasks
            .iter()
            .map(|t| encode_f32_vec(&embed_text_local_256(&t.task)))
            .collect();

        let replica_policy = snapshot.policy.to_replica_mcp_policy();
        let replica_policy_json = serde_json::to_string(&replica_policy)?;
        let clean_device: String = snapshot.device_name.trim().chars().take(80).collect();
        let meta = CloudSyncReplicaMeta {
            last_synced_at: snapshot.exported_at,
            last_checked_at: now,
            device_name: if clean_device.is_empty() {
                "Mac".to_string()
            } else {
                clean_device
            },
            app_version: snapshot.app_version.clone(),
            content_hash: wire_hash,
            counts,
            policy: snapshot.policy.clone(),
        };
        let meta_json = serde_json::to_string(&meta)?;

        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;

        for table in REPLICA_DATA_TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }

        if let Some(ref p) = payload.profile {
            let projects_json = serde_json::to_string(&p.active_projects)?;
            tx.execute(
                "INSERT INTO user_profile (
                    id, display_name, email, role, organization, ui_language,
                    preferred_output_language, writing_style, tone_instructions,
                    active_projects_json, self_voiceprint_blob, self_voiceprint_model,
                    auto_record_meetings, consent_reminder_enabled, retention_days,
                    meeting_content_width, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    p.id,
                    p.display_name,
                    p.email,
                    p.role,
                    p.organization,
                    p.ui_language.as_code(),
                    p.preferred_output_language.as_code(),
                    p.writing_style,
                    p.tone_instructions,
                    projects_json,
                    default_voiceprint_model(),
                    p.auto_record_meetings as i64,
                    p.consent_reminder_enabled as i64,
                    p.retention_days,
                    p.meeting_content_width,
                    p.updated_at.to_rfc3339(),
                ],
            )?;
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO custom_vocabulary (
                    id, term, phonetic_hint, category, project_tag,
                    misspellings_json, source, use_count, last_used_at, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            for v in &payload.vocabulary {
                let normalized_misspellings = normalize_misspellings(&v.term, &v.misspellings);
                let misspellings_json = serde_json::to_string(&normalized_misspellings)?;
                let source = if v.source.trim().is_empty() {
                    "manual"
                } else {
                    v.source.trim()
                };
                stmt.execute(params![
                    v.id,
                    v.term,
                    v.phonetic_hint,
                    v.category,
                    v.project_tag,
                    misspellings_json,
                    source,
                    v.use_count as i64,
                    v.last_used_at.map(|d| d.to_rfc3339()),
                    v.created_at.to_rfc3339(),
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO learned_preferences (id, category, fact_text, confidence, source_ref, is_active, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for lp in &payload.learned_preferences {
                stmt.execute(params![
                    lp.id,
                    lp.category,
                    lp.fact_text,
                    lp.confidence,
                    lp.source_ref,
                    lp.is_active as i64,
                    lp.created_at.to_rfc3339(),
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO persons (
                    id, full_name, email, company, role_notes, voiceprint_blob,
                    voiceprint_model, voiceprint_samples, voiceprint_confidence,
                    open_commitments_json, last_seen_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, 0, 0.0, ?7, ?8)",
            )?;
            for person in &payload.persons {
                let commitments_json = serde_json::to_string(&person.open_commitments)?;
                stmt.execute(params![
                    person.id,
                    person.full_name,
                    person.email,
                    person.company,
                    person.role_notes,
                    default_voiceprint_model(),
                    commitments_json,
                    person.last_seen_at.map(|d| d.to_rfc3339()),
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO meeting_folders (id, name, color, description, auto_series_keys_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for folder in &payload.folders {
                let keys_json = serde_json::to_string(&folder.auto_series_keys)?;
                stmt.execute(params![
                    folder.id,
                    folder.name,
                    folder.color,
                    folder.description,
                    keys_json,
                    folder.created_at.to_rfc3339(),
                ])?;
            }
        }

        {
            let mut m_stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO meetings (
                    id, title, calendar_event_id, detected_app, project_tag,
                    started_at, ended_at, status, template_id, prep_brief,
                    raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                    calendar_description
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            let mut p_stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms,
                    voiceprint_blob, voiceprint_model
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10)",
            )?;
            let mut fl_stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
            )?;
            let mut ss_stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO screenshare_frames (
                    id, meeting_id, captured_at_ms, presenter_name, dhash_hex,
                    image_data_url, ocr_text, slide_title
                 ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7)",
            )?;

            for entry in &payload.meetings {
                let m = &entry.meeting;
                let actions_json = serde_json::to_string(&m.action_items)?;
                m_stmt.execute(params![
                    m.id,
                    m.title,
                    m.calendar_event_id,
                    m.detected_app,
                    m.project_tag,
                    m.started_at.to_rfc3339(),
                    m.ended_at.map(|d| d.to_rfc3339()),
                    m.status.as_str(),
                    m.template_id,
                    m.prep_brief,
                    m.raw_user_notes,
                    m.executive_summary,
                    m.enhanced_markdown,
                    actions_json,
                    m.calendar_description,
                ])?;
                for part in &m.participants {
                    p_stmt.execute(params![
                        m.id,
                        part.speaker_label,
                        part.display_name,
                        part.person_id,
                        part.email,
                        part.is_self as i64,
                        part.identification_source.as_str(),
                        part.confidence,
                        part.talk_time_ms as i64,
                        default_voiceprint_model(),
                    ])?;
                }
                for fid in &m.folder_ids {
                    fl_stmt.execute(params![m.id, fid])?;
                }
                for frame in &entry.screenshares {
                    ss_stmt.execute(params![
                        frame.id,
                        frame.meeting_id,
                        frame.captured_at_ms as i64,
                        frame.presenter_name,
                        frame.dhash_hex,
                        frame.ocr_text,
                        frame.slide_title,
                    ])?;
                }
            }
        }

        if !all_segments.is_empty() {
            write_precomputed_segments_in_tx(&tx, &all_segments, &precomputed_segments, now)?;
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO context_tasks (
                    id, task, owner, requester, due_hint, project_tag, status, confidence,
                    direction, extraction_mode, rationale, evidence_quote, source_kind, source_app,
                    source_window_title, source_url, source_snapshot_id, source_episode_id,
                    fingerprint_hash, embedding_blob, notified_at, created_at, updated_at, expires_at,
                    completed_at, completion_source, completion_evidence, completion_app
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                    ?9, ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17, ?18,
                    ?19, ?20, ?21, ?22, ?23, ?24,
                    ?25, ?26, ?27, ?28
                 )",
            )?;
            for (t, emb) in payload.context_tasks.iter().zip(task_embeddings.iter()) {
                stmt.execute(params![
                    t.id,
                    t.task,
                    t.owner,
                    t.requester,
                    t.due_hint,
                    t.project_tag,
                    t.status,
                    t.confidence,
                    t.direction,
                    t.extraction_mode,
                    t.rationale,
                    t.evidence_quote,
                    t.source_kind,
                    t.source_app,
                    t.source_window_title,
                    t.source_url,
                    t.source_snapshot_id,
                    t.source_episode_id,
                    t.fingerprint_hash,
                    emb,
                    t.notified_at.map(|d| d.to_rfc3339()),
                    t.created_at.to_rfc3339(),
                    t.updated_at.to_rfc3339(),
                    t.expires_at.map(|d| d.to_rfc3339()),
                    t.completed_at.map(|d| d.to_rfc3339()),
                    t.completion_source,
                    t.completion_evidence,
                    t.completion_app,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO dictation_history (id, raw_text, cleaned_text, target_app, duration_ms, pasted, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for d in &payload.dictations {
                stmt.execute(params![
                    d.id,
                    d.raw_text,
                    d.cleaned_text,
                    d.target_app,
                    d.duration_ms as i64,
                    d.pasted as i64,
                    d.created_at.to_rfc3339(),
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO context_snapshots (
                    id, captured_at, app_bundle_id, app_name, window_title, browser_url,
                    dwell_ms, dhash_hex, extracted_text, extraction_method,
                    relevance_score, project_tag, redacted_secrets_count, episode_id
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?;
            for s in &payload.context_snapshots {
                stmt.execute(params![
                    s.id,
                    s.captured_at.to_rfc3339(),
                    s.app_bundle_id,
                    s.app_name,
                    s.window_title,
                    s.browser_url,
                    s.dwell_ms as i64,
                    s.dhash_hex,
                    s.extracted_text,
                    s.extraction_method.as_str(),
                    s.relevance_score,
                    s.project_tag,
                    s.redacted_secrets_count as i64,
                    s.episode_id,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO context_episodes (
                    id, started_at, ended_at, title, summary,
                    primary_apps_json, urls_json, project_tag, importance_score, snapshot_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            for ep in &payload.context_episodes {
                let apps_json = serde_json::to_string(&ep.primary_apps)?;
                let urls_json = serde_json::to_string(&ep.urls)?;
                stmt.execute(params![
                    ep.id,
                    ep.started_at.to_rfc3339(),
                    ep.ended_at.to_rfc3339(),
                    ep.title,
                    ep.summary,
                    apps_json,
                    urls_json,
                    ep.project_tag,
                    ep.importance_score,
                    ep.snapshot_count as i64,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO clipboard_items (
                    id, captured_at, source_app, content_kind, text_preview,
                    content_hash, relevance_score, project_tag
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for c in &payload.clipboard_items {
                stmt.execute(params![
                    c.id,
                    c.captured_at.to_rfc3339(),
                    c.source_app,
                    c.content_kind,
                    c.text_preview,
                    c.content_hash,
                    c.relevance_score,
                    c.project_tag,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO recipes (
                    id, slug, name_de, name_en, description_de, description_en,
                    icon_key, scope, prompt_template, preferred_model,
                    is_builtin, is_favorite, usage_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for r in &payload.recipes {
                stmt.execute(params![
                    r.id,
                    r.slug,
                    r.name_de,
                    r.name_en,
                    r.description_de,
                    r.description_en,
                    r.icon_key,
                    r.scope.as_str(),
                    r.prompt_template,
                    r.preferred_model,
                    r.is_builtin as i64,
                    r.is_favorite as i64,
                    r.usage_count as i64,
                ])?;
            }
        }

        for doc in &index_docs {
            index_memory_document_precomputed_in_conn(
                &tx,
                &doc.doc_id,
                doc.source_kind,
                &doc.title,
                &doc.body,
                &doc.snippet,
                doc.timestamp,
                doc.project_tag.as_deref(),
                &doc.meta_str,
                &doc.emb_blob,
            )?;
        }

        let now_str = now.to_rfc3339();
        tx.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![KV_MCP_POLICY, replica_policy_json, now_str],
        )?;
        tx.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![KV_CLOUD_SYNC_REPLICA_META, meta_json, now_str],
        )?;

        tx.commit()?;
        Ok(meta)
    }

    /// Kill-switch: atomically erases all synced data, audit logs, and replica metadata,
    /// resetting `mcp_policy` to the safe empty replica defaults.
    pub fn clear_cloud_sync_replica(&self) -> Result<()> {
        let empty_policy_json = serde_json::to_string(&empty_replica_mcp_policy())?;
        let now_str = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        for table in REPLICA_DATA_TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.execute("DELETE FROM mcp_audit_logs", [])?;
        tx.execute("DELETE FROM kv_settings", [])?;
        tx.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
            params![KV_MCP_POLICY, empty_policy_json, now_str],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_projection_stays_v1_compatible_and_ignores_local_usage() {
        let mut entry: VocabularyEntry = serde_json::from_value(serde_json::json!({
            "id": "voc_1", "term": "Backtext", "phonetic_hint": null, "category": "Produkt",
            "project_tag": null, "created_at": "2026-12-30T10:00:00Z"
        }))
        .unwrap();
        let policy = CloudSyncPolicyProjection {
            include_profile: true,
            ..CloudSyncSettings::default().policy_projection()
        };
        let hash = |e: &VocabularyEntry| {
            let payload = sanitize_and_sort_payload(
                &CloudSyncPayload {
                    vocabulary: vec![e.clone()],
                    ..Default::default()
                },
                &policy,
            );
            // Replicas older than schema v7 know none of these keys and would hash differently.
            let json = serde_json::to_value(&payload.vocabulary[0]).unwrap();
            for key in ["misspellings", "source", "use_count", "last_used_at"] {
                assert!(json.get(key).is_none(), "{key} must be omitted");
            }
            compute_cloud_sync_hash(CLOUD_SYNC_FORMAT_VERSION, &policy, &payload).unwrap()
        };
        let before = hash(&entry);
        entry.use_count = 7;
        entry.last_used_at = Some(Utc::now());
        assert_eq!(before, hash(&entry));
    }

    fn sample_meeting(id: &str, started_at: DateTime<Utc>, title: &str) -> Meeting {
        Meeting {
            id: id.to_string(),
            title: title.to_string(),
            calendar_event_id: None,
            detected_app: "Zoom".to_string(),
            project_tag: Some("alpha".to_string()),
            started_at,
            ended_at: Some(started_at + Duration::minutes(30)),
            status: MeetingStatus::Completed,
            template_id: "general".to_string(),
            prep_brief: Some("Prep brief".to_string()),
            calendar_description: None,
            raw_user_notes: "Hello ![img](data:image/png;base64,AAAA) world".to_string(),
            executive_summary: "Discussed Zephyr migration".to_string(),
            enhanced_markdown: "# Notes\nZephyr rollout ![p](data:image/jpeg;base64,BBBB)"
                .to_string(),
            action_items: vec![],
            participants: vec![MeetingParticipant {
                speaker_label: "S1".to_string(),
                display_name: "Luka".to_string(),
                person_id: None,
                email: Some("luka@example.com".to_string()),
                is_self: true,
                identification_source: IdentificationSource::MicSelf,
                confidence: 1.0,
                talk_time_ms: 10_000,
            }],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: Some(1_800_000),
        }
    }

    #[test]
    fn replica_starts_completely_empty_without_demo_data() {
        let replica = StorageEngine::open_in_memory_replica().unwrap();
        assert!(replica.list_meetings().unwrap().is_empty());
        assert!(replica.list_persons().unwrap().is_empty());
        assert!(replica.list_recent_snapshots(10).unwrap().is_empty());
        assert!(replica.list_recipes().unwrap().is_empty());
        assert!(replica.get_cloud_sync_replica_meta().unwrap().is_none());
        let pol = replica.get_mcp_policy().unwrap();
        assert!(pol.enabled);
        assert!(!pol.allow_agent_writeback);
        assert!(!pol.allow_live_context);
        assert!(!pol.allow_raw_transcripts);
        assert!(!pol.allow_clipboard);
    }

    #[test]
    fn export_and_import_strip_sensitive_fields_honor_filters_and_rebuild_search() {
        let master = StorageEngine::open_in_memory().unwrap();
        let now = Utc::now();

        let mut profile = master.get_user_profile().unwrap();
        profile.display_name = "Ada".to_string();
        master.save_user_profile(&profile).unwrap();
        master.save_self_voiceprint_embedding(&[0.42; 16]).unwrap();

        let person = Person {
            id: "per_test_1".to_string(),
            full_name: "Grace Hopper".to_string(),
            email: Some("grace@example.com".to_string()),
            company: Some("Navy".to_string()),
            role_notes: "Compiler lead".to_string(),
            voiceprint_samples: 0,
            voiceprint_confidence: 0.0,
            voiceprint_model: default_voiceprint_model(),
            meeting_count: 0,
            open_commitments: vec!["Review spec".to_string()],
            last_seen_at: Some(now),
        };
        master.upsert_person(&person).unwrap();
        master
            .save_person_voiceprint("per_test_1", &[0.1; 16], 3, 0.92)
            .unwrap();

        let recent_m = sample_meeting("mtg_recent", now - Duration::days(2), "Zephyr Review");
        let old_m = sample_meeting("mtg_old", now - Duration::days(200), "Ancient Kickoff");
        master.save_meeting(&recent_m).unwrap();
        master.save_meeting(&old_m).unwrap();

        master
            .insert_transcript_segment(&TranscriptSegment {
                id: "seg_secret_1".to_string(),
                meeting_id: "mtg_recent".to_string(),
                speaker_label: "S1".to_string(),
                speaker_name: "Luka".to_string(),
                person_id: None,
                channel: AudioChannel::Microphone,
                start_ms: 0,
                end_ms: 2000,
                text: "QuantumBanana transcript line".to_string(),
                confidence: 0.99,
            })
            .unwrap();

        master
            .insert_screenshare_frame(&ScreenShareFrame {
                id: "ss_1".to_string(),
                meeting_id: "mtg_recent".to_string(),
                captured_at_ms: 1000,
                presenter_name: Some("Grace".to_string()),
                dhash_hex: "deadbeef".to_string(),
                image_data_url: Some("data:image/png;base64,HUGEIMAGE".to_string()),
                ocr_text: "Slide OCR: Nebula Architecture".to_string(),
                slide_title: "Architecture".to_string(),
            })
            .unwrap();

        master
            .insert_context_task_for_test("task_acc", "accepted", now - Duration::days(180))
            .unwrap();
        master
            .insert_context_task_for_test("task_dis", "dismissed", now - Duration::days(1))
            .unwrap();

        let settings = CloudSyncSettings {
            enabled: true,
            max_history_days: 30,
            include_meetings: true,
            include_transcripts: false,
            include_screenshare_ocr: true,
            include_tasks: true,
            include_persons: true,
            include_profile: true,
            include_recipes: true,
            include_dictations: false,
            include_context_snapshots: false,
            include_clipboard: false,
            ..Default::default()
        };

        let snap1 = master
            .export_cloud_sync_snapshot(&settings, "1.9.10", "MacBook Pro")
            .unwrap();
        let snap2 = master
            .export_cloud_sync_snapshot(&settings, "1.9.10", "MacBook Pro")
            .unwrap();
        assert_eq!(snap1.content_hash, snap2.content_hash);
        assert!(snap1
            .payload
            .meetings
            .iter()
            .any(|m| m.meeting.id == "mtg_recent"));
        assert!(!snap1
            .payload
            .meetings
            .iter()
            .any(|m| m.meeting.id == "mtg_old"));
        assert_eq!(snap1.counts.transcript_segments, 0);
        assert!(snap1.payload.clipboard_items.is_empty());
        assert!(snap1.payload.context_snapshots.is_empty());
        assert!(snap1
            .payload
            .context_tasks
            .iter()
            .any(|t| t.id == "task_acc"));
        assert!(!snap1
            .payload
            .context_tasks
            .iter()
            .any(|t| t.id == "task_dis"));
        assert!(!snap1.payload.profile.as_ref().unwrap().has_self_voiceprint);

        let wire_json = serde_json::to_string(&snap1).unwrap();
        assert!(!wire_json.contains("HUGEIMAGE"));
        assert!(!wire_json.contains("AAAA"));
        assert!(!wire_json.contains("BBBB"));
        assert!(!wire_json.contains("QuantumBanana"));
        assert!(!wire_json.contains("\"self_voiceprint\":"));

        let replica = StorageEngine::open_in_memory_replica().unwrap();
        // Record an audit entry before import and verify normal import preserves it.
        replica
            .record_mcp_audit(&McpAuditEntry {
                id: "aud_keep".to_string(),
                client_name: "hermes-agent".to_string(),
                transport: "remote-streamable-http".to_string(),
                tool_name: "list_meetings".to_string(),
                query_summary: "".to_string(),
                items_returned: 0,
                duration_ms: 2,
                allowed: true,
                created_at: now,
            })
            .unwrap();

        let meta = replica.import_cloud_sync_snapshot(&snap1).unwrap();
        assert_eq!(meta.device_name, "MacBook Pro");
        assert_eq!(meta.content_hash, snap1.content_hash);
        assert_eq!(replica.list_mcp_audit_logs(10).unwrap().len(), 1);

        let hits = replica
            .search_hybrid("Zephyr", 5, None, None, None)
            .unwrap();
        assert!(hits
            .iter()
            .any(|h| h.source_kind == "meeting" && h.snippet.contains("Zephyr")));
        let ocr_hits = replica
            .search_hybrid("Nebula", 5, None, None, None)
            .unwrap();
        assert!(ocr_hits
            .iter()
            .any(|h| h.source_kind == "screenshare" && h.snippet.contains("Nebula")));
        let tr_hits = replica
            .search_hybrid("QuantumBanana", 5, Some("transcript"), None, None)
            .unwrap();
        assert!(tr_hits.is_empty());
        assert!(!hits.iter().any(|h| h.snippet.contains("QuantumBanana")));
        assert!(replica
            .get_meeting_detail("mtg_recent")
            .unwrap()
            .unwrap()
            .transcript
            .is_empty());

        let rep_profile = replica.get_user_profile().unwrap();
        assert!(!rep_profile.has_self_voiceprint);
        assert!(rep_profile.self_voiceprint.is_none());

        let rep_pol = replica.get_mcp_policy().unwrap();
        assert!(!rep_pol.allow_agent_writeback);
        assert!(!rep_pol.allow_raw_transcripts);
        assert!(rep_pol.allow_screenshare_ocr);
        assert!(!rep_pol.allow_live_context);

        // Tampered hash & unsupported version fail closed.
        let mut tampered = snap1.clone();
        tampered.content_hash = "0".repeat(64);
        assert!(replica.import_cloud_sync_snapshot(&tampered).is_err());

        let mut future = snap1.clone();
        future.format_version = CLOUD_SYNC_FORMAT_VERSION + 1;
        assert!(replica.import_cloud_sync_snapshot(&future).is_err());

        // Kill-switch wipes everything including audit logs & metadata.
        replica.clear_cloud_sync_replica().unwrap();
        assert!(replica.list_meetings().unwrap().is_empty());
        assert!(replica.list_mcp_audit_logs(10).unwrap().is_empty());
        assert!(replica.get_cloud_sync_replica_meta().unwrap().is_none());
        assert!(replica
            .search_hybrid("Zephyr", 5, None, None, None)
            .unwrap()
            .is_empty());
    }

    impl StorageEngine {
        fn insert_context_task_for_test(
            &self,
            id: &str,
            status: &str,
            created_at: DateTime<Utc>,
        ) -> Result<()> {
            let task = ContextTask {
                id: id.to_string(),
                task: format!("Follow up {id}"),
                owner: "Me".to_string(),
                requester: None,
                due_hint: None,
                project_tag: Some("alpha".to_string()),
                status: status.to_string(),
                confidence: 0.9,
                direction: "self_commitment".to_string(),
                extraction_mode: "offline_rule".to_string(),
                rationale: "test".to_string(),
                evidence_quote: "quote".to_string(),
                source_kind: "email".to_string(),
                source_app: "Mail".to_string(),
                source_window_title: "Inbox".to_string(),
                source_url: None,
                source_snapshot_id: None,
                source_episode_id: None,
                fingerprint_hash: format!("fp_{id}"),
                notified_at: None,
                created_at,
                updated_at: created_at,
                expires_at: None,
                completed_at: None,
                completion_source: None,
                completion_evidence: None,
                completion_app: None,
                has_screenshot: false,
            };
            self.upsert_context_task(&task, &[])
        }
    }
}
