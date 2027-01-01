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

/// Scales the watcher timing so tests run in milliseconds.
const fn watcher_delay(millis: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { 20 } else { millis })
}
const AUTO_ADD_BASELINE_DELAY: Duration = watcher_delay(600);
const AUTO_ADD_POLL_INTERVAL: Duration = watcher_delay(1_500);
/// A detected correction only has to stay unchanged this long, so feedback feels immediate.
const AUTO_ADD_CONFIRM_DELAY: Duration = watcher_delay(900);

const AUTO_ADD_BASELINE_ATTEMPTS: usize = 5;
const AUTO_ADD_MAX_POLLS: usize = 20;
const AUTO_ADD_MAX_WORDS: usize = 80;
const AUTO_ADD_ANCHOR_CHARS: usize = 64;

enum AutoAddFieldRead {
    Field(Box<FocusedFieldSnapshot>),
    /// Temporarily not readable, e.g. the user looked at another app.
    Unavailable,
    /// Password field, private window or Privacy Shield rule: never look again.
    Blocked,
    /// A new dictation took over.
    Superseded,
}

/// Undoes what editors change while inserting text (non-breaking spaces, typographic quotes,
/// line separators). Every character maps to exactly one UTF-16 unit, so caret offsets stay valid.
fn normalize_editor_text(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{200b}' | '\u{feff}' => ' ',
            '\r' | '\u{2028}' | '\u{2029}' => '\n',
            '\u{2018}' | '\u{2019}' | '\u{201a}' => '\'',
            '\u{201c}' | '\u{201d}' | '\u{201e}' => '"',
            other => other,
        })
        .collect()
}

/// Matches `pasted` at the start of `text`, treating all whitespace runs as equal, and returns
/// the matched length in bytes.
fn match_ignoring_whitespace(text: &str, pasted: &str) -> Option<usize> {
    let mut rest = text;
    for (idx, word) in pasted.split_whitespace().enumerate() {
        if idx > 0 {
            let trimmed = rest.trim_start();
            if trimmed.len() == rest.len() {
                return None;
            }
            rest = trimmed;
        }
        rest = rest.strip_prefix(word)?;
    }
    Some(text.len() - rest.len())
}

/// Returns up to [`AUTO_ADD_ANCHOR_CHARS`] characters directly before and after the pasted span.
///
/// The occurrence ending at the caret wins (that is where the paste just happened); without a
/// usable caret the last occurrence is used.
fn locate_paste_anchors(
    text: &str,
    cursor_offset: Option<usize>,
    pasted: &str,
) -> Option<(String, String)> {
    let first = pasted.split_whitespace().next()?;
    let caret_byte = cursor_offset.and_then(|utf16_offset| {
        let mut units = 0usize;
        for (byte, ch) in text.char_indices() {
            if units == utf16_offset {
                return Some(byte);
            }
            units += ch.len_utf16();
        }
        (units == utf16_offset).then_some(text.len())
    });
    let mut best = None;
    for (start, _) in text.match_indices(first) {
        let Some(len) = match_ignoring_whitespace(&text[start..], pasted) else {
            continue;
        };
        let end = start + len;
        best = Some((start, end));
        if caret_byte.is_some_and(|c| c >= end && text[end..c].trim().is_empty()) {
            break;
        }
    }
    let (start, end) = best?;
    let before = &text[..start];
    let skip = before.chars().count().saturating_sub(AUTO_ADD_ANCHOR_CHARS);
    Some((
        before.chars().skip(skip).collect(),
        text[end..].chars().take(AUTO_ADD_ANCHOR_CHARS).collect(),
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

    /// Watches the target field for ~30 s after a paste, learns stable spelling corrections and
    /// notes the result in the dictation history.
    pub(super) fn spawn_auto_learn_watcher(
        &self,
        target_pid: i32,
        entry_id: &str,
        pasted_text: &str,
    ) {
        let pasted = normalize_editor_text(pasted_text.trim());
        let words = pasted.split_whitespace().count();
        if !(1..=AUTO_ADD_MAX_WORDS).contains(&words) || self.is_dictation_active_or_starting() {
            return;
        }
        self.abort_auto_learn_watcher();
        let ctrl = self.clone();
        let entry_id = entry_id.to_string();
        let handle = tokio::spawn(async move {
            let Some(status) = ctrl.run_auto_learn_watcher(target_pid, pasted).await else {
                return;
            };
            tracing::info!("Auto-Add Words finished: {status:?}");
            if let Err(err) = ctrl
                .storage
                .set_dictation_auto_learn_status(&entry_id, status)
            {
                tracing::debug!("Auto-Add status not stored: {err}");
            }
        });
        *self.active_auto_learn_handle.lock() = Some(handle);
    }

    async fn read_auto_add_field(&self, target_pid: i32) -> AutoAddFieldRead {
        if self.is_dictation_active_or_starting() {
            return AutoAddFieldRead::Superseded;
        }
        let Ok(Some(field)) = self.sensors.read_focused_field_text(target_pid).await else {
            return AutoAddFieldRead::Unavailable;
        };
        if field.is_secure_field || field.is_private_browsing {
            return AutoAddFieldRead::Blocked;
        }
        if !field.ok || field.focus_changed || field.pid != target_pid {
            return AutoAddFieldRead::Unavailable;
        }
        if !self.auto_add_field_allowed(&field, target_pid) {
            return AutoAddFieldRead::Blocked;
        }
        AutoAddFieldRead::Field(Box::new(field))
    }

    /// Returns `None` when a new dictation took over.
    async fn run_auto_learn_watcher(
        &self,
        target_pid: i32,
        mut pasted: String,
    ) -> Option<DictationAutoLearnStatus> {
        let mut anchors = None;
        let mut field_seen = false;
        for _ in 0..AUTO_ADD_BASELINE_ATTEMPTS {
            tokio::time::sleep(AUTO_ADD_BASELINE_DELAY).await;
            match self.read_auto_add_field(target_pid).await {
                AutoAddFieldRead::Field(field) => {
                    field_seen = true;
                    let text = normalize_editor_text(&field.text);
                    anchors = locate_paste_anchors(&text, field.cursor_offset, &pasted);
                    if anchors.is_some() {
                        break;
                    }
                }
                AutoAddFieldRead::Unavailable => {}
                AutoAddFieldRead::Blocked => return Some(DictationAutoLearnStatus::Blocked),
                AutoAddFieldRead::Superseded => return None,
            }
        }
        let Some((prefix, suffix)) = anchors else {
            return Some(if field_seen {
                DictationAutoLearnStatus::TextNotFound
            } else {
                DictationAutoLearnStatus::FieldUnreadable
            });
        };

        let mut status = DictationAutoLearnStatus::NoCorrection;
        let mut previous: Option<AutoAddCandidate> = None;
        for _ in 0..AUTO_ADD_MAX_POLLS {
            tokio::time::sleep(if previous.is_some() {
                AUTO_ADD_CONFIRM_DELAY
            } else {
                AUTO_ADD_POLL_INTERVAL
            })
            .await;
            let field = match self.read_auto_add_field(target_pid).await {
                AutoAddFieldRead::Field(field) => field,
                AutoAddFieldRead::Unavailable => continue,
                AutoAddFieldRead::Blocked => break,
                AutoAddFieldRead::Superseded => return None,
            };
            let text = normalize_editor_text(&field.text);
            // An emptied field means the message was sent, so the last correction was final.
            let sent = text.trim().is_empty();
            let detected = if sent {
                previous.clone()
            } else {
                self.detect_auto_add(&pasted, &prefix, &suffix, &text)
            };
            // Otherwise two identical detections in a row, so half-typed words are never learned.
            let Some(candidate) = detected
                .as_ref()
                .filter(|c| previous.as_ref() == Some(*c))
                .cloned()
            else {
                if sent {
                    break;
                }
                previous = detected;
                continue;
            };
            match self.persist_auto_added_word(&candidate, field.anchor) {
                Ok(true) => status = DictationAutoLearnStatus::Learned,
                Ok(false) => {}
                Err(err) => tracing::debug!("Auto-Add Words skipped: {err}"),
            }
            // Keep watching for a second correction, now relative to the corrected text.
            if sent || pasted.matches(&candidate.old_term).count() != 1 {
                break;
            }
            pasted = pasted.replacen(&candidate.old_term, &candidate.new_term, 1);
            previous = None;
        }
        Some(status)
    }

    fn detect_auto_add(
        &self,
        pasted: &str,
        prefix: &str,
        suffix: &str,
        text: &str,
    ) -> Option<AutoAddCandidate> {
        let existing: Vec<String> = self
            .storage
            .list_vocabulary()
            .unwrap_or_default()
            .into_iter()
            .map(|v| v.term)
            .collect();
        let suppressed: Vec<String> = self.recently_undone_terms.lock().iter().cloned().collect();
        detect_auto_add_spelling_correction(pasted, prefix, suffix, text, &existing, &suppressed)
    }

    /// Returns `true` when something new was learned.
    fn persist_auto_added_word(
        &self,
        candidate: &AutoAddCandidate,
        anchor: Option<ScreenRect>,
    ) -> Result<bool> {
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
                    None => return Ok(false),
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
            return Ok(false);
        };
        self.sync_ocr_custom_words();
        self.events.publish(BacktextEvent::DictationWordAutoAdded {
            entry_id: saved.id,
            term: saved.term,
            replaced_from: Some(candidate.old_term.clone()),
            added_misspelling_only,
            anchor,
        });
        Ok(true)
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
