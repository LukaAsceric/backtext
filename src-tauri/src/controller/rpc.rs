use super::{format_shortcut_display, normalize_voice_typing_trigger_mode, AppController};
use anyhow::Result;
use backtext_ai::{
    download_nemotron_model, download_whisper_model, list_nemotron_models, list_ollama_models,
    list_provider_models, list_whisper_models, stop_crispasr_server, stop_whisper_server,
    test_provider_connection,
};
use backtext_core::*;
use backtext_meeting::{neural_voiceprint_model_status, warm_neural_embedding_model};
use backtext_storage::granola_import::detect_local_granola_cache_path;
use backtext_storage::secrets::{
    KEY_ANTHROPIC, KEY_DEEPGRAM, KEY_GEMINI, KEY_OPENAI, KEY_OPENROUTER, KEY_PRIMALABS,
};
use chrono::Utc;
use serde_json::Value;

/// Vault entry that holds the API key of a built-in provider.
fn api_key_secret_name(provider: &str) -> Result<String> {
    Ok(match provider {
        "openai" => KEY_OPENAI.to_string(),
        "anthropic" => KEY_ANTHROPIC.to_string(),
        "gemini" => KEY_GEMINI.to_string(),
        "openrouter" => KEY_OPENROUTER.to_string(),
        "primalabs" => KEY_PRIMALABS.to_string(),
        "deepgram" => KEY_DEEPGRAM.to_string(),
        _ => backtext_core::compat_llm_provider(provider)
            .map(|p| p.secret_key())
            .ok_or_else(|| anyhow::anyhow!("Unknown API key provider: {provider}"))?,
    })
}

impl AppController {
    /// Dispatches a named command from either Tauri IPC or the HTTP JSON bridge.
    pub async fn dispatch_rpc(&self, cmd: &str, args: Value) -> Result<Value> {
        match cmd {
            "get_bootstrap" => Ok(serde_json::to_value(self.bootstrap().await?)?),
            "get_daemon_telemetry" => Ok(serde_json::to_value(self.get_telemetry())?),
            "check_permissions" => Ok(serde_json::to_value(
                self.sensors.check_permissions_fresh().await,
            )?),
            "request_permission" => {
                let kind = args
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("screen");
                Ok(serde_json::to_value(
                    self.sensors.request_permission(kind).await?,
                )?)
            }
            "open_permission_settings" => {
                let kind = args
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("screen");
                self.sensors.open_permission_settings(kind).await?;
                Ok(serde_json::json!({ "ok": true }))
            }
            "clear_demo_data" => {
                let removed = self.storage.clear_demo_data()?;
                self.update_telemetry(|t| t.demo_data_present = false);
                Ok(serde_json::json!({ "removed": removed }))
            }
            "set_capture_pause" => {
                let minutes = args.get("minutes").and_then(|v| v.as_i64());
                let reason = args
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                Ok(serde_json::to_value(
                    self.set_capture_pause(minutes, reason),
                )?)
            }
            "get_meeting_detail" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.storage.get_meeting_detail(id)?)?)
            }
            "start_live_meeting" => {
                let existing = args
                    .get("existingMeetingId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let title = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let app = args
                    .get("detectedApp")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                Ok(serde_json::to_value(
                    self.start_live_meeting(existing, title, app)?,
                )?)
            }
            "simulate_live_meeting_activity" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(
                    self.simulate_live_meeting_activity(id)?,
                )?)
            }
            "capture_real_dual_audio_turn" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let secs = args
                    .get("durationSecs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(6);
                Ok(serde_json::to_value(
                    self.capture_real_dual_audio_turn(id, secs).await?,
                )?)
            }
            "stop_and_summarize_meeting" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(
                    self.stop_and_summarize_meeting(id).await?,
                )?)
            }
            "update_meeting_notes" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let notes = args.get("rawNotes").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.update_meeting_user_notes(id, notes)?;
                Ok(serde_json::json!({ "ok": true }))
            }
            "update_meeting_enhanced_notes" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let md = args
                    .get("enhancedMarkdown")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail = self.storage.update_meeting_enhanced_markdown(id, md)?;
                self.events.publish(BacktextEvent::MeetingNotesUpdated {
                    meeting_id: id.to_string(),
                    enhanced_markdown: md.to_string(),
                });
                Ok(serde_json::to_value(detail)?)
            }
            "restore_meeting_note_revision" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let rev_id = args
                    .get("revisionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail = self.storage.restore_meeting_note_revision(id, rev_id)?;
                if let Some(ref d) = detail {
                    self.events.publish(BacktextEvent::MeetingNotesUpdated {
                        meeting_id: id.to_string(),
                        enhanced_markdown: d.meeting.enhanced_markdown.clone(),
                    });
                }
                Ok(serde_json::to_value(detail)?)
            }
            "set_meeting_template" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let template_id = args
                    .get("templateId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("general");
                let regenerate = args
                    .get("regenerate")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                self.storage.update_meeting_template_id(id, template_id)?;
                if regenerate {
                    let res = self.enhance_meeting(id).await?;
                    self.events.publish(BacktextEvent::MeetingNotesUpdated {
                        meeting_id: id.to_string(),
                        enhanced_markdown: res.enhanced_markdown,
                    });
                }
                let detail = self.storage.get_meeting_detail(id)?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "rewrite_meeting_notes" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let instruction = args
                    .get("instruction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Strukturiere die Notizen prägnanter.");
                let (_ai_guard, mut cancel_rx) = self.register_ai_run(&format!("meeting:{id}"));
                let rewrite_fut = self.ai.rewrite_meeting_notes(
                    &self.storage,
                    Some(&self.events),
                    id,
                    instruction,
                );
                tokio::select! {
                    biased;
                    _ = Self::wait_for_ai_cancel(&mut cancel_rx) => {
                        anyhow::bail!("{}", super::AI_RUN_CANCELLED_ERR);
                    }
                    res = rewrite_fut => {
                        let _ = res?;
                    }
                }
                Ok(serde_json::to_value(self.storage.get_meeting_detail(id)?)?)
            }
            "save_meeting_template" => {
                let tpl_val = args.get("template").cloned().unwrap_or_default();
                let id = tpl_val
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("tpl_{}", uuid::Uuid::new_v4().simple()));
                let name_de = tpl_val
                    .get("name_de")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name_de.is_empty() {
                    anyhow::bail!("Template-Name darf nicht leer sein.");
                }
                let name_en = tpl_val
                    .get("name_en")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&name_de)
                    .to_string();
                let description_de = tpl_val
                    .get("description_de")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let description_en = tpl_val
                    .get("description_en")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&description_de)
                    .to_string();
                let icon_key = tpl_val
                    .get("icon_key")
                    .and_then(|v| v.as_str())
                    .unwrap_or("sparkles")
                    .to_string();
                let sections_prompt = tpl_val
                    .get("sections_prompt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("### Zusammenfassung\n### Entscheidungen\n### Action Items")
                    .trim()
                    .to_string();
                let existing = self.storage.get_meeting_template(&id)?;
                let tpl = MeetingTemplate {
                    id,
                    name_de,
                    name_en,
                    description_de,
                    description_en,
                    icon_key,
                    sections_prompt,
                    is_builtin: existing.as_ref().map(|t| t.is_builtin).unwrap_or(false),
                    created_at: existing.map(|t| t.created_at).unwrap_or_else(Utc::now),
                };
                self.storage.upsert_meeting_template(&tpl)?;
                Ok(serde_json::to_value(
                    self.storage.list_meeting_templates()?,
                )?)
            }
            "delete_meeting_template" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_meeting_template(id)?;
                Ok(serde_json::to_value(
                    self.storage.list_meeting_templates()?,
                )?)
            }
            "reset_meeting_template" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.reset_meeting_template(id)?;
                Ok(serde_json::to_value(
                    self.storage.list_meeting_templates()?,
                )?)
            }
            "save_meeting_folder" => {
                let fld_val = args.get("folder").cloned().unwrap_or_default();
                let id = fld_val
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("fld_{}", uuid::Uuid::new_v4().simple()));
                let name = fld_val
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name.is_empty() {
                    anyhow::bail!("Ordnername darf nicht leer sein.");
                }
                let color = fld_val
                    .get("color")
                    .and_then(|v| v.as_str())
                    .unwrap_or("#B85838")
                    .to_string();
                let description = fld_val
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let existing = self
                    .storage
                    .list_meeting_folders()?
                    .into_iter()
                    .find(|f| f.id == id);
                let auto_series_keys = fld_val
                    .get("auto_series_keys")
                    .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
                    .or_else(|| existing.as_ref().map(|f| f.auto_series_keys.clone()))
                    .unwrap_or_default();
                let folder = MeetingFolder {
                    id,
                    name,
                    color,
                    description,
                    auto_series_keys,
                    created_at: existing.map(|f| f.created_at).unwrap_or_else(Utc::now),
                    meeting_count: 0,
                };
                self.storage.upsert_meeting_folder(&folder)?;
                Ok(serde_json::to_value(self.storage.list_meeting_folders()?)?)
            }
            "delete_meeting_folder" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_meeting_folder(id)?;
                Ok(serde_json::json!({
                    "folders": self.storage.list_meeting_folders()?,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "set_meeting_folders" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let folder_ids: Vec<String> = args
                    .get("folderIds")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                self.storage.set_meeting_folders(mid, &folder_ids)?;
                Ok(serde_json::json!({
                    "detail": self.storage.get_meeting_detail(mid)?,
                    "folders": self.storage.list_meeting_folders()?,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "add_meetings_to_folder" => {
                let meeting_ids: Vec<String> = args
                    .get("meetingIds")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let folder_id = args.get("folderId").and_then(|v| v.as_str()).unwrap_or("");
                self.storage
                    .add_meetings_to_folder(&meeting_ids, folder_id)?;
                Ok(serde_json::json!({
                    "folders": self.storage.list_meeting_folders()?,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "add_series_auto_folder" => {
                let folder_id = args.get("folderId").and_then(|v| v.as_str()).unwrap_or("");
                let series_key = args.get("seriesKey").and_then(|v| v.as_str()).unwrap_or("");
                let folders = self.storage.add_series_auto_folder(folder_id, series_key)?;
                Ok(serde_json::json!({
                    "folders": folders,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "update_meeting_title" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.update_meeting_title(id, title)?;
                Ok(serde_json::to_value(self.storage.get_meeting_detail(id)?)?)
            }
            "delete_meeting" => {
                let id = args
                    .get("meetingId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let ctrl = self.clone();
                let (trash_item, meetings) = tokio::task::spawn_blocking(move || {
                    let trash_item = ctrl.delete_meeting(&id)?;
                    let meetings = ctrl.storage.list_meetings()?;
                    Ok::<_, anyhow::Error>((trash_item, meetings))
                })
                .await
                .map_err(|e| anyhow::anyhow!("Meeting-Löschen fehlgeschlagen: {e}"))??;
                Ok(serde_json::json!({
                    "trash_item": trash_item,
                    "meetings": meetings
                }))
            }
            "start_media_import" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let meeting_id = self.start_media_import(path).await?;
                Ok(serde_json::json!({ "meeting_id": meeting_id }))
            }
            "cancel_media_import" => {
                Ok(serde_json::json!({ "cancelled": self.cancel_media_import() }))
            }
            "get_media_import" => Ok(serde_json::to_value(self.get_media_import())?),
            "enhance_meeting" => {
                let id = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let res = self.enhance_meeting(id).await?;
                Ok(serde_json::to_value(res)?)
            }
            "toggle_action_item" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let aid = args.get("actionId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.toggle_action_item(mid, aid)?)?)
            }
            "delete_action_item" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let aid = args.get("actionId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.delete_action_item(mid, aid)?)?)
            }
            "edit_action_item" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let aid = args.get("actionId").and_then(|v| v.as_str()).unwrap_or("");
                let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("");
                let due_hint = args.get("dueHint").and_then(|v| v.as_str());
                let owner = args.get("owner").and_then(|v| v.as_str());
                Ok(serde_json::to_value(
                    self.edit_action_item(mid, aid, task, due_hint, owner)?,
                )?)
            }
            "assign_speaker" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let label = args
                    .get("speakerLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let name = args
                    .get("personName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let live_vp = {
                    let sessions = self.live_sessions.lock();
                    sessions
                        .get(mid)
                        .and_then(|rt| rt.attribution.cluster_centroid_with_model_for_label(label))
                };
                let mut person = self.storage.assign_speaker_identity_with_model(
                    mid,
                    label,
                    name,
                    email,
                    live_vp
                        .as_ref()
                        .map(|(vec, model)| (vec.as_slice(), model.as_str())),
                )?;
                if let Some(comp) = company {
                    if person.company.is_none() {
                        person.company = Some(comp.to_string());
                        let _ = self.storage.upsert_person(&person);
                    }
                }
                {
                    let mut sessions = self.live_sessions.lock();
                    if let Some(rt) = sessions.get_mut(mid) {
                        rt.attribution.mark_cluster_resolved(
                            label,
                            Some(person.id.clone()),
                            person.full_name.clone(),
                            person.email.clone(),
                        );
                    }
                }
                Ok(serde_json::to_value(self.storage.get_meeting_detail(mid)?)?)
            }
            "merge_meeting_speakers" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let source_label = args
                    .get("sourceSpeakerLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let target_label = args
                    .get("targetSpeakerLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail =
                    self.storage
                        .merge_meeting_speakers(mid, source_label, target_label)?;
                {
                    let mut sessions = self.live_sessions.lock();
                    if let Some(rt) = sessions.get_mut(mid) {
                        rt.attribution.merge_clusters(source_label, target_label);
                    }
                }
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "undo_speaker_merge" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let merge_id = args.get("mergeId").and_then(|v| v.as_str()).unwrap_or("");
                let detail = self.storage.undo_speaker_merge(mid, merge_id)?;
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "reassign_transcript_segments_speaker" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let segment_ids: Vec<String> = args
                    .get("segmentIds")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let person_name = args
                    .get("personName")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let target_speaker_label = args
                    .get("targetSpeakerLabel")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let detail = self.storage.reassign_transcript_segments_speaker(
                    mid,
                    &segment_ids,
                    person_name,
                    email,
                    company,
                    target_speaker_label,
                )?;
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "capture_meeting_screenshare" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let preferred_app = args
                    .get("preferredApp")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let captured = self
                    .capture_live_screenshare_if_changed(mid, preferred_app, true)
                    .await?;
                let detail = self.storage.get_meeting_detail(mid)?;
                Ok(serde_json::json!({
                    "captured": captured,
                    "detail": detail
                }))
            }
            "delete_screenshare_frame" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let frame_id = args.get("frameId").and_then(|v| v.as_str()).unwrap_or("");
                let detail = self.delete_screenshare_frame(mid, frame_id)?;
                Ok(serde_json::to_value(detail)?)
            }
            "add_meeting_participant" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let name = args
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let person_id = args
                    .get("personId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let detail = self
                    .storage
                    .add_meeting_participant(mid, name, email, company, person_id)?;
                let persons = self.storage.list_persons()?;
                Ok(serde_json::json!({
                    "detail": detail,
                    "persons": persons
                }))
            }
            "remove_meeting_participant" => {
                let mid = args.get("meetingId").and_then(|v| v.as_str()).unwrap_or("");
                let label = args
                    .get("speakerLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let detail = self.storage.remove_meeting_participant(mid, label)?;
                Ok(serde_json::to_value(detail)?)
            }
            "upsert_person" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("per_{}", uuid::Uuid::new_v4().simple()));
                let full_name = args
                    .get("fullName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if full_name.is_empty() {
                    anyhow::bail!("Name darf nicht leer sein.");
                }
                let existing = self
                    .storage
                    .list_persons()?
                    .into_iter()
                    .find(|p| p.id == id);
                let email = args
                    .get("email")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let company = args
                    .get("company")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let role_notes = args
                    .get("roleNotes")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let person = Person {
                    id,
                    full_name,
                    email,
                    company,
                    role_notes,
                    voiceprint_samples: existing
                        .as_ref()
                        .map(|p| p.voiceprint_samples)
                        .unwrap_or(0),
                    voiceprint_confidence: existing
                        .as_ref()
                        .map(|p| p.voiceprint_confidence)
                        .unwrap_or(0.0),
                    voiceprint_model: existing
                        .as_ref()
                        .map(|p| p.voiceprint_model.clone())
                        .unwrap_or_else(default_voiceprint_model),
                    meeting_count: existing.as_ref().map(|p| p.meeting_count).unwrap_or(0),
                    open_commitments: existing
                        .as_ref()
                        .map(|p| p.open_commitments.clone())
                        .unwrap_or_default(),
                    last_seen_at: existing
                        .as_ref()
                        .and_then(|p| p.last_seen_at)
                        .or_else(|| Some(Utc::now())),
                };
                self.storage.upsert_person(&person)?;
                Ok(serde_json::to_value(self.storage.list_persons()?)?)
            }
            "reset_person_voiceprint" => {
                let pid = args.get("personId").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.reset_person_voiceprint(pid)?;
                Ok(serde_json::to_value(self.storage.list_persons()?)?)
            }
            "delete_person" => {
                let pid = args.get("personId").and_then(|v| v.as_str()).unwrap_or("");
                let trash_item = self.storage.trash_person(pid)?;
                Ok(serde_json::json!({
                    "trash_item": trash_item,
                    "persons": self.storage.list_persons()?
                }))
            }
            "get_live_assist_state" => {
                let (answer, cheat_sheet) = self.live_assist_state();
                let language = self.storage.get_user_profile()?.ui_language;
                Ok(serde_json::json!({
                    "answer": answer,
                    "cheat_sheet": cheat_sheet,
                    "language": language
                }))
            }
            "start_live_assist" => {
                let force_ai = args
                    .get("force_ai")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                self.start_live_assist(force_ai);
                Ok(serde_json::json!({ "started": true }))
            }
            "close_live_assist" => {
                self.close_live_answer();
                Ok(serde_json::json!({ "closed": true }))
            }
            "toggle_cheat_sheet_overlay" => {
                let meeting_id = args.get("meeting_id").and_then(|v| v.as_str());
                self.toggle_cheat_sheet_overlay(meeting_id);
                Ok(serde_json::to_value(self.live_assist_state().1)?)
            }
            "get_cheat_sheet" => {
                let id = args
                    .get("meeting_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                Ok(serde_json::to_value(self.storage.get_cheat_sheet(id)?)?)
            }
            "save_cheat_sheet" => {
                let sheet: CheatSheet =
                    serde_json::from_value(args.get("sheet").cloned().unwrap_or_default())?;
                Ok(serde_json::to_value(self.save_cheat_sheet(sheet)?)?)
            }
            "generate_cheat_sheet" => {
                let id = args
                    .get("meeting_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                Ok(serde_json::to_value(self.generate_cheat_sheet(id).await?)?)
            }
            "get_live_assist_settings" => Ok(serde_json::to_value(
                self.storage.get_live_assist_settings()?,
            )?),
            "save_live_assist_settings" => {
                // Shortcuts only change through the native command that also registers them.
                let current = self.storage.get_live_assist_settings()?;
                let incoming: LiveAssistSettings =
                    serde_json::from_value(args.get("settings").cloned().unwrap_or_default())?;
                let next = LiveAssistSettings {
                    shortcut: current.shortcut,
                    cheat_sheet_shortcut: current.cheat_sheet_shortcut,
                    ..incoming
                };
                self.storage.save_live_assist_settings(&next)?;
                Ok(serde_json::to_value(next)?)
            }
            "list_trash" => Ok(serde_json::to_value(self.storage.list_trash()?)?),
            "restore_trash_item" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let restored = self.storage.restore_trash_item(id)?;
                Ok(serde_json::json!({
                    "restored": restored,
                    "meetings": self.storage.list_meetings()?,
                    "persons": self.storage.list_persons()?,
                    "trash": self.storage.list_trash()?
                }))
            }
            "delete_trash_item" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("id fehlt"))?;
                self.delete_trash(Some(id))?;
                Ok(serde_json::to_value(self.storage.list_trash()?)?)
            }
            "empty_trash" => {
                self.delete_trash(None)?;
                Ok(serde_json::to_value(self.storage.list_trash()?)?)
            }
            "run_chat_or_recipe" => {
                let mid = args
                    .get("meetingId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let input = args.get("input").and_then(|v| v.as_str()).unwrap_or("");
                let slug = args
                    .get("recipeSlug")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let thread_id = args
                    .get("threadId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let scope: Option<ChatScope> = args
                    .get("scope")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                let effective_thread_id = thread_id
                    .map(|s| s.to_string())
                    .or_else(|| mid.map(|m| format!("meeting:{m}")))
                    .unwrap_or_else(|| "global:workspace".to_string());
                let (_ai_guard, mut cancel_rx) =
                    self.register_ai_run(&format!("chat:{effective_thread_id}"));
                let chat_fut = self.ai.run_chat_or_recipe_with_thread_streaming(
                    &self.storage,
                    Some(&self.events),
                    mid,
                    input,
                    slug,
                    scope,
                    thread_id,
                );
                let reply = tokio::select! {
                    biased;
                    _ = Self::wait_for_ai_cancel(&mut cancel_rx) => {
                        self.events.publish(BacktextEvent::ChatStreamDelta {
                            thread_id: effective_thread_id,
                            message_id: String::new(),
                            delta: String::new(),
                            done: true,
                        });
                        anyhow::bail!("{}", super::AI_RUN_CANCELLED_ERR);
                    }
                    res = chat_fut => res?,
                };
                Ok(serde_json::to_value(reply)?)
            }
            "toggle_voice_typing" => {
                let mode = args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("system");
                let with_screen_context = args
                    .get("withScreenContext")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                self.toggle_voice_typing_with_context(mode, with_screen_context)
                    .await
            }
            "set_dictation_session_template" => {
                let template_id = args
                    .get("templateId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let page = args
                    .get("page")
                    .and_then(|v| v.as_u64())
                    .map(|p| p as usize);
                let source = args.get("source").and_then(|v| v.as_str());
                let page_only = args
                    .get("pageOnly")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let ok = self.set_dictation_session_template_with_meta(
                    template_id,
                    page,
                    source,
                    page_only,
                );
                Ok(serde_json::json!({ "ok": ok }))
            }
            "cancel_dictation" => Ok(serde_json::json!({
                "cancelled": self.cancel_dictation().await?
            })),
            "get_ai_settings" => Ok(serde_json::to_value(self.storage.get_ai_settings()?)?),
            "get_chat_messages" => {
                let thread_id = args
                    .get("threadId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("global:workspace");
                Ok(serde_json::to_value(
                    self.storage.list_chat_messages(thread_id)?,
                )?)
            }
            "list_chat_threads" => {
                let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(24) as usize;
                Ok(serde_json::to_value(
                    self.storage.list_chat_threads(limit)?,
                )?)
            }
            "delete_chat_thread" => {
                let thread_id = args.get("threadId").and_then(|v| v.as_str()).unwrap_or("");
                if !thread_id.is_empty() {
                    self.storage.delete_chat_thread(thread_id)?;
                }
                Ok(serde_json::to_value(self.storage.list_chat_threads(24)?)?)
            }
            "save_recipe" => {
                let rec: Recipe =
                    serde_json::from_value(args.get("recipe").cloned().unwrap_or_default())?;
                self.storage.upsert_recipe(&rec)?;
                Ok(serde_json::to_value(self.storage.list_recipes()?)?)
            }
            "delete_recipe" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_recipe(id)?;
                Ok(serde_json::to_value(self.storage.list_recipes()?)?)
            }
            "list_recipe_schedules" => Ok(serde_json::to_value(self.recipe_schedule_views()?)?),
            "save_recipe_schedule" => {
                let input: RecipeScheduleInput =
                    serde_json::from_value(args.get("schedule").cloned().unwrap_or_default())?;
                Ok(serde_json::to_value(self.save_recipe_schedule(input)?)?)
            }
            "delete_recipe_schedule" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.delete_recipe_schedule(id)?)?)
            }
            "run_recipe_schedule_now" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let (thread_id, _run) = self.run_recipe_schedule_now(id)?;
                Ok(serde_json::json!({ "thread_id": thread_id }))
            }
            "search_memory" => {
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let kind = args.get("sourceKind").and_then(|v| v.as_str());
                let proj = args.get("project").and_then(|v| v.as_str());
                Ok(serde_json::to_value(
                    self.storage.search_hybrid(q, 20, kind, proj, None)?,
                )?)
            }
            "search_text" => {
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let kinds: Vec<&str> = args
                    .get("sourceKinds")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|k| k.as_str()).collect())
                    .unwrap_or_default();
                let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(60);
                Ok(serde_json::to_value(self.storage.search_text(
                    q,
                    &kinds,
                    limit as usize,
                )?)?)
            }
            "capture_ambient_sample" => {
                let app = args
                    .get("appName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Arc Browser")
                    .to_string();
                let title = args
                    .get("windowTitle")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Dokumentation")
                    .to_string();
                let url = args
                    .get("browserUrl")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
                let text = args
                    .get("visibleText")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let clip = args
                    .get("clipboardText")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                self.capture_ambient_sample(app, title, url, text, clip)
            }
            "preview_privacy_filter" => {
                let app = args
                    .get("appName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Cursor");
                let title = args
                    .get("windowTitle")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Workspace");
                let url = args
                    .get("browserUrl")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let raw = args.get("rawText").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(
                    self.preview_privacy_filter(app, title, url, raw)?,
                )?)
            }
            "purge_recent_context" => {
                let mins = args.get("minutes").and_then(|v| v.as_i64()).unwrap_or(15);
                let deleted = self.storage.purge_recent_context(mins)?;
                self.clear_context_diagnostics();
                self.clear_recent_context_screenshots();
                Ok(serde_json::json!({ "deleted": deleted }))
            }
            "list_context_diagnostics" => {
                Ok(serde_json::to_value(self.list_context_diagnostics())?)
            }
            "clear_context_diagnostics" => {
                self.clear_context_diagnostics();
                Ok(serde_json::json!({ "cleared": true }))
            }
            "save_user_profile" => {
                let prof: UserProfile =
                    serde_json::from_value(args.get("profile").cloned().unwrap_or_default())?;
                self.storage.save_user_profile(&prof)?;
                Ok(serde_json::to_value(self.storage.get_user_profile()?)?)
            }
            "enroll_self_voiceprint" => {
                let secs = args
                    .get("durationSecs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(5);
                Ok(serde_json::to_value(
                    self.calibrate_real_voiceprint(secs).await?,
                )?)
            }
            "get_neural_voiceprint_status" => {
                Ok(serde_json::to_value(neural_voiceprint_model_status())?)
            }
            "download_neural_voiceprint_models" => {
                let status = tokio::task::spawn_blocking(|| warm_neural_embedding_model(true))
                    .await
                    .map_err(|e| anyhow::anyhow!("Neural model download task panicked: {e}"))??;
                let tel = self.update_telemetry(|t| {
                    t.speakrs_detected = true;
                    t.neural_voiceprints_ready = status.installed;
                    t.neural_voiceprint_backend = status.backend.clone();
                });
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::to_value(status)?)
            }
            "set_api_key" => {
                let provider = args.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                let value = args.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
                let key_name = api_key_secret_name(provider)?;
                self.storage.secrets().set_secret(&key_name, value)?;
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "delete_api_key" => {
                let provider = args.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                let key_name = api_key_secret_name(provider)?;
                self.storage.secrets().delete_secret(&key_name)?;
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "test_provider_connection" => {
                let provider = args
                    .get("provider")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ollama");
                let settings = self.storage.get_ai_settings()?;
                let res = test_provider_connection(
                    self.ai.http_client(),
                    provider,
                    &settings,
                    self.storage.secrets(),
                )
                .await;
                Ok(serde_json::to_value(res)?)
            }
            "list_provider_models" => {
                let provider = args
                    .get("provider")
                    .and_then(|v| v.as_str())
                    .unwrap_or("primalabs");
                let settings = self.storage.get_ai_settings()?;
                let models = list_provider_models(
                    self.ai.http_client(),
                    provider,
                    &settings,
                    self.storage.secrets(),
                )
                .await;
                Ok(serde_json::to_value(models)?)
            }
            "set_hover_shortcut" => {
                let shortcut = args
                    .get("shortcut")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Alt+Space")
                    .trim()
                    .to_string();
                let mut settings = self.storage.get_ai_settings()?;
                settings.hover_shortcut = shortcut.clone();
                self.storage.save_ai_settings(&settings)?;
                let display = format_shortcut_display(&shortcut);
                let tel = self.update_telemetry(|t| t.global_shortcut = display.clone());
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "shortcut": shortcut, "display": display }))
            }
            "set_voice_typing_shortcut" => {
                let shortcut = args
                    .get("shortcut")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Alt+Shift+D")
                    .trim()
                    .to_string();
                let mut settings = self.storage.get_ai_settings()?;
                settings.voice_typing_shortcut = shortcut.clone();
                self.storage.save_ai_settings(&settings)?;
                let display = format_shortcut_display(&shortcut);
                let tel = self.update_telemetry(|t| t.voice_typing_shortcut = display.clone());
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "shortcut": shortcut, "display": display }))
            }
            "set_voice_typing_context_shortcut" => {
                let shortcut = args
                    .get("shortcut")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let mut settings = self.storage.get_ai_settings()?;
                settings.voice_typing_context_shortcut = shortcut.clone();
                self.storage.save_ai_settings(&settings)?;
                let display = format_shortcut_display(&shortcut);
                let tel =
                    self.update_telemetry(|t| t.voice_typing_context_shortcut = display.clone());
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "shortcut": shortcut, "display": display }))
            }
            "set_voice_typing_trigger_mode" => {
                let raw_mode = args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("toggle");
                let mode = normalize_voice_typing_trigger_mode(raw_mode).to_string();
                let mut settings = self.storage.get_ai_settings()?;
                settings.voice_typing_trigger_mode = mode.clone();
                self.storage.save_ai_settings(&settings)?;
                let tel = self.update_telemetry(|t| t.voice_typing_trigger_mode = mode.clone());
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "mode": mode }))
            }
            "set_hide_dock_icon" => {
                let hidden = args
                    .get("hidden")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                self.storage.set_hide_dock_icon(hidden)?;
                let tel = self.update_telemetry(|t| t.hide_dock_icon = hidden);
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
                Ok(serde_json::json!({ "hidden": hidden }))
            }
            "get_usage_stats" => Ok(serde_json::to_value(self.usage_stats_info()?)?),
            "set_usage_stats_enabled" => {
                let enabled = args
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| anyhow::anyhow!("enabled fehlt"))?;
                Ok(serde_json::to_value(
                    self.set_usage_stats_enabled(enabled)?,
                )?)
            }
            "list_ollama_models" => {
                let settings = self.storage.get_ai_settings()?;
                let models = list_ollama_models(self.ai.http_client(), &settings.ollama_url).await;
                Ok(serde_json::to_value(models)?)
            }
            "list_whisper_models" => Ok(serde_json::to_value(list_whisper_models())?),
            "download_whisper_model" => {
                let model_id = args
                    .get("modelId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ggml-base");
                let info =
                    download_whisper_model(self.ai.http_client(), model_id, &self.events).await?;
                Ok(serde_json::to_value(info)?)
            }
            "list_nemotron_models" => Ok(serde_json::to_value(list_nemotron_models())?),
            "download_nemotron_model" => {
                let model_id = args
                    .get("modelId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("cohere-transcribe-2-q8_0");
                let info =
                    download_nemotron_model(self.ai.http_client(), model_id, &self.events).await?;
                Ok(serde_json::to_value(info)?)
            }
            "delete_nemotron_model" => {
                let model_id = args
                    .get("modelId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let models = backtext_ai::delete_nemotron_model(model_id).await?;
                if let Ok(mut ai) = self.storage.get_ai_settings() {
                    if ai.nemotron_model_id == model_id {
                        ai.nemotron_model_id = models
                            .iter()
                            .find(|m| m.installed)
                            .map(|m| m.id.clone())
                            .unwrap_or_else(|| "cohere-transcribe-2-q8_0".to_string());
                        let _ = self.storage.save_ai_settings(&ai);
                    }
                }
                Ok(serde_json::to_value(models)?)
            }
            "refresh_stt_model_catalog" => Ok(serde_json::to_value(
                backtext_ai::refresh_remote_stt_catalog(self.ai.http_client()).await?,
            )?),
            "list_crispasr_backends" => {
                Ok(serde_json::to_value(backtext_ai::list_crispasr_backends())?)
            }
            "add_custom_gguf_model" => {
                let source = args
                    .get("source")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let name = args.get("name").and_then(|v| v.as_str());
                let backend = args.get("backend").and_then(|v| v.as_str());
                let info = backtext_ai::add_custom_gguf_model(
                    self.ai.http_client(),
                    source,
                    name,
                    backend,
                    &self.events,
                )
                .await?;
                let models = list_nemotron_models();
                Ok(serde_json::json!({
                    "model": info,
                    "models": models,
                }))
            }
            "remove_custom_gguf_model" => {
                let model_id = args
                    .get("modelId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                backtext_ai::stop_crispasr_server().await;
                let models = backtext_ai::remove_custom_gguf_model(model_id)?;
                if let Ok(mut ai) = self.storage.get_ai_settings() {
                    if ai.nemotron_model_id == model_id {
                        ai.nemotron_model_id = models
                            .iter()
                            .find(|m| m.installed)
                            .map(|m| m.id.clone())
                            .unwrap_or_else(|| "cohere-transcribe-2-q8_0".to_string());
                        let _ = self.storage.save_ai_settings(&ai);
                    }
                }
                Ok(serde_json::to_value(models)?)
            }
            "sync_calendars" => {
                let imported = self.sync_calendars().await?;
                Ok(serde_json::json!({
                    "imported": imported,
                    "meetings": self.storage.list_meetings()?,
                    "feeds": self.storage.list_calendar_feeds()?
                }))
            }
            "add_calendar_feed" => {
                let name = args
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Mein Kalender");
                let ics_url = args
                    .get("icsUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if !ics_url.is_empty() {
                    let validated = backtext_platform::ics::validate_ics_url(ics_url)?;
                    let mut feeds = self.storage.list_calendar_feeds()?;
                    feeds.push(CalendarFeedConfig {
                        id: format!("calfeed_{}", uuid::Uuid::new_v4().simple()),
                        name: name.to_string(),
                        ics_url: validated.to_string(),
                        enabled: true,
                        last_synced_at: None,
                    });
                    self.storage.save_calendar_feeds(&feeds)?;
                }
                let _ = self.sync_calendars().await;
                Ok(serde_json::to_value(self.storage.list_calendar_feeds()?)?)
            }
            "delete_calendar_feed" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let mut feeds = self.storage.list_calendar_feeds()?;
                feeds.retain(|f| f.id != id);
                self.storage.save_calendar_feeds(&feeds)?;
                Ok(serde_json::to_value(feeds)?)
            }
            "check_for_updates" => Ok(serde_json::to_value(self.check_for_updates().await?)?),
            "install_update" => {
                let download_url = args
                    .get("downloadUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let asset_name = args.get("assetName").and_then(|v| v.as_str());
                let res = crate::updater::download_and_install_update(
                    self.ai.http_client(),
                    &self.events,
                    download_url,
                    asset_name,
                )
                .await?;
                Ok(res)
            }
            "setup_persistent_signing" => {
                let res = crate::updater::ensure_persistent_signing_cert_and_sign_current().await?;
                let ready = crate::updater::is_persistent_signing_ready();
                let tel = self.update_telemetry(|t| t.persistent_signing_ready = ready);
                self.events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(tel.clone()));
                Ok(serde_json::json!({
                    "result": res,
                    "telemetry": tel
                }))
            }
            "upsert_vocabulary" => {
                let str_arg = |key: &str| {
                    args.get(key)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                };
                if let Some(raw_term) = str_arg("term") {
                    let term = validate_vocabulary_term(&raw_term).map_err(anyhow::Error::msg)?;
                    // Omitted optional fields keep the stored values when editing by id.
                    let existing = match str_arg("id") {
                        Some(id) => self.storage.get_vocabulary_by_id(&id)?,
                        None => None,
                    };
                    let misspellings = match args.get("misspellings").filter(|v| !v.is_null()) {
                        Some(raw) => serde_json::from_value::<Vec<String>>(raw.clone())?,
                        None => existing
                            .as_ref()
                            .map(|e| e.misspellings.clone())
                            .unwrap_or_default(),
                    };
                    let source = str_arg("source")
                        .filter(|s| {
                            matches!(s.as_str(), "manual" | "auto_dictation" | "auto_jargon")
                        })
                        .or_else(|| existing.as_ref().map(|e| e.source.clone()))
                        .unwrap_or_else(|| "manual".into());
                    let phonetic_hint = if args.get("phoneticHint").is_some() {
                        str_arg("phoneticHint")
                    } else {
                        existing.as_ref().and_then(|e| e.phonetic_hint.clone())
                    };
                    let project_tag = if args.get("projectTag").is_some() {
                        str_arg("projectTag")
                    } else {
                        existing.as_ref().and_then(|e| e.project_tag.clone())
                    };
                    self.storage.upsert_vocabulary(&VocabularyEntry {
                        id: existing
                            .as_ref()
                            .map(|e| e.id.clone())
                            .unwrap_or_else(|| format!("voc_{}", uuid::Uuid::new_v4().simple())),
                        misspellings: normalize_misspellings(&term, &misspellings),
                        term,
                        phonetic_hint,
                        category: str_arg("category")
                            .or_else(|| existing.as_ref().map(|e| e.category.clone()))
                            .unwrap_or_else(|| "Fachbegriff".into()),
                        project_tag,
                        source,
                        use_count: 0,
                        last_used_at: None,
                        created_at: Utc::now(),
                    })?;
                    self.sync_ocr_custom_words();
                }
                Ok(serde_json::to_value(self.storage.list_vocabulary()?)?)
            }
            "undo_auto_added_vocabulary" => {
                let entry_id = args.get("entryId").and_then(|v| v.as_str()).unwrap_or("");
                Ok(serde_json::to_value(self.undo_auto_added_vocabulary(
                    entry_id,
                    args.get("term").and_then(|v| v.as_str()),
                    args.get("addedMisspellingOnly").and_then(|v| v.as_str()),
                )?)?)
            }
            "delete_vocabulary" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_vocabulary(id)?;
                self.sync_ocr_custom_words();
                Ok(serde_json::to_value(self.storage.list_vocabulary()?)?)
            }
            "toggle_learned_preference" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let active = args
                    .get("isActive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                self.storage.toggle_learned_preference(id, active)?;
                Ok(serde_json::to_value(
                    self.storage.list_learned_preferences()?,
                )?)
            }
            "add_learned_preference" => {
                let category = args
                    .get("category")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Arbeitsweise")
                    .trim();
                let fact_text = args
                    .get("factText")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if !fact_text.is_empty() {
                    self.storage.upsert_learned_preference(&LearnedPreference {
                        id: format!("lp_{}", uuid::Uuid::new_v4().simple()),
                        category: if category.is_empty() {
                            "Arbeitsweise".to_string()
                        } else {
                            category.to_string()
                        },
                        fact_text: fact_text.to_string(),
                        confidence: 1.0,
                        source_ref: Some("Manuell".to_string()),
                        is_active: true,
                        created_at: Utc::now(),
                    })?;
                }
                Ok(serde_json::to_value(
                    self.storage.list_learned_preferences()?,
                )?)
            }
            "delete_learned_preference" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_learned_preference(id)?;
                Ok(serde_json::to_value(
                    self.storage.list_learned_preferences()?,
                )?)
            }
            "prune_expired_calendar_meetings" => {
                let grace = args
                    .get("graceMinutes")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(15);
                let pruned = self
                    .storage
                    .prune_expired_unrecorded_calendar_meetings(grace)?;
                Ok(serde_json::json!({
                    "pruned": pruned,
                    "meetings": self.storage.list_meetings()?
                }))
            }
            "toggle_privacy_rule" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let enabled = args
                    .get("isEnabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                self.storage.toggle_privacy_rule(id, enabled)?;
                Ok(serde_json::to_value(self.storage.list_privacy_rules()?)?)
            }
            "upsert_privacy_rule" => {
                let kind = args
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("app_bundle");
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
                let desc = args
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Benutzerdefinierte Regel");
                if !pattern.trim().is_empty() {
                    self.storage.upsert_privacy_rule(&PrivacyRule {
                        id: format!("priv_{}", uuid::Uuid::new_v4().simple()),
                        kind: kind.to_string(),
                        pattern: pattern.trim().to_string(),
                        description: desc.to_string(),
                        is_enabled: true,
                        is_builtin: false,
                    })?;
                }
                Ok(serde_json::to_value(self.storage.list_privacy_rules()?)?)
            }
            "delete_privacy_rule" => {
                let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.storage.delete_privacy_rule(id)?;
                Ok(serde_json::to_value(self.storage.list_privacy_rules()?)?)
            }
            "get_privacy_shield_state" => Ok(serde_json::to_value(
                crate::privacy_shield::build_privacy_shield_state(&self.storage)?,
            )?),
            "save_privacy_shield_settings" => {
                let mut current = self.storage.get_privacy_shield_settings()?;
                if let Some(mode) = args.get("captureMode").and_then(|v| v.as_str()) {
                    current.capture_mode = if mode == "only_included" {
                        "only_included".to_string()
                    } else {
                        "all_except_excluded".to_string()
                    };
                }
                if let Some(scrub) = args.get("scrubSecretsEnabled").and_then(|v| v.as_bool()) {
                    current.scrub_secrets_enabled = scrub;
                }
                self.storage.save_privacy_shield_settings(&current)?;
                let shield = crate::privacy_shield::build_privacy_shield_state(&self.storage)?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "set_privacy_app_included" => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let bundle_id = args.get("bundleId").and_then(|v| v.as_str()).unwrap_or("");
                let included = args
                    .get("included")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let shield = crate::privacy_shield::set_privacy_app_included(
                    &self.storage,
                    name,
                    bundle_id,
                    included,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "set_privacy_website_included" => {
                let domain = args.get("domain").and_then(|v| v.as_str()).unwrap_or("");
                let included = args
                    .get("included")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let shield = crate::privacy_shield::set_privacy_website_included(
                    &self.storage,
                    domain,
                    included,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "add_privacy_app" => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let bundle_id = args.get("bundleId").and_then(|v| v.as_str());
                let included = args
                    .get("included")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let shield = crate::privacy_shield::add_privacy_app(
                    &self.storage,
                    name,
                    bundle_id,
                    included,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "add_privacy_website" => {
                let domain = args.get("domain").and_then(|v| v.as_str()).unwrap_or("");
                let included = args
                    .get("included")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let shield =
                    crate::privacy_shield::add_privacy_website(&self.storage, domain, included)?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "remove_privacy_custom_item" => {
                let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("app");
                let rule_id = args.get("ruleId").and_then(|v| v.as_str());
                let identifier = args
                    .get("identifier")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let shield = crate::privacy_shield::remove_privacy_custom_item(
                    &self.storage,
                    kind,
                    rule_id,
                    identifier,
                )?;
                Ok(serde_json::json!({
                    "privacy_shield": shield,
                    "privacy_rules": self.storage.list_privacy_rules()?
                }))
            }
            "import_granola_files" => {
                let files: Vec<GranolaImportFile> = serde_json::from_value(
                    args.get("files").cloned().unwrap_or(serde_json::json!([])),
                )?;
                let target_folder_id = args
                    .get("targetFolderId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string());
                let storage = self.storage.clone();
                let events = self.events.clone();
                events.publish(BacktextEvent::GranolaImportProgress {
                    stage: "preparing".into(),
                    current_meeting: 0,
                    total_meetings: 0,
                    imported_meetings: 0,
                    skipped_duplicates: 0,
                    imported_segments: 0,
                    current_title: None,
                    progress_pct: 2,
                    message: format!("Analysiere {} Datei(en)…", files.len()),
                });
                let (result, meetings, folders, persons) = tokio::task::spawn_blocking(move || {
                    let result = storage.import_granola_files_with_progress(
                        &files,
                        target_folder_id.as_deref(),
                        |u| {
                            events.publish(BacktextEvent::GranolaImportProgress {
                                stage: u.stage,
                                current_meeting: u.current_meeting,
                                total_meetings: u.total_meetings,
                                imported_meetings: u.imported_meetings,
                                skipped_duplicates: u.skipped_duplicates,
                                imported_segments: u.imported_segments,
                                current_title: u.current_title,
                                progress_pct: u.progress_pct,
                                message: u.message,
                            });
                        },
                    )?;
                    let meetings = storage.list_meetings()?;
                    let folders = storage.list_meeting_folders()?;
                    let persons = storage.list_persons()?;
                    Ok::<_, anyhow::Error>((result, meetings, folders, persons))
                })
                .await
                .map_err(|e| anyhow::anyhow!("Granola-Import-Task fehlgeschlagen: {e}"))??;
                Ok(serde_json::json!({
                    "result": result,
                    "meetings": meetings,
                    "folders": folders,
                    "persons": persons
                }))
            }
            "import_local_granola_cache" => {
                let Some(cache_path) = detect_local_granola_cache_path() else {
                    anyhow::bail!(
                        "Kein lokaler Granola-Cache unter ~/Library/Application Support/Granola gefunden."
                    );
                };
                let target_folder_id = args
                    .get("targetFolderId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string());
                let storage = self.storage.clone();
                let events = self.events.clone();
                events.publish(BacktextEvent::GranolaImportProgress {
                    stage: "reading_cache".into(),
                    current_meeting: 0,
                    total_meetings: 0,
                    imported_meetings: 0,
                    skipped_duplicates: 0,
                    imported_segments: 0,
                    current_title: None,
                    progress_pct: 2,
                    message: "Lese lokalen Granola-Cache…".into(),
                });
                let (result, meetings, folders, persons) = tokio::task::spawn_blocking(move || {
                    let content = std::fs::read_to_string(&cache_path)?;
                    let file = GranolaImportFile {
                        name: cache_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("cache-v3.json")
                            .to_string(),
                        content_utf8: Some(content),
                        content_base64: None,
                    };
                    let result = storage.import_granola_files_with_progress(
                        &[file],
                        target_folder_id.as_deref(),
                        |u| {
                            events.publish(BacktextEvent::GranolaImportProgress {
                                stage: u.stage,
                                current_meeting: u.current_meeting,
                                total_meetings: u.total_meetings,
                                imported_meetings: u.imported_meetings,
                                skipped_duplicates: u.skipped_duplicates,
                                imported_segments: u.imported_segments,
                                current_title: u.current_title,
                                progress_pct: u.progress_pct,
                                message: u.message,
                            });
                        },
                    )?;
                    let meetings = storage.list_meetings()?;
                    let folders = storage.list_meeting_folders()?;
                    let persons = storage.list_persons()?;
                    Ok::<_, anyhow::Error>((result, meetings, folders, persons))
                })
                .await
                .map_err(|e| anyhow::anyhow!("Granola-Cache-Import fehlgeschlagen: {e}"))??;
                Ok(serde_json::json!({
                    "result": result,
                    "meetings": meetings,
                    "folders": folders,
                    "persons": persons
                }))
            }
            "save_mcp_policy" => {
                let pol: McpGovernancePolicy =
                    serde_json::from_value(args.get("policy").cloned().unwrap_or_default())?;
                self.storage.save_mcp_policy(&pol)?;
                Ok(serde_json::to_value(self.storage.get_mcp_policy()?)?)
            }
            "get_cloud_sync_state" => Ok(serde_json::to_value(self.get_cloud_sync_state().await?)?),
            "save_cloud_sync_settings" => {
                let settings: CloudSyncSettings =
                    serde_json::from_value(args.get("settings").cloned().unwrap_or_default())?;
                let sync_token = args
                    .get("syncToken")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let clear_sync_token = args
                    .get("clearSyncToken")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                Ok(serde_json::to_value(
                    self.save_cloud_sync_settings(settings, sync_token, clear_sync_token)
                        .await?,
                )?)
            }
            "test_cloud_sync_connection" => {
                let server_url = args
                    .get("serverUrl")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let allow_insecure_http = args.get("allowInsecureHttp").and_then(|v| v.as_bool());
                let sync_token = args
                    .get("syncToken")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                Ok(serde_json::to_value(
                    self.test_cloud_sync_connection(server_url, allow_insecure_http, sync_token)
                        .await?,
                )?)
            }
            "trigger_cloud_sync_now" => {
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                Ok(serde_json::to_value(
                    self.trigger_cloud_sync(force, false).await?,
                )?)
            }
            "purge_cloud_sync_remote" => {
                Ok(serde_json::to_value(self.purge_cloud_sync_remote().await?)?)
            }
            "save_ai_settings" => {
                let prev = self.storage.get_ai_settings().ok();
                let mut settings: AiProviderSettings =
                    serde_json::from_value(args.get("settings").cloned().unwrap_or_default())?;
                if settings.stt_provider == "local_whisper" {
                    settings.stt_provider = "local_nemotron".to_string();
                }
                settings.voice_typing_trigger_mode =
                    normalize_voice_typing_trigger_mode(&settings.voice_typing_trigger_mode)
                        .to_string();
                settings.voice_typing_replacements =
                    normalize_replacements(std::mem::take(&mut settings.voice_typing_replacements));
                self.storage.save_ai_settings(&settings)?;
                let mode_str = settings.voice_typing_trigger_mode.clone();
                self.update_telemetry(|t| t.voice_typing_trigger_mode = mode_str);
                stop_whisper_server().await;
                if settings.stt_provider != "local_nemotron"
                    || prev
                        .as_ref()
                        .map(|p| {
                            p.nemotron_model_id != settings.nemotron_model_id
                                || p.stt_language != settings.stt_language
                        })
                        .unwrap_or(false)
                {
                    stop_crispasr_server().await;
                }
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "set_voice_typing_polish" => {
                let mut settings = self.storage.get_ai_settings()?;
                if let Some(mode) = args.get("mode").and_then(|v| v.as_str()) {
                    let norm_mode = match mode.trim() {
                        "off" => "off",
                        "local_ollama" => "local_ollama",
                        _ => "router",
                    };
                    settings.voice_typing_polish_mode = norm_mode.to_string();
                    settings.voice_typing_ai_polish = norm_mode != "off";
                }
                if let Some(style) = args.get("style").and_then(|v| v.as_str()) {
                    let trimmed_style = style.trim();
                    let is_known_template = settings
                        .voice_typing_templates
                        .iter()
                        .any(|t| t.id == trimmed_style);
                    let norm_style = if is_known_template
                        || matches!(
                            trimmed_style,
                            "clean" | "professional" | "bullets" | "english" | "minimal" | "custom"
                        ) {
                        trimmed_style
                    } else {
                        "clean"
                    };
                    settings.voice_typing_polish_style = norm_style.to_string();
                    // Selecting an active style while polish was turned off automatically re-enables polish
                    if args.get("mode").is_none()
                        && (!settings.voice_typing_ai_polish
                            || settings.voice_typing_polish_mode == "off")
                    {
                        settings.voice_typing_ai_polish = true;
                        settings.voice_typing_polish_mode = "router".to_string();
                    }
                }
                self.storage.save_ai_settings(&settings)?;
                let active_target_pid = {
                    let guard = self.active_dictation.lock();
                    guard.as_ref().and_then(|st| {
                        if st.mode == "system" {
                            st.target_pid
                        } else {
                            None
                        }
                    })
                };
                if let Some(pid) = active_target_pid {
                    let _ = self.sensors.restore_app_focus(pid).await;
                }
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "invoke_mcp_inspector" => {
                let tool_name = args
                    .get("toolName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("get_live_context");
                let tool_args = args
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let client = args
                    .get("clientName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("backtext-inspector");
                let result =
                    self.mcp
                        .execute_tool(tool_name, &tool_args, client, "inspector-http")?;
                let audits = self.storage.list_mcp_audit_logs(30)?;
                Ok(serde_json::json!({
                    "result": result,
                    "audit_logs": audits
                }))
            }
            "list_context_tasks" => {
                let status = args
                    .get("status")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50)
                    .clamp(1, 200) as usize;
                Ok(serde_json::to_value(
                    self.storage.list_context_tasks(status, limit)?,
                )?)
            }
            "update_context_task_status" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Missing id"))?;
                let status = args
                    .get("status")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Missing status"))?;
                if let Some(updated) = self.storage.update_context_task_status(id, status)? {
                    self.events
                        .publish(BacktextEvent::ContextTaskUpdated(Box::new(updated)));
                }
                Ok(serde_json::to_value(self.context_tasks_overview()?)?)
            }
            "create_manual_task" => {
                let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("");
                let due_date = args.get("dueDate").and_then(|v| v.as_str());
                let owner = args.get("owner").and_then(|v| v.as_str());
                let project_tag = args.get("projectTag").and_then(|v| v.as_str());
                Ok(serde_json::to_value(self.create_manual_task(
                    task,
                    due_date,
                    owner,
                    project_tag,
                )?)?)
            }
            "edit_context_task" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Missing id"))?;
                let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("");
                let due_hint = args.get("dueHint").and_then(|v| v.as_str());
                let owner = args.get("owner").and_then(|v| v.as_str());
                let project_tag = args.get("projectTag").and_then(|v| v.as_str());
                Ok(serde_json::to_value(self.edit_context_task(
                    id,
                    task,
                    due_hint,
                    owner,
                    project_tag,
                )?)?)
            }
            "delete_context_task" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Missing id"))?;
                self.storage.delete_context_task(id)?;
                Ok(serde_json::to_value(self.context_tasks_overview()?)?)
            }
            "scan_context_tasks_now" => {
                let (created, completed_count) = self.scan_recent_context_for_tasks_now().await?;
                let tasks = self.context_tasks_overview()?;
                let meetings = self.storage.list_meetings()?;
                Ok(serde_json::json!({
                    "created": created,
                    "completed_count": completed_count,
                    "tasks": tasks,
                    "meetings": meetings
                }))
            }
            "purge_expired_context_tasks" => {
                let purged = self.storage.purge_expired_context_tasks()?;
                let tasks = self.context_tasks_overview()?;
                Ok(serde_json::json!({
                    "purged": purged,
                    "tasks": tasks
                }))
            }
            "refresh_meeting_prep_brief" => {
                let meeting_id = args
                    .get("meetingId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Missing meetingId"))?;
                let _ = self
                    .ai
                    .generate_meeting_prep_brief(&self.storage, meeting_id, true)
                    .await?;
                Ok(serde_json::to_value(
                    self.storage.get_meeting_detail(meeting_id)?,
                )?)
            }
            "upsert_custom_llm_endpoint" => {
                let raw_id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let name = args
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Name für den Endpunkt fehlt"))?
                    .to_string();
                let base_url_raw = args
                    .get("baseUrl")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Base-URL fehlt"))?;
                let api_format_raw = args
                    .get("apiFormat")
                    .and_then(|v| v.as_str())
                    .unwrap_or("openai_chat_completions");
                let api_format = normalize_custom_llm_api_format(api_format_raw).to_string();
                let _ = backtext_ai::providers::resolve_custom_endpoint_urls(
                    base_url_raw,
                    &api_format,
                )?;
                let base_url = backtext_ai::providers::validate_http_url(base_url_raw)?;
                let default_model = args
                    .get("defaultModel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let api_key = args
                    .get("apiKey")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let clear_api_key = args
                    .get("clearApiKey")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let ep_id = raw_id.map(str::to_string).unwrap_or_else(|| {
                    format!("ep_{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
                });
                let secret_key = backtext_storage::secrets::custom_llm_secret_key(&ep_id);
                if clear_api_key {
                    self.storage.secrets().delete_secret(&secret_key)?;
                } else if let Some(ref k) = api_key {
                    self.storage.secrets().set_secret(&secret_key, k)?;
                }

                let mut settings = self.storage.get_ai_settings()?;
                let new_ep = CustomLlmEndpoint {
                    id: ep_id.clone(),
                    name,
                    base_url,
                    api_format,
                    default_model,
                    api_key_set: self.storage.secrets().has_secret(&secret_key),
                };
                if let Some(pos) = settings
                    .custom_llm_endpoints
                    .iter()
                    .position(|e| e.id == ep_id)
                {
                    settings.custom_llm_endpoints[pos] = new_ep;
                } else {
                    settings.custom_llm_endpoints.push(new_ep);
                }
                self.storage.save_ai_settings(&settings)?;
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "delete_custom_llm_endpoint" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Missing id"))?;
                let secret_key = backtext_storage::secrets::custom_llm_secret_key(id);
                let _ = self.storage.secrets().delete_secret(&secret_key);

                let provider_tag = backtext_ai::providers::custom_provider_id(id);
                let mut settings = self.storage.get_ai_settings()?;
                settings.custom_llm_endpoints.retain(|e| e.id != id);
                if settings.llm_provider == provider_tag {
                    settings.llm_provider = "hybrid_auto".to_string();
                    settings.llm_model =
                        backtext_ai::providers::default_model_for_provider("anthropic").to_string();
                }
                if settings.chat_llm_provider == provider_tag {
                    settings.chat_llm_provider.clear();
                    settings.chat_llm_model.clear();
                }
                if settings.voice_typing_llm_provider == provider_tag {
                    settings.voice_typing_llm_provider.clear();
                    settings.voice_typing_llm_model.clear();
                }
                self.storage.save_ai_settings(&settings)?;
                Ok(serde_json::to_value(self.storage.get_ai_settings()?)?)
            }
            "get_context_task_screenshot" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Missing id"))?;
                let image_data_url = self.storage.get_context_task_screenshot(id)?;
                Ok(serde_json::json!({ "image_data_url": image_data_url }))
            }
            "cancel_ai_run" => {
                let scope = args.get("scope").and_then(|v| v.as_str()).unwrap_or("all");
                let target_id = args.get("targetId").and_then(|v| v.as_str());
                let cancelled = self.cancel_ai_run(scope, target_id);
                Ok(serde_json::json!({ "cancelled": cancelled }))
            }
            "get_company_logos_enabled" => Ok(serde_json::json!({
                "enabled": self.storage.get_company_logos_enabled()?
            })),
            "set_company_logos_enabled" => {
                let enabled = args
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| anyhow::anyhow!("enabled fehlt"))?;
                self.storage.set_company_logos_enabled(enabled)?;
                Ok(serde_json::json!({ "enabled": enabled }))
            }
            "get_company_favicons" => {
                let domains: Vec<String> = args
                    .get("domains")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let icons = self.get_company_favicons(domains).await;
                Ok(serde_json::json!({ "icons": icons }))
            }
            _ => anyhow::bail!("Unknown RPC command: {cmd}"),
        }
    }
}
