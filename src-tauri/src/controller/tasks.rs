//! Tasks the user creates or edits by hand.

use super::AppController;
use anyhow::{anyhow, bail, Result};
use backtext_context::compute_task_fingerprint;
use backtext_core::*;
use backtext_storage::ContextTaskEdit;
use chrono::{NaiveDate, Utc};

const MAX_TASK_CHARS: usize = 500;
const MAX_DUE_HINT_CHARS: usize = 120;

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn task_text(raw: &str) -> Result<String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > MAX_TASK_CHARS {
        bail!("Die Aufgabe braucht 1 bis {MAX_TASK_CHARS} Zeichen.");
    }
    Ok(text.to_string())
}

/// A picked date is stored as `YYYY-MM-DD`; anything else is rejected.
fn picked_date(raw: Option<&str>) -> Result<Option<String>> {
    let Some(date) = non_blank(raw) else {
        return Ok(None);
    };
    match NaiveDate::parse_from_str(&date, "%Y-%m-%d") {
        Ok(parsed) if parsed.format("%Y-%m-%d").to_string() == date => Ok(Some(date)),
        _ => bail!("Ungültiges Datum: {date}"),
    }
}

/// Edits also accept extracted hints such as "Nächster Sync". An unchanged hint comes back
/// as stored, so the length limit applies to changed hints only.
fn edited_due_hint(raw: Option<&str>, stored: Option<&str>) -> Result<Option<String>> {
    let hint = non_blank(raw);
    if hint.as_deref() == stored.map(str::trim) {
        return Ok(stored.map(str::to_string));
    }
    if hint
        .as_ref()
        .is_some_and(|h| h.chars().count() > MAX_DUE_HINT_CHARS)
    {
        bail!("Die Fälligkeit darf höchstens {MAX_DUE_HINT_CHARS} Zeichen haben.");
    }
    Ok(hint)
}

impl AppController {
    /// Default owner of a newly created task.
    fn owner_or_self(&self, owner: Option<&str>) -> Result<String> {
        if let Some(owner) = non_blank(owner) {
            return Ok(owner);
        }
        let profile = self.storage.get_user_profile()?;
        Ok(non_blank(Some(&profile.display_name)).unwrap_or_else(|| "Ich".to_string()))
    }

    pub fn create_manual_task(
        &self,
        task: &str,
        due_date: Option<&str>,
        owner: Option<&str>,
        project_tag: Option<&str>,
    ) -> Result<ContextTask> {
        let text = task_text(task)?;
        let now = Utc::now();
        let task = ContextTask {
            id: format!("ctx_task_{}", uuid::Uuid::new_v4().simple()),
            fingerprint_hash: compute_task_fingerprint("manual", "backtext", None, "", &text),
            task: text,
            owner: self.owner_or_self(owner)?,
            requester: None,
            due_hint: picked_date(due_date)?,
            project_tag: non_blank(project_tag),
            status: "accepted".to_string(),
            confidence: 1.0,
            direction: "self_commitment".to_string(),
            extraction_mode: "manual".to_string(),
            rationale: String::new(),
            evidence_quote: String::new(),
            source_kind: "manual".to_string(),
            source_app: "backtext".to_string(),
            source_window_title: String::new(),
            source_url: None,
            source_snapshot_id: None,
            source_episode_id: None,
            // The user must not be notified about their own entry.
            notified_at: Some(now),
            created_at: now,
            updated_at: now,
            expires_at: None,
            completed_at: None,
            completion_source: None,
            completion_evidence: None,
            completion_app: None,
            has_screenshot: false,
        };
        self.storage
            .upsert_context_task(&task, &embed_text_local_256(&task.task))?;
        self.events
            .publish(BacktextEvent::ContextTaskUpdated(Box::new(task.clone())));
        Ok(task)
    }

    pub fn edit_context_task(
        &self,
        id: &str,
        task: &str,
        due_hint: Option<&str>,
        owner: Option<&str>,
        project_tag: Option<&str>,
    ) -> Result<ContextTask> {
        let stored = self
            .storage
            .get_context_task(id)?
            .ok_or_else(|| anyhow!("Aufgabe nicht gefunden"))?;
        let edit = ContextTaskEdit {
            task: task_text(task)?,
            due_hint: edited_due_hint(due_hint, stored.due_hint.as_deref())?,
            owner: non_blank(owner).unwrap_or(stored.owner),
            project_tag: non_blank(project_tag),
        };
        let updated = self
            .storage
            .edit_context_task(id, &edit)?
            .ok_or_else(|| anyhow!("Aufgabe nicht gefunden"))?;
        self.events
            .publish(BacktextEvent::ContextTaskUpdated(Box::new(updated.clone())));
        Ok(updated)
    }

    pub fn edit_action_item(
        &self,
        meeting_id: &str,
        action_id: &str,
        task: &str,
        due_hint: Option<&str>,
        owner: Option<&str>,
    ) -> Result<MeetingDetail> {
        let text = task_text(task)?;
        let mut detail = self
            .storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow!("Meeting nicht gefunden"))?;
        let item = detail
            .meeting
            .action_items
            .iter_mut()
            .find(|a| a.id == action_id)
            .ok_or_else(|| anyhow!("Aufgabe nicht gefunden"))?;
        item.due_hint = edited_due_hint(due_hint, item.due_hint.as_deref())?;
        item.task = text;
        if let Some(owner) = non_blank(owner) {
            item.owner = owner;
        }
        let updated = item.clone();
        self.update_existing_meeting(&detail.meeting)?;
        self.events
            .publish(BacktextEvent::MeetingActionItemUpdated {
                meeting_id: meeting_id.to_string(),
                action_item: updated,
            });
        Ok(detail)
    }
}
