//! Smart Context capture (privacy-gated) and post-paste Auto-Add Words for Voice Typing.

use super::AppController;
use anyhow::Result;
use backtext_ai::DictationSmartContext;
use backtext_context::{
    check_privacy_gate_with_shield, preview_filter_on_sample_with_shield, RawContextCandidate,
};
use backtext_core::*;
use backtext_platform::FocusedFieldSnapshot;
use chrono::Utc;
use std::time::Duration;

#[cfg(not(test))]
const AUTO_ADD_BASELINE_DELAY: Duration = Duration::from_millis(1_500);
#[cfg(not(test))]
const AUTO_ADD_POLL_INTERVAL: Duration = Duration::from_millis(2_000);
#[cfg(test)]
const AUTO_ADD_BASELINE_DELAY: Duration = Duration::from_millis(25);
#[cfg(test)]
const AUTO_ADD_POLL_INTERVAL: Duration = Duration::from_millis(25);

const AUTO_ADD_MAX_POLLS: usize = 6;
const AUTO_ADD_MAX_WORDS: usize = 80;
const AUTO_ADD_ANCHOR_CHARS: usize = 64;

/// Returns up to [`AUTO_ADD_ANCHOR_CHARS`] characters directly before and after the pasted span.
///
/// The occurrence ending at the caret wins (that is where the paste just happened); without a
/// usable caret the last occurrence is used.
fn locate_paste_anchors(field: &FocusedFieldSnapshot, pasted: &str) -> Option<(String, String)> {
    if pasted.is_empty() {
        return None;
    }
    let caret_byte = field.cursor_offset.and_then(|utf16_offset| {
        let mut units = 0usize;
        for (byte, ch) in field.text.char_indices() {
            if units == utf16_offset {
                return Some(byte);
            }
            units += ch.len_utf16();
        }
        (units == utf16_offset).then_some(field.text.len())
    });
    let start = caret_byte
        .filter(|&caret| field.text[..caret].ends_with(pasted))
        .map(|caret| caret - pasted.len())
        .or_else(|| field.text.rfind(pasted))?;
    let before = &field.text[..start];
    let after = &field.text[start + pasted.len()..];
    let skip = before.chars().count().saturating_sub(AUTO_ADD_ANCHOR_CHARS);
    Some((
        before.chars().skip(skip).collect(),
        after.chars().take(AUTO_ADD_ANCHOR_CHARS).collect(),
    ))
}

impl AppController {
    /// Stops a running post-paste Auto-Add watcher (new dictation or explicit cancel).
    pub(super) fn abort_auto_learn_watcher(&self) {
        if let Some(handle) = self.active_auto_learn_handle.lock().take() {
            handle.abort();
        }
    }

    /// Reads the focused field around the caret and applies the fail-closed privacy rules:
    /// password fields yield only `is_secure_field`, blocked or private windows only the
    /// bundle-derived app category, and allowed windows secret-scrubbed text.
    ///
    /// Password fields are detected even when Smart Context is disabled.
    pub(super) async fn collect_dictation_smart_context(
        &self,
        target_pid: Option<i32>,
        smart_context_enabled: bool,
    ) -> Option<DictationSmartContext> {
        let obs = self
            .sensors
            .observe_dictation_context(target_pid)
            .await
            .ok()
            .flatten()?;
        let mut ctx = DictationSmartContext {
            app_bundle_id: obs.app_bundle_id.clone(),
            app_name: obs.app_name.clone(),
            window_title: String::new(),
            browser_url: None,
            app_category: classify_dictation_app(&obs.app_bundle_id, &obs.app_name, None),
            is_single_line: false,
            is_secure_field: obs.is_secure_field,
            privacy_text_blocked: true,
            text_before_cursor: String::new(),
            text_after_cursor: String::new(),
            selected_text: String::new(),
            surrounding_snippet: String::new(),
        };
        if obs.is_secure_field {
            return Some(ctx);
        }
        // The user switched apps before the probe ran: this field is not the paste target.
        if !smart_context_enabled || target_pid.is_some_and(|pid| obs.pid > 0 && obs.pid != pid) {
            return None;
        }

        let (Ok(rules), Ok(shield)) = (
            self.storage.list_privacy_rules(),
            self.storage.get_privacy_shield_settings(),
        ) else {
            return Some(ctx);
        };
        let candidate = RawContextCandidate {
            app_bundle_id: obs.app_bundle_id.clone(),
            app_name: obs.app_name.clone(),
            window_title: obs.window_title.clone(),
            browser_url: obs.browser_url.clone(),
            dwell_ms: 15_000,
            dhash_u64: 0,
            visible_text: String::new(),
            extraction_method: ExtractionMethod::Accessibility,
            is_private_browsing: obs.is_private_browsing,
            is_secure_field_focused: false,
        };
        if obs.is_private_browsing
            || check_privacy_gate_with_shield(&candidate, &rules, &shield).is_some()
        {
            return Some(ctx);
        }

        let profile = self.storage.get_user_profile().unwrap_or_default();
        let vocab = self.storage.list_vocabulary().unwrap_or_default();
        let mut blocked = false;
        let mut scrub = |raw: &str| {
            if raw.is_empty() {
                return String::new();
            }
            let preview = preview_filter_on_sample_with_shield(
                &obs.app_name,
                &obs.window_title,
                obs.browser_url.as_deref(),
                raw,
                &rules,
                &shield,
                &profile,
                &vocab,
            );
            blocked |= preview.blocked;
            preview.scrubbed_text
        };
        let window_title = scrub(&obs.window_title);
        let text_before_cursor = scrub(&obs.text_before_cursor);
        let text_after_cursor = scrub(&obs.text_after_cursor);
        let selected_text = scrub(&obs.selected_text);
        let surrounding_snippet = scrub(&obs.surrounding_snippet);
        if blocked {
            return Some(ctx);
        }

        ctx.app_category = classify_dictation_app(
            &obs.app_bundle_id,
            &obs.app_name,
            obs.browser_url.as_deref(),
        );
        ctx.privacy_text_blocked = false;
        ctx.is_single_line = obs.is_single_line;
        ctx.browser_url = obs.browser_url;
        ctx.window_title = window_title;
        ctx.text_before_cursor = text_before_cursor;
        ctx.text_after_cursor = text_after_cursor;
        ctx.selected_text = selected_text;
        ctx.surrounding_snippet = surrounding_snippet;
        Some(ctx)
    }

    /// Returns `true` only when the focused field may be read for Auto-Add Words. Runs on every
    /// probe and independently of the Smart Context setting.
    fn auto_add_field_allowed(&self, field: &FocusedFieldSnapshot, expected_pid: i32) -> bool {
        if !field.ok
            || field.focus_changed
            || field.is_secure_field
            || field.is_private_browsing
            || field.pid != expected_pid
        {
            return false;
        }
        let (Ok(rules), Ok(shield)) = (
            self.storage.list_privacy_rules(),
            self.storage.get_privacy_shield_settings(),
        ) else {
            return false;
        };
        let candidate = RawContextCandidate {
            app_bundle_id: field.app_bundle_id.clone(),
            app_name: field.app_name.clone(),
            window_title: field.window_title.clone(),
            browser_url: field.browser_url.clone(),
            dwell_ms: 15_000,
            dhash_u64: 0,
            visible_text: String::new(),
            extraction_method: ExtractionMethod::Accessibility,
            is_private_browsing: field.is_private_browsing,
            is_secure_field_focused: field.is_secure_field,
        };
        check_privacy_gate_with_shield(&candidate, &rules, &shield).is_none()
    }

    /// Watches the target field for ~12 s after a paste and learns one stable spelling correction.
    pub(super) fn spawn_auto_learn_watcher(&self, target_pid: i32, pasted_text: &str) {
        let pasted = pasted_text.trim().to_string();
        let words = pasted.split_whitespace().count();
        if !(1..=AUTO_ADD_MAX_WORDS).contains(&words) || self.is_dictation_active_or_starting() {
            return;
        }
        self.abort_auto_learn_watcher();
        let ctrl = self.clone();
        let handle = tokio::spawn(async move {
            ctrl.run_auto_learn_watcher(target_pid, &pasted).await;
        });
        *self.active_auto_learn_handle.lock() = Some(handle);
    }

    async fn read_auto_add_field(&self, target_pid: i32) -> Option<FocusedFieldSnapshot> {
        if self.is_dictation_active_or_starting() {
            return None;
        }
        let field = self
            .sensors
            .read_focused_field_text(target_pid)
            .await
            .ok()
            .flatten()?;
        self.auto_add_field_allowed(&field, target_pid)
            .then_some(field)
    }

    async fn run_auto_learn_watcher(&self, target_pid: i32, pasted: &str) {
        tokio::time::sleep(AUTO_ADD_BASELINE_DELAY).await;
        let Some(baseline) = self.read_auto_add_field(target_pid).await else {
            return;
        };
        let Some((prefix, suffix)) = locate_paste_anchors(&baseline, pasted) else {
            return;
        };
        drop(baseline);

        let mut previous: Option<AutoAddCandidate> = None;
        for _ in 0..AUTO_ADD_MAX_POLLS {
            tokio::time::sleep(AUTO_ADD_POLL_INTERVAL).await;
            let Some(field) = self.read_auto_add_field(target_pid).await else {
                return;
            };
            let existing: Vec<String> = self
                .storage
                .list_vocabulary()
                .unwrap_or_default()
                .into_iter()
                .map(|v| v.term)
                .collect();
            let suppressed: Vec<String> =
                self.recently_undone_terms.lock().iter().cloned().collect();
            let detected = detect_auto_add_spelling_correction(
                pasted,
                &prefix,
                &suffix,
                &field.text,
                &existing,
                &suppressed,
            );
            // Two identical detections in a row, so half-typed words are never learned.
            if let Some(candidate) = detected.as_ref().filter(|c| previous.as_ref() == Some(*c)) {
                if let Err(err) = self.persist_auto_added_word(candidate) {
                    tracing::debug!("Auto-Add Words skipped: {err}");
                }
                return;
            }
            previous = detected;
        }
    }

    fn persist_auto_added_word(&self, candidate: &AutoAddCandidate) -> Result<()> {
        let term = validate_vocabulary_term(&candidate.new_term).map_err(anyhow::Error::msg)?;
        // Never map one dictionary term onto another as a misspelling.
        let misspelling = if candidate.store_misspelling
            && self
                .storage
                .find_vocabulary_by_term_ci(&candidate.old_term)?
                .is_none()
        {
            normalize_misspellings(&term, std::slice::from_ref(&candidate.old_term))
        } else {
            Vec::new()
        };

        let existing = self.storage.find_vocabulary_by_term_ci(&term)?;
        let added_misspelling_only = match &existing {
            Some(entry) => {
                let novel = misspelling.first().filter(|m| {
                    !entry
                        .misspellings
                        .iter()
                        .any(|e| e.to_lowercase() == m.to_lowercase())
                });
                match novel {
                    Some(m) => Some(m.clone()),
                    None => return Ok(()),
                }
            }
            None => None,
        };
        self.storage.upsert_vocabulary(&VocabularyEntry {
            id: format!("voc_{}", uuid::Uuid::new_v4().simple()),
            term: term.clone(),
            phonetic_hint: None,
            category: "Fachbegriff".into(),
            project_tag: None,
            misspellings: misspelling,
            source: "auto_dictation".into(),
            use_count: 0,
            last_used_at: None,
            created_at: Utc::now(),
        })?;
        let Some(saved) = self.storage.find_vocabulary_by_term_ci(&term)? else {
            return Ok(());
        };
        self.sync_ocr_custom_words();
        self.events.publish(BacktextEvent::DictationWordAutoAdded {
            entry_id: saved.id,
            term: saved.term,
            replaced_from: Some(candidate.old_term.clone()),
            added_misspelling_only,
        });
        Ok(())
    }

    /// Reverts one Auto-Add: removes the auto-created entry, or only the attached misspelling when
    /// the term already existed. The term is not learned again during this app session.
    pub fn undo_auto_added_vocabulary(
        &self,
        entry_id: &str,
        term: Option<&str>,
        added_misspelling_only: Option<&str>,
    ) -> Result<Vec<VocabularyEntry>> {
        let entry = self.storage.get_vocabulary_by_id(entry_id)?;
        if let Some(name) = entry
            .as_ref()
            .map(|e| e.term.as_str())
            .or(term)
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            self.recently_undone_terms
                .lock()
                .insert(name.to_lowercase());
        }
        if let Some(entry) = entry {
            match added_misspelling_only
                .map(str::trim)
                .filter(|m| !m.is_empty())
            {
                Some(misspelling) => {
                    self.storage
                        .remove_vocabulary_misspelling(&entry.id, misspelling)?;
                }
                None if entry.source == "auto_dictation" => {
                    self.storage.delete_vocabulary(&entry.id)?;
                }
                None => {}
            }
            self.sync_ocr_custom_words();
        }
        self.storage.list_vocabulary()
    }
}
