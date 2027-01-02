//! Voice editing: with selected text, the context shortcut applies the spoken words to it.
//!
//! Nothing is pasted unless the selection was read completely, passed the Privacy Shield, was
//! changed by the language model and is still exactly the same right before the paste.

use super::AppController;
use anyhow::Result;
use backtext_context::{
    check_privacy_gate_with_shield, preview_filter_on_sample_with_shield, RawContextCandidate,
};
use backtext_core::*;
use backtext_platform::SelectionSnapshot;
use chrono::Utc;

pub const VOICE_EDIT_WORKING_STATUS: &str = "Bearbeite Auswahl…";
/// Ends every status that explains why the selection was left alone.
pub const VOICE_EDIT_UNCHANGED_SUFFIX: &str = "nichts geändert";
const VOICE_EDIT_DONE_STATUS: &str = "Auswahl geändert";

/// Decided once when the context dictation starts.
#[derive(Debug, PartialEq)]
pub(crate) enum VoiceEditCheck {
    /// No selection, or one that must not be read: the dictation behaves as without this feature.
    NoEdit,
    Edit(SelectionSnapshot),
    /// There is a selection, but it cannot be edited safely. The dictation must not replace it.
    Refused(VoiceEditFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VoiceEditFailure {
    TooLong,
    Sensitive,
    NoAnswer,
    SelectionChanged,
    AppChanged,
    PasteFailed,
}

impl VoiceEditFailure {
    /// The reasons are mirrored in `src/lib/voiceEditStatus.ts`.
    fn status(self) -> String {
        let reason = match self {
            Self::TooLong => "Auswahl zu lang",
            Self::Sensitive => "Vertrauliche Daten erkannt",
            Self::NoAnswer => "Keine KI-Antwort",
            Self::SelectionChanged => "Auswahl nicht mehr aktiv",
            Self::AppChanged => "Andere App aktiv",
            Self::PasteFailed => "Bedienungshilfen prüfen",
        };
        format!("{reason} · {VOICE_EDIT_UNCHANGED_SUFFIX}")
    }
}

/// What the finished recording contributes to the edit.
pub(super) struct VoiceEditDictation {
    pub(super) instruction: String,
    pub(super) target_app: String,
    pub(super) duration_ms: u64,
    pub(super) context: Option<DictationContextInfo>,
}

impl AppController {
    /// Reads the selection of `target_pid` and decides what the context dictation does with it.
    pub(super) async fn check_voice_edit_selection(&self, target_pid: i32) -> VoiceEditCheck {
        let Ok(Some(selection)) = self.sensors.read_selection(target_pid).await else {
            return VoiceEditCheck::NoEdit;
        };
        if selection.pid != target_pid || selection.selected_text.trim().is_empty() {
            return VoiceEditCheck::NoEdit;
        }
        let Some(redacted) = self.voice_edit_redactions(&selection) else {
            return VoiceEditCheck::NoEdit;
        };
        if selection.truncated {
            VoiceEditCheck::Refused(VoiceEditFailure::TooLong)
        } else if redacted {
            VoiceEditCheck::Refused(VoiceEditFailure::Sensitive)
        } else {
            VoiceEditCheck::Edit(selection)
        }
    }

    /// `None` when the selection must not be used at all (protected, blocked or unknown state),
    /// otherwise whether the scrubber would replace something in it.
    fn voice_edit_redactions(&self, selection: &SelectionSnapshot) -> Option<bool> {
        if selection.is_secure_field
            || selection.is_private_browsing
            || selection.is_unidentified_website()
        {
            return None;
        }
        let rules = self.storage.list_privacy_rules().ok()?;
        let shield = self.storage.get_privacy_shield_settings().ok()?;
        let candidate = RawContextCandidate {
            app_bundle_id: selection.app_bundle_id.clone(),
            app_name: selection.app_name.clone(),
            window_title: selection.window_title.clone(),
            browser_url: selection.browser_url.clone(),
            dwell_ms: 15_000,
            dhash_u64: 0,
            visible_text: String::new(),
            extraction_method: ExtractionMethod::Accessibility,
            is_private_browsing: selection.is_private_browsing,
            is_secure_field_focused: selection.is_secure_field,
        };
        if check_privacy_gate_with_shield(&candidate, &rules, &shield).is_some() {
            return None;
        }
        let preview = preview_filter_on_sample_with_shield(
            &selection.app_name,
            &selection.window_title,
            selection.browser_url.as_deref(),
            &selection.selected_text,
            &rules,
            &shield,
            &self.storage.get_user_profile().ok()?,
            &[],
        );
        (!preview.blocked).then_some(
            preview.redacted_secrets_count > 0 || preview.scrubbed_text != selection.selected_text,
        )
    }

    async fn replace_selection(
        &self,
        selection: &SelectionSnapshot,
        instruction: &str,
    ) -> std::result::Result<(), VoiceEditFailure> {
        let replacement = self
            .ai
            .edit_selection_by_voice(&self.storage, &selection.selected_text, instruction)
            .await
            .map_err(|_| {
                // Provider errors can quote the request, so the details stay out of the log.
                tracing::warn!("Voice edit: the language model gave no usable answer");
                VoiceEditFailure::NoAnswer
            })?;

        if self
            .sensors
            .restore_app_focus(selection.pid)
            .await
            .unwrap_or(false)
        {
            tokio::time::sleep(std::time::Duration::from_millis(85)).await;
        }
        // Must stay the last step before the paste: the user may have clicked elsewhere meanwhile.
        let Ok(Some(current)) = self.sensors.read_selection(selection.pid).await else {
            return Err(VoiceEditFailure::SelectionChanged);
        };
        if current.pid != selection.pid {
            return Err(VoiceEditFailure::AppChanged);
        }
        if current.truncated
            || current.selected_text != selection.selected_text
            || self.voice_edit_redactions(&current) != Some(false)
        {
            return Err(VoiceEditFailure::SelectionChanged);
        }
        match self.sensors.paste_text_at_cursor(&replacement).await {
            Ok(true) => Ok(()),
            _ => Err(VoiceEditFailure::PasteFailed),
        }
    }

    /// Applies the instruction and stores only the instruction in the history. Neither the
    /// selection nor the result appears in the entry, in events or in logs.
    pub(super) async fn finish_voice_edit(
        &self,
        selection: std::result::Result<SelectionSnapshot, VoiceEditFailure>,
        dictation: VoiceEditDictation,
    ) -> Result<DictationEntry> {
        let instruction = dictation.instruction.trim().to_string();
        let outcome = match selection {
            Err(failure) => Some(Err(failure)),
            Ok(_) if instruction.is_empty() => None,
            Ok(selection) => Some(self.replace_selection(&selection, &instruction).await),
        };
        let status = match outcome {
            None => "Keine Sprache erkannt".to_string(),
            Some(Ok(())) => VOICE_EDIT_DONE_STATUS.to_string(),
            Some(Err(failure)) => failure.status(),
        };

        let entry = DictationEntry {
            id: format!("dict_{}", uuid::Uuid::new_v4().simple()),
            raw_text: dictation.instruction,
            cleaned_text: instruction,
            target_app: dictation.target_app.clone(),
            duration_ms: dictation.duration_ms,
            pasted: outcome == Some(Ok(())),
            created_at: Utc::now(),
            context: Some(DictationContextInfo {
                edited_selection: true,
                ..dictation.context.unwrap_or_default()
            }),
        };
        let stored = if entry.cleaned_text.is_empty() {
            Ok(())
        } else {
            self.storage.insert_dictation_entry(&entry)
        };
        // Publish first: a storage error must not leave the HUD in its working state.
        self.publish_voice_edit_status(status, &dictation.target_app);
        stored?;
        Ok(entry)
    }

    pub(super) fn publish_voice_edit_status(&self, status: String, target_app: &str) {
        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode: "system".into(),
            status,
            text: None,
            target_app: Some(target_app.to_string()),
            // No screenshot is taken for an edit.
            with_screen_context: false,
        });
    }
}
