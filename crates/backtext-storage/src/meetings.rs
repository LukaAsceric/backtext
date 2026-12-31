use crate::search::{
    delete_memory_docs_in_conn, encode_f32_vec, index_memory_document_in_conn,
    index_memory_document_precomputed_in_conn, prepare_transcript_index_batch,
    write_precomputed_segments_in_tx,
};
use crate::{parse_dt, seed, StorageEngine};
use anyhow::Result;
use backtext_core::*;
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use std::collections::HashMap;

fn compute_meeting_duration_ms(
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    max_transcript_end_ms: Option<i64>,
) -> Option<u64> {
    if let Some(end) = ended_at {
        let diff = (end - started_at).num_milliseconds();
        if diff > 0 {
            return Some(diff as u64);
        }
    }
    max_transcript_end_ms
        .filter(|&ms| ms > 0)
        .map(|ms| ms as u64)
}

impl StorageEngine {
    // -------------------------------------------------------------------------
    // Meetings, Transcripts & Screen-Sharing Frames
    // -------------------------------------------------------------------------

    pub fn save_meeting(&self, meeting: &Meeting) -> Result<()> {
        let actions_json = serde_json::to_string(&meeting.action_items)?;
        let ended_str = meeting.ended_at.map(|d| d.to_rfc3339());
        let should_index = !meeting.executive_summary.is_empty()
            || !meeting.enhanced_markdown.is_empty()
            || !meeting.raw_user_notes.is_empty();
        let index_pre = if should_index {
            let clean_notes = strip_inline_data_images(&meeting.raw_user_notes);
            let body = format!(
                "{}\n{}\n{}",
                meeting.executive_summary, meeting.enhanced_markdown, clean_notes
            );
            let snippet = if !meeting.executive_summary.is_empty() {
                meeting.executive_summary.clone()
            } else {
                clean_notes.chars().take(220).collect()
            };
            let combined = format!("{}\n{body}", meeting.title);
            let emb_blob = encode_f32_vec(&embed_text_local_256(&combined));
            let meta_str = serde_json::to_string(&serde_json::json!({
                "meeting_id": meeting.id,
                "app": meeting.detected_app
            }))?;
            Some((body, snippet, emb_blob, meta_str))
        } else {
            None
        };
        let series_key = compute_series_key(&meeting.title);

        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO meetings (
                id, title, calendar_event_id, detected_app, project_tag,
                started_at, ended_at, status, template_id, prep_brief,
                raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                calendar_description
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                detected_app = excluded.detected_app,
                project_tag = excluded.project_tag,
                ended_at = excluded.ended_at,
                status = excluded.status,
                template_id = excluded.template_id,
                prep_brief = excluded.prep_brief,
                raw_user_notes = excluded.raw_user_notes,
                executive_summary = excluded.executive_summary,
                enhanced_markdown = excluded.enhanced_markdown,
                action_items_json = excluded.action_items_json,
                calendar_description = COALESCE(excluded.calendar_description, meetings.calendar_description)",
            params![
                meeting.id,
                meeting.title,
                meeting.calendar_event_id,
                meeting.detected_app,
                meeting.project_tag,
                meeting.started_at.to_rfc3339(),
                ended_str,
                meeting.status.as_str(),
                meeting.template_id,
                meeting.prep_brief,
                meeting.raw_user_notes,
                meeting.executive_summary,
                meeting.enhanced_markdown,
                actions_json,
                meeting.calendar_description,
            ],
        )?;

        {
            let mut p_stmt = tx.prepare_cached(
                "INSERT INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(meeting_id, speaker_label) DO UPDATE SET
                    display_name = excluded.display_name,
                    person_id = COALESCE(excluded.person_id, meeting_participants.person_id),
                    email = COALESCE(excluded.email, meeting_participants.email),
                    identification_source = excluded.identification_source,
                    confidence = excluded.confidence,
                    talk_time_ms = excluded.talk_time_ms",
            )?;
            for part in &meeting.participants {
                p_stmt.execute(params![
                    meeting.id,
                    part.speaker_label,
                    part.display_name,
                    part.person_id,
                    part.email,
                    part.is_self as i64,
                    part.identification_source.as_str(),
                    part.confidence,
                    part.talk_time_ms as i64,
                ])?;
            }
        }

        // Persist explicit folder links
        {
            let mut fl_stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
            )?;
            for fid in &meeting.folder_ids {
                let _ = fl_stmt.execute(params![meeting.id, fid]);
            }

            // Auto-link any folder whose auto_series_keys contains this meeting's recurring series_key
            if let Some(skey) = series_key {
                let mut f_stmt =
                    tx.prepare("SELECT id, auto_series_keys_json FROM meeting_folders")?;
                let folder_rules: Vec<(String, Vec<String>)> = f_stmt
                    .query_map([], |r| {
                        let id: String = r.get(0)?;
                        let json_str: String = r.get(1)?;
                        let keys: Vec<String> = serde_json::from_str(&json_str).unwrap_or_default();
                        Ok((id, keys))
                    })?
                    .filter_map(|r| r.ok())
                    .collect();
                for (fid, keys) in folder_rules {
                    if keys.iter().any(|k| k.eq_ignore_ascii_case(&skey)) {
                        let _ = fl_stmt.execute(params![meeting.id, fid]);
                    }
                }
            }
        }

        if let Some((body, snippet, emb_blob, meta_str)) = index_pre {
            index_memory_document_precomputed_in_conn(
                &tx,
                &format!("meeting:{}", meeting.id),
                "meeting",
                &meeting.title,
                &body,
                &snippet,
                meeting.started_at,
                meeting.project_tag.as_deref(),
                &meta_str,
                &emb_blob,
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn reindex_meeting_summary_by_id(&self, meeting_id: &str) -> Result<()> {
        type MeetingSummaryRow = (
            String,
            String,
            Option<String>,
            DateTime<Utc>,
            String,
            String,
            String,
        );
        let row: Option<MeetingSummaryRow> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT title, detected_app, project_tag, started_at,
                        raw_user_notes, executive_summary, enhanced_markdown
                 FROM meetings WHERE id = ?1",
                params![meeting_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        parse_dt(&r.get::<_, String>(3)?),
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?
        };
        let Some((
            title,
            detected_app,
            project_tag,
            started_at,
            raw_notes,
            exec_summary,
            enhanced_md,
        )) = row
        else {
            return Ok(());
        };
        if exec_summary.is_empty() && enhanced_md.is_empty() && raw_notes.is_empty() {
            return Ok(());
        }
        let clean_notes = strip_inline_data_images(&raw_notes);
        let body = format!("{exec_summary}\n{enhanced_md}\n{clean_notes}");
        let snippet = if !exec_summary.is_empty() {
            exec_summary
        } else {
            clean_notes.chars().take(220).collect()
        };
        self.index_memory_document(
            &format!("meeting:{meeting_id}"),
            "meeting",
            &title,
            &body,
            &snippet,
            started_at,
            project_tag.as_deref(),
            &serde_json::json!({ "meeting_id": meeting_id, "app": detected_app }),
        )
    }

    pub fn update_meeting_user_notes(&self, meeting_id: &str, raw_notes: &str) -> Result<()> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings SET raw_user_notes = ?2 WHERE id = ?1",
                params![meeting_id, raw_notes],
            )?;
        }
        self.reindex_meeting_summary_by_id(meeting_id)?;
        Ok(())
    }

    pub fn ensure_note_revision_backfill(&self, meeting_id: &str) -> Result<()> {
        let existing_count: i64 = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT COUNT(*) FROM meeting_note_revisions WHERE meeting_id = ?1",
                params![meeting_id],
                |r| r.get(0),
            )?
        };
        if existing_count > 0 {
            return Ok(());
        }
        let snapshot: Option<(String, String, String, DateTime<Utc>)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT enhanced_markdown, executive_summary, template_id, COALESCE(ended_at, started_at)
                 FROM meetings WHERE id = ?1",
                params![meeting_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        parse_dt(&r.get::<_, String>(3)?),
                    ))
                },
            )
            .optional()?
        };
        if let Some((md, summary, tpl_id, ts)) = snapshot {
            if !md.trim().is_empty() {
                let _ = self.record_meeting_note_revision_at(
                    meeting_id,
                    &md,
                    &summary,
                    &tpl_id,
                    "Bestehende Version",
                    "enhance",
                    None,
                    ts,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_meeting_note_revision(
        &self,
        meeting_id: &str,
        enhanced_markdown: &str,
        executive_summary: &str,
        template_id: &str,
        provider_model: &str,
        trigger_kind: &str,
        trigger_note: Option<&str>,
    ) -> Result<Option<MeetingNoteRevision>> {
        self.record_meeting_note_revision_at(
            meeting_id,
            enhanced_markdown,
            executive_summary,
            template_id,
            provider_model,
            trigger_kind,
            trigger_note,
            Utc::now(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_meeting_note_revision_at(
        &self,
        meeting_id: &str,
        enhanced_markdown: &str,
        executive_summary: &str,
        template_id: &str,
        provider_model: &str,
        trigger_kind: &str,
        trigger_note: Option<&str>,
        created_at: DateTime<Utc>,
    ) -> Result<Option<MeetingNoteRevision>> {
        if enhanced_markdown.trim().is_empty() {
            return Ok(None);
        }
        let conn = self.conn.lock();
        let latest: Option<(String, u32, String, String, String, DateTime<Utc>)> = conn
            .query_row(
                "SELECT id, version_number, enhanced_markdown, provider_model, trigger_kind, created_at
                 FROM meeting_note_revisions
                 WHERE meeting_id = ?1
                 ORDER BY version_number DESC
                 LIMIT 1",
                params![meeting_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u32,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        parse_dt(&r.get::<_, String>(5)?),
                    ))
                },
            )
            .optional()?;

        if let Some((latest_id, latest_ver, latest_md, latest_prov, latest_kind, latest_ts)) =
            latest
        {
            // Skip exact no-op saves
            if latest_md.trim() == enhanced_markdown.trim()
                && (trigger_kind == "manual_edit"
                    || (latest_prov == provider_model && latest_kind == trigger_kind))
            {
                return Ok(None);
            }
            // Collapse rapid debounced manual typing saves within 12s into the active edit revision
            if trigger_kind == "manual_edit"
                && latest_kind == "manual_edit"
                && (created_at - latest_ts).num_seconds().abs() <= 12
            {
                conn.execute(
                    "UPDATE meeting_note_revisions
                     SET enhanced_markdown = ?2, executive_summary = ?3, created_at = ?4
                     WHERE id = ?1",
                    params![
                        latest_id,
                        enhanced_markdown,
                        executive_summary,
                        created_at.to_rfc3339(),
                    ],
                )?;
                return Ok(Some(MeetingNoteRevision {
                    id: latest_id,
                    meeting_id: meeting_id.to_string(),
                    version_number: latest_ver,
                    enhanced_markdown: enhanced_markdown.to_string(),
                    executive_summary: executive_summary.to_string(),
                    template_id: template_id.to_string(),
                    provider_model: provider_model.to_string(),
                    trigger_kind: trigger_kind.to_string(),
                    trigger_note: trigger_note.map(|s| s.to_string()),
                    created_at,
                }));
            }
            let next_ver = latest_ver + 1;
            let rev = MeetingNoteRevision {
                id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
                meeting_id: meeting_id.to_string(),
                version_number: next_ver,
                enhanced_markdown: enhanced_markdown.to_string(),
                executive_summary: executive_summary.to_string(),
                template_id: template_id.to_string(),
                provider_model: provider_model.to_string(),
                trigger_kind: trigger_kind.to_string(),
                trigger_note: trigger_note.map(|s| s.to_string()),
                created_at,
            };
            conn.execute(
                "INSERT INTO meeting_note_revisions (
                    id, meeting_id, version_number, enhanced_markdown, executive_summary,
                    template_id, provider_model, trigger_kind, trigger_note, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    rev.id,
                    rev.meeting_id,
                    rev.version_number as i64,
                    rev.enhanced_markdown,
                    rev.executive_summary,
                    rev.template_id,
                    rev.provider_model,
                    rev.trigger_kind,
                    rev.trigger_note,
                    rev.created_at.to_rfc3339(),
                ],
            )?;
            return Ok(Some(rev));
        }

        let rev = MeetingNoteRevision {
            id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: meeting_id.to_string(),
            version_number: 1,
            enhanced_markdown: enhanced_markdown.to_string(),
            executive_summary: executive_summary.to_string(),
            template_id: template_id.to_string(),
            provider_model: provider_model.to_string(),
            trigger_kind: trigger_kind.to_string(),
            trigger_note: trigger_note.map(|s| s.to_string()),
            created_at,
        };
        conn.execute(
            "INSERT INTO meeting_note_revisions (
                id, meeting_id, version_number, enhanced_markdown, executive_summary,
                template_id, provider_model, trigger_kind, trigger_note, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rev.id,
                rev.meeting_id,
                rev.version_number as i64,
                rev.enhanced_markdown,
                rev.executive_summary,
                rev.template_id,
                rev.provider_model,
                rev.trigger_kind,
                rev.trigger_note,
                rev.created_at.to_rfc3339(),
            ],
        )?;
        Ok(Some(rev))
    }

    pub fn list_meeting_note_revisions(
        &self,
        meeting_id: &str,
    ) -> Result<Vec<MeetingNoteRevision>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, meeting_id, version_number, enhanced_markdown, executive_summary,
                    template_id, provider_model, trigger_kind, trigger_note, created_at
             FROM meeting_note_revisions
             WHERE meeting_id = ?1
             ORDER BY version_number DESC",
        )?;
        let rows = stmt
            .query_map(params![meeting_id], |r| {
                Ok(MeetingNoteRevision {
                    id: r.get(0)?,
                    meeting_id: r.get(1)?,
                    version_number: r.get::<_, i64>(2)? as u32,
                    enhanced_markdown: r.get(3)?,
                    executive_summary: r.get(4)?,
                    template_id: r.get(5)?,
                    provider_model: r.get(6)?,
                    trigger_kind: r.get(7)?,
                    trigger_note: r.get(8)?,
                    created_at: parse_dt(&r.get::<_, String>(9)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn restore_meeting_note_revision(
        &self,
        meeting_id: &str,
        revision_id: &str,
    ) -> Result<Option<MeetingDetail>> {
        let target: Option<MeetingNoteRevision> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT id, meeting_id, version_number, enhanced_markdown, executive_summary,
                        template_id, provider_model, trigger_kind, trigger_note, created_at
                 FROM meeting_note_revisions
                 WHERE meeting_id = ?1 AND id = ?2",
                params![meeting_id, revision_id],
                |r| {
                    Ok(MeetingNoteRevision {
                        id: r.get(0)?,
                        meeting_id: r.get(1)?,
                        version_number: r.get::<_, i64>(2)? as u32,
                        enhanced_markdown: r.get(3)?,
                        executive_summary: r.get(4)?,
                        template_id: r.get(5)?,
                        provider_model: r.get(6)?,
                        trigger_kind: r.get(7)?,
                        trigger_note: r.get(8)?,
                        created_at: parse_dt(&r.get::<_, String>(9)?),
                    })
                },
            )
            .optional()?
        };
        let Some(rev) = target else {
            return Ok(None);
        };

        self.ensure_note_revision_backfill(meeting_id)?;
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings
                 SET enhanced_markdown = ?2,
                     executive_summary = CASE WHEN ?3 != '' THEN ?3 ELSE executive_summary END,
                     template_id = CASE WHEN ?4 != '' THEN ?4 ELSE template_id END
                 WHERE id = ?1",
                params![
                    meeting_id,
                    rev.enhanced_markdown,
                    rev.executive_summary,
                    rev.template_id
                ],
            )?;
        }
        let restore_note = format!("Wiederhergestellt aus v{}", rev.version_number);
        let _ = self.record_meeting_note_revision(
            meeting_id,
            &rev.enhanced_markdown,
            &rev.executive_summary,
            &rev.template_id,
            &rev.provider_model,
            "restore",
            Some(&restore_note),
        )?;
        self.reindex_meeting_summary_by_id(meeting_id)?;
        self.get_meeting_detail(meeting_id)
    }

    pub fn update_meeting_enhanced_markdown(
        &self,
        meeting_id: &str,
        enhanced_markdown: &str,
    ) -> Result<Option<MeetingDetail>> {
        self.ensure_note_revision_backfill(meeting_id)?;
        let exec_summary = enhanced_markdown
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        let template_id = {
            let conn = self.conn.lock();
            let tpl = conn
                .query_row(
                    "SELECT template_id FROM meetings WHERE id = ?1",
                    params![meeting_id],
                    |r| r.get::<_, String>(0),
                )
                .unwrap_or_else(|_| "general".to_string());
            conn.execute(
                "UPDATE meetings SET enhanced_markdown = ?2, executive_summary = CASE WHEN ?3 != '' THEN ?3 ELSE executive_summary END WHERE id = ?1",
                params![meeting_id, enhanced_markdown, exec_summary],
            )?;
            tpl
        };
        let _ = self.record_meeting_note_revision(
            meeting_id,
            enhanced_markdown,
            &exec_summary,
            &template_id,
            "Manuelle Bearbeitung",
            "manual_edit",
            None,
        )?;
        self.reindex_meeting_summary_by_id(meeting_id)?;
        self.get_meeting_detail(meeting_id)
    }

    pub fn update_meeting_template_id(
        &self,
        meeting_id: &str,
        template_id: &str,
    ) -> Result<Option<MeetingDetail>> {
        let clean = template_id.trim();
        if !clean.is_empty() {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings SET template_id = ?2 WHERE id = ?1",
                params![meeting_id, clean],
            )?;
        }
        self.get_meeting_detail(meeting_id)
    }

    pub fn update_meeting_title(&self, meeting_id: &str, title: &str) -> Result<()> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings SET title = ?2 WHERE id = ?1",
                params![meeting_id, trimmed],
            )?;
        }
        self.reindex_meeting_summary_by_id(meeting_id)?;
        Ok(())
    }

    pub fn update_meeting_prep_brief(
        &self,
        meeting_id: &str,
        prep_brief: &str,
    ) -> Result<Option<MeetingDetail>> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE meetings SET prep_brief = ?2 WHERE id = ?1",
                params![meeting_id, prep_brief],
            )?;
        }
        self.get_meeting_detail(meeting_id)
    }

    pub fn delete_meeting(&self, meeting_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let thread_id = format!("meeting:{meeting_id}");

        let mut doc_ids: Vec<String> = Vec::new();
        {
            let mut stmt =
                tx.prepare_cached("SELECT id FROM transcript_segments WHERE meeting_id = ?1")?;
            for id in stmt
                .query_map(params![meeting_id], |r| r.get::<_, String>(0))?
                .filter_map(|r| r.ok())
            {
                doc_ids.push(format!("transcript:{id}"));
            }
        }
        {
            let mut stmt =
                tx.prepare_cached("SELECT id FROM screenshare_frames WHERE meeting_id = ?1")?;
            for id in stmt
                .query_map(params![meeting_id], |r| r.get::<_, String>(0))?
                .filter_map(|r| r.ok())
            {
                doc_ids.push(format!("screenshare:{id}"));
            }
        }
        doc_ids.push(format!("meeting:{meeting_id}"));

        delete_memory_docs_in_conn(&tx, &doc_ids)?;

        let _ = tx.execute(
            "DELETE FROM chat_messages WHERE thread_id = ?1",
            params![thread_id],
        );
        let _ = tx.execute(
            "DELETE FROM chat_messages WHERE meeting_id = ?1",
            params![meeting_id],
        );
        let _ = tx.execute(
            "DELETE FROM transcript_segments WHERE meeting_id = ?1",
            params![meeting_id],
        );
        let _ = tx.execute(
            "DELETE FROM screenshare_frames WHERE meeting_id = ?1",
            params![meeting_id],
        );
        let _ = tx.execute(
            "DELETE FROM meeting_participants WHERE meeting_id = ?1",
            params![meeting_id],
        );
        let _ = tx.execute(
            "DELETE FROM meeting_folder_links WHERE meeting_id = ?1",
            params![meeting_id],
        );
        let _ = tx.execute(
            "DELETE FROM meeting_note_revisions WHERE meeting_id = ?1",
            params![meeting_id],
        );
        let _ = tx.execute(
            "DELETE FROM speaker_merge_history WHERE meeting_id = ?1",
            params![meeting_id],
        );
        let affected = tx.execute("DELETE FROM meetings WHERE id = ?1", params![meeting_id])?;
        tx.commit()?;
        Ok(affected > 0)
    }

    pub fn delete_screenshare_frame(&self, meeting_id: &str, frame_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let affected = tx.execute(
            "DELETE FROM screenshare_frames WHERE id = ?1 AND meeting_id = ?2",
            params![frame_id, meeting_id],
        )?;
        if affected > 0 {
            let doc_ids = vec![format!("screenshare:{frame_id}")];
            delete_memory_docs_in_conn(&tx, &doc_ids)?;
        }
        tx.commit()?;
        Ok(affected > 0)
    }

    /// Atomically replaces all system-audio (`channel = 'system'`) transcript segments and
    /// auto-clustered remote participants for a meeting after recording-wide neural diarization.
    /// Preserves all microphone (`SELF`) segments and manually/calendar-added participants.
    pub fn replace_system_transcript_segments(
        &self,
        meeting_id: &str,
        new_segments: &[TranscriptSegment],
        remote_participants: &[MeetingParticipant],
    ) -> Result<()> {
        self.replace_system_transcript_segments_from(
            meeting_id,
            0,
            new_segments,
            remote_participants,
        )
    }

    /// Replaces only system-audio transcript segments starting at or after `from_start_ms`
    /// (`from_start_ms == 0` replaces the whole recording; `from_start_ms > 0` preserves every
    /// segment and participant from earlier recording sessions when resuming a meeting!).
    /// Recalculates exact cumulative `talk_time_ms` per speaker across the entire meeting.
    pub fn replace_system_transcript_segments_from(
        &self,
        meeting_id: &str,
        from_start_ms: u64,
        new_segments: &[TranscriptSegment],
        remote_participants: &[MeetingParticipant],
    ) -> Result<()> {
        let now = Utc::now();
        let precomputed = prepare_transcript_index_batch(new_segments)?;
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let old_doc_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM transcript_segments
                 WHERE meeting_id = ?1 AND channel = 'system' AND start_ms >= ?2",
            )?;
            let rows = stmt
                .query_map(params![meeting_id, from_start_ms as i64], |r| {
                    r.get::<_, String>(0)
                })?
                .filter_map(|r| r.ok())
                .map(|sid| format!("transcript:{sid}"))
                .collect();
            rows
        };
        delete_memory_docs_in_conn(&tx, &old_doc_ids)?;
        tx.execute(
            "DELETE FROM transcript_segments
             WHERE meeting_id = ?1 AND channel = 'system' AND start_ms >= ?2",
            params![meeting_id, from_start_ms as i64],
        )?;
        // Only remove stale auto-clustered participants on a fresh (from_start_ms == 0) pass.
        // When resuming an existing meeting, preserve all prior-session participants cleanly!
        if from_start_ms == 0 {
            tx.execute(
                "DELETE FROM meeting_participants
                 WHERE meeting_id = ?1
                   AND is_self = 0
                   AND identification_source NOT IN ('manual', 'calendar_prior')",
                params![meeting_id],
            )?;
        }
        {
            let mut p_stmt = tx.prepare_cached(
                "INSERT INTO meeting_participants (
                    meeting_id, speaker_label, display_name, person_id, email,
                    is_self, identification_source, confidence, talk_time_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8)
                 ON CONFLICT(meeting_id, speaker_label) DO UPDATE SET
                    display_name = CASE
                        WHEN meeting_participants.identification_source IN ('manual', 'voiceprint', 'calendar_prior')
                             AND excluded.identification_source = 'unidentified_cluster'
                        THEN meeting_participants.display_name
                        ELSE excluded.display_name
                    END,
                    person_id = COALESCE(excluded.person_id, meeting_participants.person_id),
                    email = COALESCE(excluded.email, meeting_participants.email),
                    identification_source = CASE
                        WHEN meeting_participants.identification_source IN ('manual', 'voiceprint', 'calendar_prior')
                             AND excluded.identification_source = 'unidentified_cluster'
                        THEN meeting_participants.identification_source
                        ELSE excluded.identification_source
                    END,
                    confidence = MAX(meeting_participants.confidence, excluded.confidence),
                    talk_time_ms = CASE
                        WHEN ?9 > 0 THEN meeting_participants.talk_time_ms + excluded.talk_time_ms
                        ELSE excluded.talk_time_ms
                    END",
            )?;
            for part in remote_participants {
                if part.is_self {
                    continue;
                }
                p_stmt.execute(params![
                    meeting_id,
                    part.speaker_label,
                    part.display_name,
                    part.person_id,
                    part.email,
                    part.identification_source.as_str(),
                    part.confidence,
                    part.talk_time_ms as i64,
                    from_start_ms as i64,
                ])?;
            }
        }
        write_precomputed_segments_in_tx(&tx, new_segments, &precomputed, now)?;
        // Recalculate exact cumulative talk_time_ms from all persisted segments for this meeting
        tx.execute(
            "UPDATE meeting_participants
             SET talk_time_ms = COALESCE(
                 (SELECT SUM(MAX(0, ts.end_ms - ts.start_ms))
                  FROM transcript_segments ts
                  WHERE ts.meeting_id = meeting_participants.meeting_id
                    AND ts.speaker_label = meeting_participants.speaker_label),
                 talk_time_ms
             )
             WHERE meeting_id = ?1",
            params![meeting_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces Microphone-channel transcript segments from `from_start_ms` onwards (preserving
    /// System segments and earlier resume sessions) and recalculates cumulative talk time.
    pub fn replace_mic_transcript_segments_from(
        &self,
        meeting_id: &str,
        from_start_ms: u64,
        new_segments: &[TranscriptSegment],
    ) -> Result<()> {
        let now = Utc::now();
        let precomputed = prepare_transcript_index_batch(new_segments)?;
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let old_doc_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM transcript_segments
                 WHERE meeting_id = ?1 AND channel = 'mic' AND start_ms >= ?2",
            )?;
            let rows = stmt
                .query_map(params![meeting_id, from_start_ms as i64], |r| {
                    r.get::<_, String>(0)
                })?
                .filter_map(|r| r.ok())
                .map(|sid| format!("transcript:{sid}"))
                .collect();
            rows
        };
        delete_memory_docs_in_conn(&tx, &old_doc_ids)?;
        tx.execute(
            "DELETE FROM transcript_segments
             WHERE meeting_id = ?1 AND channel = 'mic' AND start_ms >= ?2",
            params![meeting_id, from_start_ms as i64],
        )?;
        write_precomputed_segments_in_tx(&tx, new_segments, &precomputed, now)?;
        tx.execute(
            "UPDATE meeting_participants
             SET talk_time_ms = COALESCE(
                 (SELECT SUM(MAX(0, ts.end_ms - ts.start_ms))
                  FROM transcript_segments ts
                  WHERE ts.meeting_id = meeting_participants.meeting_id
                    AND ts.speaker_label = meeting_participants.speaker_label),
                 talk_time_ms
             )
             WHERE meeting_id = ?1",
            params![meeting_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts and indexes a batch of transcript segments inside a single SQLite transaction
    /// (100x+ faster than per-segment autocommits for bulk imports and post-recording rebuilds).
    pub fn insert_transcript_segments_batch(&self, segments: &[TranscriptSegment]) -> Result<()> {
        if segments.is_empty() {
            return Ok(());
        }
        let now = Utc::now();
        let precomputed = prepare_transcript_index_batch(segments)?;
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        write_precomputed_segments_in_tx(&tx, segments, &precomputed, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn insert_transcript_segment(&self, seg: &TranscriptSegment) -> Result<()> {
        self.insert_transcript_segments_batch(std::slice::from_ref(seg))
    }

    /// Updates only the text of existing transcript segments (preserving IDs, speakers, channels,
    /// timestamps, and voiceprint assignments) and refreshes their hybrid search index entries.
    pub fn update_transcript_segment_texts(
        &self,
        meeting_id: &str,
        updates: &[(String, String)],
    ) -> Result<usize> {
        if updates.is_empty() {
            return Ok(0);
        }
        let now = Utc::now();
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        let mut updated_count = 0usize;
        for (seg_id, new_text) in updates {
            let trimmed = new_text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let meta: Option<(String, i64, String)> = tx
                .query_row(
                    "SELECT speaker_name, start_ms, text FROM transcript_segments
                     WHERE id = ?1 AND meeting_id = ?2",
                    params![seg_id, meeting_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            if let Some((speaker_name, start_ms, prev_text)) = meta {
                if prev_text.trim() == trimmed {
                    continue;
                }
                tx.execute(
                    "UPDATE transcript_segments SET text = ?1 WHERE id = ?2 AND meeting_id = ?3",
                    params![trimmed, seg_id, meeting_id],
                )?;
                index_memory_document_in_conn(
                    &tx,
                    &format!("transcript:{seg_id}"),
                    "transcript",
                    &format!("{speaker_name} (Meeting-Zitat)"),
                    trimmed,
                    &format!("{speaker_name}: {trimmed}"),
                    now,
                    None,
                    &serde_json::json!({
                        "meeting_id": meeting_id,
                        "speaker": speaker_name,
                        "start_ms": start_ms.max(0) as u64
                    }),
                )?;
                updated_count += 1;
            }
        }
        tx.commit()?;
        Ok(updated_count)
    }

    pub fn insert_screenshare_frame(&self, frame: &ScreenShareFrame) -> Result<()> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT OR REPLACE INTO screenshare_frames (
                    id, meeting_id, captured_at_ms, presenter_name, dhash_hex,
                    image_data_url, ocr_text, slide_title
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    frame.id,
                    frame.meeting_id,
                    frame.captured_at_ms as i64,
                    frame.presenter_name,
                    frame.dhash_hex,
                    frame.image_data_url,
                    frame.ocr_text,
                    frame.slide_title,
                ],
            )?;
        }
        self.index_memory_document(
            &format!("screenshare:{}", frame.id),
            "screenshare",
            &frame.slide_title,
            &frame.ocr_text,
            &frame.ocr_text.chars().take(240).collect::<String>(),
            Utc::now(),
            None,
            &serde_json::json!({
                "meeting_id": frame.meeting_id,
                "captured_at_ms": frame.captured_at_ms,
                "presenter": frame.presenter_name,
            }),
        )?;
        Ok(())
    }

    pub fn list_meetings(&self) -> Result<Vec<Meeting>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, title, calendar_event_id, detected_app, project_tag,
                    started_at, ended_at, status, template_id, prep_brief,
                    raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                    (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                    (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id),
                    (SELECT MAX(end_ms) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                    calendar_description
             FROM meetings
             ORDER BY started_at DESC",
        )?;

        let mut meetings: Vec<Meeting> = stmt
            .query_map([], |row| {
                let started_at = parse_dt(&row.get::<_, String>(5)?);
                let ended_str: Option<String> = row.get(6)?;
                let ended_at = ended_str.map(|s| parse_dt(&s));
                let actions_str: String = row.get(13)?;
                let title: String = row.get(1)?;
                let series_key = compute_series_key(&title);
                let max_tr_end_ms: Option<i64> = row.get(16)?;
                let duration_ms = compute_meeting_duration_ms(started_at, ended_at, max_tr_end_ms);
                Ok(Meeting {
                    id: row.get(0)?,
                    title,
                    calendar_event_id: row.get(2)?,
                    detected_app: row.get(3)?,
                    project_tag: row.get(4)?,
                    started_at,
                    ended_at,
                    status: MeetingStatus::from_str(&row.get::<_, String>(7)?),
                    template_id: row.get(8)?,
                    prep_brief: row.get(9)?,
                    calendar_description: row.get(17)?,
                    raw_user_notes: row.get(10)?,
                    executive_summary: row.get(11)?,
                    enhanced_markdown: row.get(12)?,
                    action_items: serde_json::from_str(&actions_str).unwrap_or_default(),
                    participants: Vec::new(),
                    transcript_count: row.get::<_, i64>(14)? as usize,
                    screenshare_count: row.get::<_, i64>(15)? as usize,
                    folder_ids: Vec::new(),
                    series_key,
                    duration_ms,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        // Bulk-load participants and folder links in 2 queries instead of 2*N queries!
        let mut participants_by_meeting: HashMap<String, Vec<MeetingParticipant>> = HashMap::new();
        {
            let mut p_stmt = conn.prepare(
                "SELECT meeting_id, speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms
                 FROM meeting_participants
                 ORDER BY is_self DESC, talk_time_ms DESC",
            )?;
            let rows = p_stmt.query_map([], |row| {
                let mid: String = row.get(0)?;
                Ok((
                    mid,
                    MeetingParticipant {
                        speaker_label: row.get(1)?,
                        display_name: row.get(2)?,
                        person_id: row.get(3)?,
                        email: row.get(4)?,
                        is_self: row.get::<_, i64>(5)? != 0,
                        identification_source: IdentificationSource::from_str(
                            &row.get::<_, String>(6)?,
                        ),
                        confidence: row.get(7)?,
                        talk_time_ms: row.get::<_, i64>(8)? as u64,
                    },
                ))
            })?;
            for pair in rows.filter_map(|r| r.ok()) {
                participants_by_meeting
                    .entry(pair.0)
                    .or_default()
                    .push(pair.1);
            }
        }

        let mut folders_by_meeting: HashMap<String, Vec<String>> = HashMap::new();
        {
            let mut fl_stmt =
                conn.prepare("SELECT meeting_id, folder_id FROM meeting_folder_links")?;
            let rows = fl_stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for pair in rows.filter_map(|r| r.ok()) {
                folders_by_meeting.entry(pair.0).or_default().push(pair.1);
            }
        }

        for m in &mut meetings {
            if let Some(parts) = participants_by_meeting.remove(&m.id) {
                m.participants = parts;
            }
            if let Some(fids) = folders_by_meeting.remove(&m.id) {
                m.folder_ids = fids;
            }
        }
        Ok(meetings)
    }

    /// Lightweight indexed query returning ONLY `Scheduled` meetings (uses `idx_meetings_status`)
    /// without decrypting/loading historical completed transcripts, markdown, or participants.
    pub fn list_scheduled_meetings(&self) -> Result<Vec<Meeting>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, title, calendar_event_id, detected_app, project_tag,
                    started_at, ended_at, template_id, calendar_description,
                    (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id)
             FROM meetings
             WHERE status = 'scheduled'
             ORDER BY started_at DESC",
        )?;
        let meetings = stmt
            .query_map([], |row| {
                let started_at = parse_dt(&row.get::<_, String>(5)?);
                let ended_str: Option<String> = row.get(6)?;
                let ended_at = ended_str.map(|s| parse_dt(&s));
                let title: String = row.get(1)?;
                let series_key = compute_series_key(&title);
                Ok(Meeting {
                    id: row.get(0)?,
                    title,
                    calendar_event_id: row.get(2)?,
                    detected_app: row.get(3)?,
                    project_tag: row.get(4)?,
                    started_at,
                    ended_at,
                    status: MeetingStatus::Scheduled,
                    template_id: row.get(7)?,
                    prep_brief: None,
                    calendar_description: row.get(8)?,
                    raw_user_notes: String::new(),
                    executive_summary: String::new(),
                    enhanced_markdown: String::new(),
                    action_items: Vec::new(),
                    participants: Vec::new(),
                    transcript_count: row.get::<_, i64>(9)? as usize,
                    screenshare_count: 0,
                    folder_ids: Vec::new(),
                    series_key,
                    duration_ms: compute_meeting_duration_ms(started_at, ended_at, None),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(meetings)
    }

    pub fn get_meeting_by_id(&self, meeting_id: &str) -> Result<Option<Meeting>> {
        let conn = self.conn.lock();
        let mut meeting = match conn
            .query_row(
                "SELECT id, title, calendar_event_id, detected_app, project_tag,
                        started_at, ended_at, status, template_id, prep_brief,
                        raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                        (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id),
                        (SELECT MAX(end_ms) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        calendar_description
                 FROM meetings
                 WHERE id = ?1",
                params![meeting_id],
                |row| {
                    let started_at = parse_dt(&row.get::<_, String>(5)?);
                    let ended_str: Option<String> = row.get(6)?;
                    let ended_at = ended_str.map(|s| parse_dt(&s));
                    let actions_str: String = row.get(13)?;
                    let title: String = row.get(1)?;
                    let series_key = compute_series_key(&title);
                    let max_tr_end_ms: Option<i64> = row.get(16)?;
                    let duration_ms =
                        compute_meeting_duration_ms(started_at, ended_at, max_tr_end_ms);
                    Ok(Meeting {
                        id: row.get(0)?,
                        title,
                        calendar_event_id: row.get(2)?,
                        detected_app: row.get(3)?,
                        project_tag: row.get(4)?,
                        started_at,
                        ended_at,
                        status: MeetingStatus::from_str(&row.get::<_, String>(7)?),
                        template_id: row.get(8)?,
                        prep_brief: row.get(9)?,
                        calendar_description: row.get(17)?,
                        raw_user_notes: row.get(10)?,
                        executive_summary: row.get(11)?,
                        enhanced_markdown: row.get(12)?,
                        action_items: serde_json::from_str(&actions_str).unwrap_or_default(),
                        participants: Vec::new(),
                        transcript_count: row.get::<_, i64>(14)? as usize,
                        screenshare_count: row.get::<_, i64>(15)? as usize,
                        folder_ids: Vec::new(),
                        series_key,
                        duration_ms,
                    })
                },
            )
            .optional()?
        {
            Some(m) => m,
            None => return Ok(None),
        };

        let mut p_stmt = conn.prepare(
            "SELECT speaker_label, display_name, person_id, email, is_self,
                    identification_source, confidence, talk_time_ms
             FROM meeting_participants
             WHERE meeting_id = ?1
             ORDER BY is_self DESC, talk_time_ms DESC",
        )?;
        meeting.participants = p_stmt
            .query_map(params![meeting_id], |row| {
                Ok(MeetingParticipant {
                    speaker_label: row.get(0)?,
                    display_name: row.get(1)?,
                    person_id: row.get(2)?,
                    email: row.get(3)?,
                    is_self: row.get::<_, i64>(4)? != 0,
                    identification_source: IdentificationSource::from_str(
                        &row.get::<_, String>(5)?,
                    ),
                    confidence: row.get(6)?,
                    talk_time_ms: row.get::<_, i64>(7)? as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut fl_stmt =
            conn.prepare("SELECT folder_id FROM meeting_folder_links WHERE meeting_id = ?1")?;
        meeting.folder_ids = fl_stmt
            .query_map(params![meeting_id], |row| row.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .collect();

        Ok(Some(meeting))
    }

    pub fn get_meeting_detail(&self, meeting_id: &str) -> Result<Option<MeetingDetail>> {
        let conn = self.conn.lock();
        let mut meeting = match conn
            .query_row(
                "SELECT id, title, calendar_event_id, detected_app, project_tag,
                        started_at, ended_at, status, template_id, prep_brief,
                        raw_user_notes, executive_summary, enhanced_markdown, action_items_json,
                        (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id),
                        (SELECT MAX(end_ms) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        calendar_description
                 FROM meetings
                 WHERE id = ?1",
                params![meeting_id],
                |row| {
                    let started_at = parse_dt(&row.get::<_, String>(5)?);
                    let ended_str: Option<String> = row.get(6)?;
                    let ended_at = ended_str.map(|s| parse_dt(&s));
                    let actions_str: String = row.get(13)?;
                    let title: String = row.get(1)?;
                    let series_key = compute_series_key(&title);
                    let max_tr_end_ms: Option<i64> = row.get(16)?;
                    let duration_ms =
                        compute_meeting_duration_ms(started_at, ended_at, max_tr_end_ms);
                    Ok(Meeting {
                        id: row.get(0)?,
                        title,
                        calendar_event_id: row.get(2)?,
                        detected_app: row.get(3)?,
                        project_tag: row.get(4)?,
                        started_at,
                        ended_at,
                        status: MeetingStatus::from_str(&row.get::<_, String>(7)?),
                        template_id: row.get(8)?,
                        prep_brief: row.get(9)?,
                        calendar_description: row.get(17)?,
                        raw_user_notes: row.get(10)?,
                        executive_summary: row.get(11)?,
                        enhanced_markdown: row.get(12)?,
                        action_items: serde_json::from_str(&actions_str).unwrap_or_default(),
                        participants: Vec::new(),
                        transcript_count: row.get::<_, i64>(14)? as usize,
                        screenshare_count: row.get::<_, i64>(15)? as usize,
                        folder_ids: Vec::new(),
                        series_key,
                        duration_ms,
                    })
                },
            )
            .optional()?
        {
            Some(m) => m,
            None => return Ok(None),
        };

        {
            let mut p_stmt = conn.prepare(
                "SELECT speaker_label, display_name, person_id, email, is_self,
                        identification_source, confidence, talk_time_ms
                 FROM meeting_participants
                 WHERE meeting_id = ?1
                 ORDER BY is_self DESC, talk_time_ms DESC",
            )?;
            meeting.participants = p_stmt
                .query_map(params![meeting_id], |row| {
                    Ok(MeetingParticipant {
                        speaker_label: row.get(0)?,
                        display_name: row.get(1)?,
                        person_id: row.get(2)?,
                        email: row.get(3)?,
                        is_self: row.get::<_, i64>(4)? != 0,
                        identification_source: IdentificationSource::from_str(
                            &row.get::<_, String>(5)?,
                        ),
                        confidence: row.get(6)?,
                        talk_time_ms: row.get::<_, i64>(7)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut fl_stmt =
                conn.prepare("SELECT folder_id FROM meeting_folder_links WHERE meeting_id = ?1")?;
            meeting.folder_ids = fl_stmt
                .query_map(params![meeting_id], |row| row.get::<_, String>(0))?
                .filter_map(|r| r.ok())
                .collect();
        }

        let mut t_stmt = conn.prepare(
            "SELECT id, meeting_id, speaker_label, speaker_name, person_id,
                    channel, start_ms, end_ms, text, confidence
             FROM transcript_segments WHERE meeting_id = ?1 ORDER BY start_ms ASC",
        )?;
        let transcript = t_stmt
            .query_map(params![meeting_id], |row| {
                Ok(TranscriptSegment {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    speaker_label: row.get(2)?,
                    speaker_name: row.get(3)?,
                    person_id: row.get(4)?,
                    channel: AudioChannel::from_str(&row.get::<_, String>(5)?),
                    start_ms: row.get::<_, i64>(6)? as u64,
                    end_ms: row.get::<_, i64>(7)? as u64,
                    text: row.get(8)?,
                    confidence: row.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut s_stmt = conn.prepare(
            "SELECT id, meeting_id, captured_at_ms, presenter_name, dhash_hex,
                    image_data_url, ocr_text, slide_title
             FROM screenshare_frames WHERE meeting_id = ?1 ORDER BY captured_at_ms ASC",
        )?;
        let screenshares = s_stmt
            .query_map(params![meeting_id], |row| {
                Ok(ScreenShareFrame {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    captured_at_ms: row.get::<_, i64>(2)? as u64,
                    presenter_name: row.get(3)?,
                    dhash_hex: row.get(4)?,
                    image_data_url: row.get(5)?,
                    ocr_text: row.get(6)?,
                    slide_title: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        drop(s_stmt);
        drop(t_stmt);
        drop(conn);

        let chat_messages = self.list_chat_messages(&format!("meeting:{meeting_id}"))?;
        let note_revisions = self.list_meeting_note_revisions(meeting_id)?;
        let speaker_merges = self.list_speaker_merge_history(meeting_id)?;
        Ok(Some(MeetingDetail {
            meeting,
            transcript,
            screenshares,
            chat_messages,
            note_revisions,
            speaker_merges,
        }))
    }

    pub fn list_calendar_feeds(&self) -> Result<Vec<CalendarFeedConfig>> {
        let conn = self.conn.lock();
        let opt: Option<String> = conn
            .query_row(
                "SELECT value_json FROM kv_settings WHERE key = 'calendar_feeds'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(opt
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default())
    }

    pub fn save_calendar_feeds(&self, feeds: &[CalendarFeedConfig]) -> Result<()> {
        let val = serde_json::to_string(feeds)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('calendar_feeds', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![val, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Upserts a real calendar event as a scheduled meeting with an automatically synthesized Pre-Meeting Brief.
    pub fn upsert_calendar_event_meeting(
        &self,
        event_id: &str,
        title: &str,
        starts_at: DateTime<Utc>,
        ends_at: Option<DateTime<Utc>>,
        conference_app: &str,
        attendees: &[(String, String)],
    ) -> Result<bool> {
        let (created, _) = self.upsert_calendar_event_meeting_with_description(
            event_id,
            title,
            starts_at,
            ends_at,
            conference_app,
            attendees,
            None,
        )?;
        Ok(created)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_calendar_event_meeting_with_description(
        &self,
        event_id: &str,
        title: &str,
        starts_at: DateTime<Utc>,
        ends_at: Option<DateTime<Utc>>,
        conference_app: &str,
        attendees: &[(String, String)],
        description: Option<&str>,
    ) -> Result<(bool, String)> {
        let clean_desc = description
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let existing: Option<(String, String, usize)> = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT id, status,
                        (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id)
                 FROM meetings
                 WHERE calendar_event_id = ?1
                 LIMIT 1",
                params![event_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as usize)),
            )
            .optional()?
        };

        if let Some((existing_id, status_str, transcript_count)) = existing {
            if status_str == "scheduled" && transcript_count == 0 {
                let ended_str = ends_at.map(|d| d.to_rfc3339());
                let known_persons = self.list_persons()?;
                let series_key = compute_series_key(title);
                let conn = self.conn.lock();
                conn.execute(
                    "UPDATE meetings
                     SET title = ?2,
                         started_at = ?3,
                         ended_at = ?4,
                         detected_app = CASE WHEN ?5 != '' THEN ?5 ELSE detected_app END,
                         calendar_description = COALESCE(?6, calendar_description)
                     WHERE id = ?1 AND status = 'scheduled'",
                    params![
                        existing_id,
                        title,
                        starts_at.to_rfc3339(),
                        ended_str,
                        conference_app,
                        clean_desc,
                    ],
                )?;

                if let Some(skey) = series_key {
                    let mut f_stmt =
                        conn.prepare("SELECT id, auto_series_keys_json FROM meeting_folders")?;
                    let folder_rules: Vec<(String, Vec<String>)> = f_stmt
                        .query_map([], |r| {
                            let id: String = r.get(0)?;
                            let json_str: String = r.get(1)?;
                            let keys: Vec<String> =
                                serde_json::from_str(&json_str).unwrap_or_default();
                            Ok((id, keys))
                        })?
                        .filter_map(|r| r.ok())
                        .collect();
                    let mut fl_stmt = conn.prepare_cached(
                        "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
                    )?;
                    for (fid, keys) in folder_rules {
                        if keys.iter().any(|k| k.eq_ignore_ascii_case(&skey)) {
                            let _ = fl_stmt.execute(params![existing_id, fid]);
                        }
                    }
                }

                // Append any newly invited attendees without clobbering existing ones.
                let mut existing_stmt = conn.prepare(
                    "SELECT display_name, email, speaker_label FROM meeting_participants WHERE meeting_id = ?1",
                )?;
                let existing_rows: Vec<(String, Option<String>, String)> = existing_stmt
                    .query_map(params![existing_id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })?
                    .filter_map(|r| r.ok())
                    .collect();
                let mut next_cal_idx = existing_rows
                    .iter()
                    .filter_map(|(_, _, lbl)| lbl.strip_prefix("CAL_"))
                    .filter_map(|n| n.parse::<usize>().ok())
                    .max()
                    .unwrap_or(0)
                    + 1;
                let mut ins_part = conn.prepare_cached(
                    "INSERT OR IGNORE INTO meeting_participants (
                        meeting_id, speaker_label, display_name, person_id, email,
                        is_self, identification_source, confidence, talk_time_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 'calendar_prior', 0.95, 0)",
                )?;
                for (name, email) in attendees {
                    let clean_name = name.trim();
                    let clean_email = email.trim();
                    if clean_name.is_empty() && clean_email.is_empty() {
                        continue;
                    }
                    let already_present = existing_rows.iter().any(|(en, ee, _)| {
                        (!clean_email.is_empty()
                            && ee
                                .as_deref()
                                .map(|x| x.eq_ignore_ascii_case(clean_email))
                                .unwrap_or(false))
                            || (!clean_name.is_empty() && en.eq_ignore_ascii_case(clean_name))
                    });
                    if already_present {
                        continue;
                    }
                    let matched = known_persons.iter().find(|p| {
                        (!clean_email.is_empty()
                            && p.email
                                .as_deref()
                                .map(|e| e.eq_ignore_ascii_case(clean_email))
                                .unwrap_or(false))
                            || (!clean_name.is_empty()
                                && p.full_name.eq_ignore_ascii_case(clean_name))
                    });
                    let display = if clean_name.is_empty() {
                        clean_email.to_string()
                    } else {
                        clean_name.to_string()
                    };
                    let email_opt = if clean_email.is_empty() {
                        None
                    } else {
                        Some(clean_email.to_string())
                    };
                    let label = format!("CAL_{next_cal_idx}");
                    next_cal_idx += 1;
                    let _ = ins_part.execute(params![
                        existing_id,
                        label,
                        display,
                        matched.map(|p| p.id.clone()),
                        email_opt,
                    ]);
                }
            } else if let Some(desc) = clean_desc {
                let conn = self.conn.lock();
                conn.execute(
                    "UPDATE meetings
                     SET calendar_description = COALESCE(calendar_description, ?2)
                     WHERE id = ?1",
                    params![existing_id, desc],
                )?;
            }
            return Ok((false, existing_id));
        }

        let profile = self.get_user_profile()?;
        let known_persons = self.list_persons()?;
        let recent_eps = self.list_context_episodes(3)?;

        let mut participants = vec![MeetingParticipant {
            speaker_label: "SELF".into(),
            display_name: format!("{} (Ich)", profile.display_name),
            person_id: None,
            email: profile.email.clone(),
            is_self: true,
            identification_source: IdentificationSource::CalendarPrior,
            confidence: 1.0,
            talk_time_ms: 0,
        }];

        let mut brief_lines =
            vec!["**Vorbereitungs-Briefing (aus Kalender & Gedächtnis):**".to_string()];

        if let Some(ref desc) = clean_desc {
            let preview: String = desc
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(2)
                .collect::<Vec<_>>()
                .join(" · ");
            if !preview.is_empty() {
                brief_lines.push(format!("- **Kalender-Agenda:** {preview}"));
            }
        }

        for (idx, (name, email)) in attendees.iter().enumerate() {
            let matched = (!email.trim().is_empty())
                .then(|| {
                    known_persons.iter().find(|p| {
                        p.email
                            .as_deref()
                            .map(|e| e.eq_ignore_ascii_case(email.trim()))
                            .unwrap_or(false)
                    })
                })
                .flatten()
                .or_else(|| {
                    known_persons
                        .iter()
                        .find(|p| p.full_name.eq_ignore_ascii_case(name.trim()))
                });

            if let Some(p) = matched {
                if !p.open_commitments.is_empty() {
                    brief_lines.push(format!(
                        "- **Offen mit {}:** {}",
                        p.full_name,
                        p.open_commitments.join(" · ")
                    ));
                } else {
                    brief_lines.push(format!(
                        "- **Teilnehmer {}:** {}",
                        p.full_name, p.role_notes
                    ));
                }
            }

            participants.push(MeetingParticipant {
                speaker_label: format!("CAL_{}", idx + 1),
                display_name: if name.trim().is_empty() {
                    email.clone()
                } else {
                    name.clone()
                },
                person_id: matched.map(|p| p.id.clone()),
                email: if email.is_empty() {
                    None
                } else {
                    Some(email.clone())
                },
                is_self: false,
                identification_source: IdentificationSource::CalendarPrior,
                confidence: 0.95,
                talk_time_ms: 0,
            });
        }

        if let Some(ep) = recent_eps.first() {
            brief_lines.push(format!(
                "- **Dein jüngster Arbeitskontext:** *{}* ({})",
                ep.title,
                ep.primary_apps.join(", ")
            ));
        }

        let meeting_id = format!("mtg_cal_{}", uuid::Uuid::new_v4().simple());
        let meeting = Meeting {
            id: meeting_id.clone(),
            title: title.to_string(),
            calendar_event_id: Some(event_id.to_string()),
            detected_app: conference_app.to_string(),
            project_tag: profile.active_projects.first().cloned(),
            started_at: starts_at,
            ended_at: ends_at,
            status: MeetingStatus::Scheduled,
            template_id: "general".into(),
            prep_brief: Some(brief_lines.join("\n")),
            calendar_description: clean_desc,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants,
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: compute_series_key(title),
            duration_ms: compute_meeting_duration_ms(starts_at, ends_at, None),
        };
        self.save_meeting(&meeting)?;
        Ok((true, meeting_id))
    }

    /// Automatically removes past calendar-synced `Scheduled` meetings where no recording,
    /// screenshare, manual user notes, or AI summary were ever created.
    /// Meetings with any user notes or transcript are always preserved.
    pub fn prune_expired_unrecorded_calendar_meetings(
        &self,
        grace_minutes: i64,
    ) -> Result<Vec<String>> {
        let cutoff = Utc::now() - chrono::Duration::minutes(grace_minutes.max(0));
        let candidate_ids: Vec<String> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare(
                "SELECT id, started_at, ended_at, raw_user_notes, enhanced_markdown,
                        (SELECT COUNT(*) FROM transcript_segments ts WHERE ts.meeting_id = meetings.id),
                        (SELECT COUNT(*) FROM screenshare_frames sf WHERE sf.meeting_id = meetings.id)
                 FROM meetings
                 WHERE status = 'scheduled' AND calendar_event_id IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    parse_dt(&row.get::<_, String>(1)?),
                    row.get::<_, Option<String>>(2)?.map(|s| parse_dt(&s)),
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)? as usize,
                    row.get::<_, i64>(6)? as usize,
                ))
            })?;
            rows.filter_map(|r| r.ok())
                .filter_map(
                    |(id, started_at, ended_at, raw_notes, enhanced_md, tr_cnt, ss_cnt)| {
                        let effective_end =
                            ended_at.unwrap_or_else(|| started_at + chrono::Duration::minutes(60));
                        if effective_end <= cutoff
                            && tr_cnt == 0
                            && ss_cnt == 0
                            && raw_notes.trim().is_empty()
                            && enhanced_md.trim().is_empty()
                        {
                            Some(id)
                        } else {
                            None
                        }
                    },
                )
                .collect()
        };
        let mut removed = Vec::new();
        for id in candidate_ids {
            if self.delete_meeting(&id)? {
                removed.push(id);
            }
        }
        Ok(removed)
    }

    // -------------------------------------------------------------------------
    // Meeting Templates (Granola-Style Custom Summary Templates)
    // -------------------------------------------------------------------------

    pub fn list_meeting_templates(&self) -> Result<Vec<MeetingTemplate>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name_de, name_en, description_de, description_en, icon_key,
                    sections_prompt, is_builtin, created_at
             FROM meeting_templates
             ORDER BY is_builtin DESC, name_de ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(MeetingTemplate {
                    id: row.get(0)?,
                    name_de: row.get(1)?,
                    name_en: row.get(2)?,
                    description_de: row.get(3)?,
                    description_en: row.get(4)?,
                    icon_key: row.get(5)?,
                    sections_prompt: row.get(6)?,
                    is_builtin: row.get::<_, i64>(7)? != 0,
                    created_at: parse_dt(&row.get::<_, String>(8)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_meeting_template(&self, template_id: &str) -> Result<Option<MeetingTemplate>> {
        Ok(self
            .list_meeting_templates()?
            .into_iter()
            .find(|t| t.id == template_id))
    }

    pub fn upsert_meeting_template(&self, tpl: &MeetingTemplate) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO meeting_templates (
                id, name_de, name_en, description_de, description_en, icon_key,
                sections_prompt, is_builtin, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                name_de = excluded.name_de,
                name_en = excluded.name_en,
                description_de = excluded.description_de,
                description_en = excluded.description_en,
                icon_key = excluded.icon_key,
                sections_prompt = excluded.sections_prompt",
            params![
                tpl.id,
                tpl.name_de,
                tpl.name_en,
                tpl.description_de,
                tpl.description_en,
                tpl.icon_key,
                tpl.sections_prompt,
                tpl.is_builtin as i64,
                tpl.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_meeting_template(&self, template_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let affected = conn.execute(
            "DELETE FROM meeting_templates WHERE id = ?1 AND is_builtin = 0",
            params![template_id],
        )?;
        Ok(affected > 0)
    }

    pub fn reset_meeting_template(&self, template_id: &str) -> Result<Vec<MeetingTemplate>> {
        if let Some(builtin) = seed::builtin_meeting_templates()
            .into_iter()
            .find(|t| t.id == template_id)
        {
            self.upsert_meeting_template(&builtin)?;
        }
        self.list_meeting_templates()
    }

    // -------------------------------------------------------------------------
    // Meeting Folders & Recurring Series Auto-Add Rules
    // -------------------------------------------------------------------------

    pub fn list_meeting_folders(&self) -> Result<Vec<MeetingFolder>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, color, description, auto_series_keys_json, created_at,
                    (SELECT COUNT(*) FROM meeting_folder_links l WHERE l.folder_id = meeting_folders.id)
             FROM meeting_folders
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let keys_json: String = row.get(4)?;
                Ok(MeetingFolder {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    description: row.get(3)?,
                    auto_series_keys: serde_json::from_str(&keys_json).unwrap_or_default(),
                    created_at: parse_dt(&row.get::<_, String>(5)?),
                    meeting_count: row.get::<_, i64>(6)? as usize,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn upsert_meeting_folder(&self, folder: &MeetingFolder) -> Result<()> {
        let keys_json = serde_json::to_string(&folder.auto_series_keys)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO meeting_folders (id, name, color, description, auto_series_keys_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                color = excluded.color,
                description = excluded.description,
                auto_series_keys_json = excluded.auto_series_keys_json",
            params![
                folder.id,
                folder.name,
                folder.color,
                folder.description,
                keys_json,
                folder.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_meeting_folder(&self, folder_id: &str) -> Result<bool> {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "DELETE FROM meeting_folder_links WHERE folder_id = ?1",
            params![folder_id],
        );
        let affected = conn.execute(
            "DELETE FROM meeting_folders WHERE id = ?1",
            params![folder_id],
        )?;
        Ok(affected > 0)
    }

    pub fn set_meeting_folders(&self, meeting_id: &str, folder_ids: &[String]) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM meeting_folder_links WHERE meeting_id = ?1",
            params![meeting_id],
        )?;
        for fid in folder_ids {
            conn.execute(
                "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
                params![meeting_id, fid],
            )?;
        }
        Ok(())
    }

    pub fn add_meetings_to_folder(&self, meeting_ids: &[String], folder_id: &str) -> Result<()> {
        let conn = self.conn.lock();
        for mid in meeting_ids {
            conn.execute(
                "INSERT OR IGNORE INTO meeting_folder_links (meeting_id, folder_id) VALUES (?1, ?2)",
                params![mid, folder_id],
            )?;
        }
        Ok(())
    }

    /// Registers a recurring series key on `folder_id` and retro-links all existing matching meetings.
    pub fn add_series_auto_folder(
        &self,
        folder_id: &str,
        series_key: &str,
    ) -> Result<Vec<MeetingFolder>> {
        let clean_key = series_key.trim().to_lowercase();
        if !clean_key.is_empty() {
            if let Some(mut fld) = self
                .list_meeting_folders()?
                .into_iter()
                .find(|f| f.id == folder_id)
            {
                if !fld
                    .auto_series_keys
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(&clean_key))
                {
                    fld.auto_series_keys.push(clean_key.clone());
                    self.upsert_meeting_folder(&fld)?;
                }
                let matching_ids: Vec<String> = {
                    let conn = self.conn.lock();
                    let mut stmt = conn.prepare("SELECT id, title FROM meetings")?;
                    let rows = stmt
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                        .filter_map(|r| r.ok())
                        .filter(|(_, title)| {
                            compute_series_key(title)
                                .as_deref()
                                .map(|k| k.eq_ignore_ascii_case(&clean_key))
                                .unwrap_or(false)
                        })
                        .map(|(id, _)| id)
                        .collect();
                    rows
                };
                self.add_meetings_to_folder(&matching_ids, folder_id)?;
            }
        }
        self.list_meeting_folders()
    }
}

#[cfg(test)]
mod scheduled_meetings_tests {
    use super::*;
    use chrono::Utc;

    fn sample_meeting(id: &str, status: MeetingStatus) -> Meeting {
        Meeting {
            id: id.to_string(),
            title: format!("Meeting {id}"),
            calendar_event_id: None,
            detected_app: "Zoom".into(),
            project_tag: None,
            started_at: Utc::now(),
            ended_at: None,
            status,
            template_id: "general".into(),
            prep_brief: None,
            calendar_description: None,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants: vec![],
            transcript_count: 0,
            screenshare_count: 0,
            duration_ms: None,
            folder_ids: vec![],
            series_key: None,
        }
    }

    #[test]
    fn list_scheduled_meetings_returns_only_scheduled_status() {
        let storage = StorageEngine::open_in_memory().unwrap();
        storage
            .save_meeting(&sample_meeting("mtg_sched_1", MeetingStatus::Scheduled))
            .unwrap();
        storage
            .save_meeting(&sample_meeting("mtg_live_1", MeetingStatus::Live))
            .unwrap();
        storage
            .save_meeting(&sample_meeting("mtg_done_1", MeetingStatus::Completed))
            .unwrap();

        let scheduled = storage.list_scheduled_meetings().unwrap();
        assert!(scheduled
            .iter()
            .all(|m| m.status == MeetingStatus::Scheduled));
        assert!(scheduled.iter().any(|m| m.id == "mtg_sched_1"));
        assert!(!scheduled.iter().any(|m| m.id == "mtg_live_1"));
        assert!(!scheduled.iter().any(|m| m.id == "mtg_done_1"));
    }
}
