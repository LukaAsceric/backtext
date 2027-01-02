//! Voice editing: with selected text, the context shortcut applies the spoken words to it.
//!
//! Nothing is pasted unless the selection was read completely, passed the Privacy Shield, got a
//! complete answer from the language model and is still exactly the same right before the paste.
//! Focus is only moved away from backtext itself, never from another app.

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

/// Changes when the user cancels or starts another dictation. An edit subscribes when its
/// recording stops and must not paste after a change.
pub(super) type VoiceEditGeneration = tokio::sync::watch::Sender<u64>;
type Cancelled = tokio::sync::watch::Receiver<u64>;

/// `true` also when the controller is gone.
fn is_cancelled(cancelled: &Cancelled) -> bool {
    cancelled.has_changed().unwrap_or(true)
}

/// Decided once when the context dictation starts.
#[derive(Debug, PartialEq)]
pub(crate) enum VoiceEditCheck {
    /// No selection, one that must not be read or one in a terminal: the dictation behaves as without this feature.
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
    /// A browser without a readable address cannot be checked against the website rules.
    UnknownWebsite,
    /// The privacy settings or the active app could not be determined.
    CheckFailed,
    /// By `Esc` or a new dictation.
    Cancelled,
}

impl VoiceEditFailure {
    /// The reasons are mirrored in `src/lib/voiceEditStatus.ts`.
    fn status(self) -> String {
        let reason = match self {
            Self::Cancelled => return "Abgebrochen".into(),
            Self::TooLong => "Auswahl zu lang",
            Self::Sensitive => "Vertrauliche Daten erkannt",
            Self::NoAnswer => "Keine KI-Antwort",
            Self::SelectionChanged => "Auswahl nicht mehr aktiv",
            Self::AppChanged => "Andere App aktiv",
            Self::PasteFailed => "Bedienungshilfen prüfen",
            Self::UnknownWebsite => "Webseite nicht erkannt",
            Self::CheckFailed => "Prüfung fehlgeschlagen",
        };
        format!("{reason} · {VOICE_EDIT_UNCHANGED_SUFFIX}")
    }
}

/// What the Privacy Shield says about a selection that could be read.
#[derive(Debug, PartialEq)]
pub(super) enum SelectionState {
    Clean,
    /// The scrubber would replace something in it.
    Sensitive,
    /// Password field, private window or blocked by a rule: treated as if nothing was selected.
    Protected,
    /// Nobody can tell whether it is protected.
    Uncertain(VoiceEditFailure),
}

type PrivacySettings = (Vec<PrivacyRule>, PrivacyShieldSettings, UserProfile);

pub(super) fn selection_state(
    selection: &SelectionSnapshot,
    settings: Result<PrivacySettings>,
) -> SelectionState {
    if selection.is_secure_field || selection.is_private_browsing {
        return SelectionState::Protected;
    }
    let Ok((rules, shield, profile)) = settings else {
        return SelectionState::Uncertain(VoiceEditFailure::CheckFailed);
    };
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
        return SelectionState::Protected;
    }
    if selection.is_unidentified_website() {
        return SelectionState::Uncertain(VoiceEditFailure::UnknownWebsite);
    }
    let preview = preview_filter_on_sample_with_shield(
        &selection.app_name,
        &selection.window_title,
        selection.browser_url.as_deref(),
        &selection.selected_text,
        &rules,
        &shield,
        &profile,
        &[],
    );
    if preview.blocked {
        SelectionState::Protected
    } else if preview.redacted_secrets_count > 0 || preview.scrubbed_text != selection.selected_text
    {
        SelectionState::Sensitive
    } else {
        SelectionState::Clean
    }
}

/// What the finished recording contributes to the edit.
pub(super) struct VoiceEditDictation {
    pub(super) instruction: String,
    pub(super) target_app: String,
    pub(super) duration_ms: u64,
    pub(super) context: Option<DictationContextInfo>,
    pub(super) cancelled: Cancelled,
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
        // Selected terminal output is no input: the result would end up at the shell prompt.
        if is_terminal_app(&selection.app_bundle_id, &selection.app_name) {
            return VoiceEditCheck::NoEdit;
        }
        match selection_state(&selection, self.privacy_settings()) {
            SelectionState::Protected => VoiceEditCheck::NoEdit,
            SelectionState::Uncertain(failure) => VoiceEditCheck::Refused(failure),
            _ if selection.truncated => VoiceEditCheck::Refused(VoiceEditFailure::TooLong),
            SelectionState::Sensitive => VoiceEditCheck::Refused(VoiceEditFailure::Sensitive),
            SelectionState::Clean => VoiceEditCheck::Edit(selection),
        }
    }

    fn privacy_settings(&self) -> Result<PrivacySettings> {
        Ok((
            self.storage.list_privacy_rules()?,
            self.storage.get_privacy_shield_settings()?,
            self.storage.get_user_profile()?,
        ))
    }

    /// Cancels an edit whose recording already ended. Returns whether there was one.
    pub(super) fn cancel_voice_edit(&self) -> bool {
        self.voice_edit_generation.send_modify(|n| *n += 1);
        self.voice_edit_generation.receiver_count() > 0
    }

    /// Asks the model and makes sure that its answer would replace exactly `selection`.
    async fn prepare_replacement(
        &self,
        selection: &SelectionSnapshot,
        instruction: &str,
    ) -> std::result::Result<String, VoiceEditFailure> {
        let replacement = self
            .ai
            .edit_selection_by_voice(&self.storage, &selection.selected_text, instruction)
            .await
            .map_err(|_| {
                // Provider errors can quote the request, so the details stay out of the log.
                tracing::warn!("Voice edit: the language model gave no usable answer");
                VoiceEditFailure::NoAnswer
            })?;

        // The user may work in another app by now. Only backtext itself gives the focus back.
        if self.sensors.frontmost_app_pid().await == Some(std::process::id() as i32) {
            let _ = self.sensors.restore_app_focus(selection.pid).await;
            tokio::time::sleep(std::time::Duration::from_millis(85)).await;
        }
        self.require_frontmost(selection.pid).await?;
        let Ok(Some(current)) = self.sensors.read_selection(selection.pid).await else {
            self.require_frontmost(selection.pid).await?;
            return Err(VoiceEditFailure::SelectionChanged);
        };
        if current.pid != selection.pid {
            return Err(VoiceEditFailure::AppChanged);
        }
        if current.truncated
            || current.selected_text != selection.selected_text
            || selection_state(&current, self.privacy_settings()) != SelectionState::Clean
        {
            return Err(VoiceEditFailure::SelectionChanged);
        }
        // Reading takes a moment, in which the user can switch apps.
        self.require_frontmost(selection.pid).await?;
        Ok(replacement)
    }

    async fn require_frontmost(&self, pid: i32) -> std::result::Result<(), VoiceEditFailure> {
        match self.sensors.frontmost_app_pid().await {
            Some(front) if front == pid => Ok(()),
            Some(_) => Err(VoiceEditFailure::AppChanged),
            None => Err(VoiceEditFailure::CheckFailed),
        }
    }

    async fn replace_selection(
        &self,
        selection: &SelectionSnapshot,
        dictation: &VoiceEditDictation,
    ) -> std::result::Result<(), VoiceEditFailure> {
        self.publish_voice_edit_status(VOICE_EDIT_WORKING_STATUS.into(), &dictation.target_app);
        let mut cancelled = dictation.cancelled.clone();
        // Dropping the preparation also ends the running model request.
        let replacement = tokio::select! {
            biased;
            _ = cancelled.changed() => return Err(VoiceEditFailure::Cancelled),
            prepared = self.prepare_replacement(selection, dictation.instruction.trim()) => prepared?,
        };
        // Must stay directly before the paste.
        if is_cancelled(&cancelled) {
            return Err(VoiceEditFailure::Cancelled);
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
            _ if is_cancelled(&dictation.cancelled) => Some(Err(VoiceEditFailure::Cancelled)),
            Err(failure) => Some(Err(failure)),
            Ok(_) if instruction.is_empty() => None,
            Ok(selection) => Some(self.replace_selection(&selection, &dictation).await),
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
        let cancelled = outcome == Some(Err(VoiceEditFailure::Cancelled));
        let stored = if cancelled || entry.cleaned_text.is_empty() {
            Ok(())
        } else {
            self.storage.insert_dictation_entry(&entry)
        };
        // Publish first: a storage error must not leave the HUD in its working state.
        // A newer system dictation already shows its own status. One into the chat does not use the
        // HUD, so the edit has to release it.
        if !(cancelled && self.is_system_dictation_active_or_starting()) {
            self.publish_voice_edit_status(status, &dictation.target_app);
        }
        stored?;
        Ok(entry)
    }

    fn publish_voice_edit_status(&self, status: String, target_app: &str) {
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
