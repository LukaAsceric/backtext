use async_trait::async_trait;
use backtext_core::ExtractionMethod;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionStatus {
    pub platform: String,
    pub screen_capture_granted: bool,
    pub microphone_granted: bool,
    pub accessibility_granted: bool,
    pub calendar_granted: bool,
    #[serde(default)]
    pub idle_seconds: u64,
    #[serde(default)]
    pub screen_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveWindowObservation {
    pub window_id: u32,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub visible_text: String,
    pub extraction_method: ExtractionMethod,
    pub dhash_u64: u64,
    pub is_private_browsing: bool,
    pub is_secure_field_focused: bool,
    pub detected_screen_share_presenter: Option<String>,
    pub detected_active_speaker_tile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowScreenshotOcr {
    pub ok: bool,
    pub dhash_u64: u64,
    pub dhash_hex: String,
    pub ocr_text: String,
    pub image_data_url: Option<String>,
    #[serde(default)]
    pub app_name: Option<String>,
    #[serde(default)]
    pub window_title: Option<String>,
    #[serde(default)]
    pub share_mode: Option<String>,
    #[serde(default)]
    pub presenter_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioEnvironmentSignal {
    pub microphone_in_use: bool,
    pub system_audio_active: bool,
    pub detected_meeting_app: Option<String>,
    pub detected_meeting_title: Option<String>,
    pub has_call_controls_ui: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DualAudioCaptureChunk {
    pub mic_wav_path: Option<String>,
    pub mic_samples: usize,
    pub system_wav_path: Option<String>,
    pub system_samples: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DualAudioStreamEvent {
    Level {
        mic_rms: f32,
        system_rms: f32,
        mic_active: bool,
        system_active: bool,
        elapsed_secs: u64,
        error: Option<String>,
    },
    Chunk {
        seq: u64,
        mic_wav_path: Option<String>,
        mic_samples: usize,
        system_wav_path: Option<String>,
        system_samples: usize,
    },
    /// Everything spoken before a flush request has been sent as chunks.
    FlushDone,
}

pub struct DualAudioStreamSession {
    pub rx: tokio::sync::mpsc::UnboundedReceiver<DualAudioStreamEvent>,
    flush_tx: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl DualAudioStreamSession {
    pub fn new(
        rx: tokio::sync::mpsc::UnboundedReceiver<DualAudioStreamEvent>,
        stop_tx: tokio::sync::oneshot::Sender<()>,
    ) -> Self {
        Self {
            rx,
            flush_tx: None,
            stop_tx: Some(stop_tx),
        }
    }

    pub fn with_flush(mut self, flush_tx: tokio::sync::mpsc::UnboundedSender<()>) -> Self {
        self.flush_tx = Some(flush_tx);
        self
    }

    /// Sending on this hands over the audio so far at once, answered by `FlushDone`.
    /// `None` when the recorder cannot do that.
    pub fn flush_sender(&self) -> Option<tokio::sync::mpsc::UnboundedSender<()>> {
        self.flush_tx.clone()
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for DualAudioStreamSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarAttendee {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarMeetingEvent {
    pub event_id: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub conference_url: Option<String>,
    pub attendees: Vec<CalendarAttendee>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafeClipboardObservation {
    pub source_app: String,
    #[serde(default)]
    pub source_bundle_id: String,
    pub text: String,
    pub is_concealed: bool,
    #[serde(default)]
    pub change_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DictationPreviewEvent {
    AudioSnapshot { wav_path: String, elapsed_ms: u64 },
    SimulatedPartial { text: String, elapsed_ms: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictationCaptureResult {
    pub wav_path: Option<String>,
    pub duration_ms: u64,
    pub simulated_text: Option<String>,
    pub error: Option<String>,
}

pub struct DictationCaptureSession {
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
    done_rx: Option<tokio::sync::oneshot::Receiver<DictationCaptureResult>>,
    preview_rx: Option<tokio::sync::mpsc::UnboundedReceiver<DictationPreviewEvent>>,
    level_rx: Option<tokio::sync::mpsc::UnboundedReceiver<f32>>,
    target_app: Option<String>,
    target_pid: Option<i32>,
}

impl DictationCaptureSession {
    pub fn new(
        stop_tx: tokio::sync::oneshot::Sender<()>,
        done_rx: tokio::sync::oneshot::Receiver<DictationCaptureResult>,
    ) -> Self {
        Self {
            stop_tx: Some(stop_tx),
            done_rx: Some(done_rx),
            preview_rx: None,
            level_rx: None,
            target_app: None,
            target_pid: None,
        }
    }

    pub fn with_preview(
        mut self,
        preview_rx: tokio::sync::mpsc::UnboundedReceiver<DictationPreviewEvent>,
    ) -> Self {
        self.preview_rx = Some(preview_rx);
        self
    }

    pub fn with_levels(mut self, level_rx: tokio::sync::mpsc::UnboundedReceiver<f32>) -> Self {
        self.level_rx = Some(level_rx);
        self
    }

    pub fn with_target_app(mut self, target_app: Option<String>) -> Self {
        self.target_app = target_app;
        self
    }

    pub fn with_target_pid(mut self, target_pid: Option<i32>) -> Self {
        self.target_pid = target_pid;
        self
    }

    pub fn target_app(&self) -> Option<&str> {
        self.target_app.as_deref()
    }

    pub fn target_pid(&self) -> Option<i32> {
        self.target_pid
    }

    pub fn take_preview_rx(
        &mut self,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<DictationPreviewEvent>> {
        self.preview_rx.take()
    }

    pub fn take_level_rx(&mut self) -> Option<tokio::sync::mpsc::UnboundedReceiver<f32>> {
        self.level_rx.take()
    }

    pub async fn stop_and_finish(mut self) -> DictationCaptureResult {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        let Some(rx) = self.done_rx.take() else {
            return DictationCaptureResult {
                wav_path: None,
                duration_ms: 0,
                simulated_text: None,
                error: Some("Diktat-Aufnahme bereits abgeschlossen.".into()),
            };
        };
        match tokio::time::timeout(std::time::Duration::from_secs(4), rx).await {
            Ok(Ok(res)) => res,
            _ => DictationCaptureResult {
                wav_path: None,
                duration_ms: 0,
                simulated_text: None,
                error: Some("Diktat-Aufnahme konnte nicht abgeschlossen werden.".into()),
            },
        }
    }
}

impl Drop for DictationCaptureSession {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct AudioDuckSnapshot {
    pub changed: bool,
    pub device_id: u32,
    pub prev_volume: f32,
    pub prev_muted: bool,
    pub applied_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct MeetingMuteSnapshot {
    pub changed: bool,
    pub already_muted: bool,
    pub pid: i32,
    pub app_name: String,
    pub method: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DictationTargetContext {
    pub pid: i32,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub field_role: String,
    pub field_subrole: String,
    pub is_single_line: bool,
    pub is_secure_field: bool,
    pub is_private_browsing: bool,
    pub text_before_cursor: String,
    pub text_after_cursor: String,
    pub selected_text: String,
    pub surrounding_snippet: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FocusedFieldSnapshot {
    pub ok: bool,
    pub focus_changed: bool,
    pub is_secure_field: bool,
    pub is_private_browsing: bool,
    pub pid: i32,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub field_role: String,
    pub text: String,
    /// Caret position as a UTF-16 code-unit offset (`CFRange.location`) within `text`,
    /// or `None` when unavailable or when the caret lies past the truncated prefix.
    pub cursor_offset: Option<usize>,
    /// Text cursor, or the whole field when its position is unknown.
    #[serde(default)]
    pub anchor: Option<backtext_core::ScreenRect>,
}

pub(crate) fn is_browser_bundle_id(bundle_id: &str) -> bool {
    let bid = bundle_id.to_lowercase();
    bid.contains("com.google.chrome")
        || bid.contains("org.chromium.chromium")
        || bid.contains("com.microsoft.edgemac")
        || bid.contains("company.thebrowser.")
        || bid.contains("com.brave.browser")
        || bid.contains("com.vivaldi.vivaldi")
        || bid.contains("com.apple.safari")
        || bid.contains("org.mozilla.firefox")
        || bid.contains("org.mozilla.librewolf")
        || bid.contains("app.zen-browser")
        || bid.contains("com.kagi.kagimacos")
        || bid.contains("com.operasoftware.opera")
}

pub(crate) fn title_indicates_private_browsing(bundle_id: &str, window_title: &str) -> bool {
    if !is_browser_bundle_id(bundle_id) {
        return false;
    }
    let low = window_title.to_lowercase();
    [
        "incognito",
        "inkognito",
        "inprivate",
        "private browsing",
        "privates surfen",
        "private window",
        "privates fenster",
        "privater modus",
    ]
    .iter()
    .any(|marker| low.contains(marker))
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_single_line_ax_role(role: &str, subrole: &str) -> bool {
    matches!(role, "AXTextField" | "AXSearchField" | "AXComboBox") || subrole == "AXSearchField"
}

pub(crate) fn is_secure_ax_field(role: &str, subrole: &str) -> bool {
    role == "AXSecureTextField" || subrole == "AXSecureTextField"
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn take_last_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    text.chars().skip(total - max_chars).collect()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn take_first_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    text.chars().take(max_chars).collect()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn has_remaining_budget(
    deadline: tokio::time::Instant,
    min_remaining: std::time::Duration,
) -> bool {
    deadline.saturating_duration_since(tokio::time::Instant::now()) >= min_remaining
}

impl DictationTargetContext {
    /// Enforces fail-closed zero-text and zero-URL guarantees whenever a password field
    /// or private browsing window is detected (defense-in-depth alongside the native sensor).
    pub fn sanitize_fail_closed(&mut self) {
        if is_secure_ax_field(&self.field_role, &self.field_subrole) {
            self.is_secure_field = true;
        }
        if title_indicates_private_browsing(&self.app_bundle_id, &self.window_title) {
            self.is_private_browsing = true;
        }
        if self
            .browser_url
            .as_deref()
            .is_some_and(|u| u.trim().is_empty())
        {
            self.browser_url = None;
        }
        if self.is_secure_field || self.is_private_browsing {
            self.browser_url = None;
            self.text_before_cursor.clear();
            self.text_after_cursor.clear();
            self.selected_text.clear();
            self.surrounding_snippet.clear();
        }
    }
}

impl FocusedFieldSnapshot {
    /// Enforces fail-closed zero-text guarantees whenever focus changed, a password field
    /// is focused, or a private browsing window is active, and clears any out-of-bounds
    /// UTF-16 `cursor_offset`.
    pub fn sanitize_fail_closed(&mut self) {
        if self.field_role == "AXSecureTextField" {
            self.is_secure_field = true;
        }
        if title_indicates_private_browsing(&self.app_bundle_id, &self.window_title) {
            self.is_private_browsing = true;
        }
        if self
            .browser_url
            .as_deref()
            .is_some_and(|u| u.trim().is_empty())
        {
            self.browser_url = None;
        }
        if self.is_secure_field || self.is_private_browsing {
            self.ok = false;
            self.browser_url = None;
            self.text.clear();
            self.cursor_offset = None;
            self.anchor = None;
        } else if self.focus_changed {
            self.ok = false;
            self.text.clear();
            self.cursor_offset = None;
            self.anchor = None;
        } else if let Some(offset) = self.cursor_offset {
            if offset > self.text.encode_utf16().count() {
                self.cursor_offset = None;
            }
        }
    }
}

pub fn parse_dictation_target_context(
    value: serde_json::Value,
) -> serde_json::Result<DictationTargetContext> {
    let mut ctx: DictationTargetContext = serde_json::from_value(value)?;
    ctx.sanitize_fail_closed();
    Ok(ctx)
}

pub fn parse_focused_field_snapshot(
    value: serde_json::Value,
) -> serde_json::Result<FocusedFieldSnapshot> {
    let mut snap: FocusedFieldSnapshot = serde_json::from_value(value)?;
    snap.sanitize_fail_closed();
    Ok(snap)
}

#[async_trait]
pub trait PlatformSensors: Send + Sync {
    async fn check_permissions(&self) -> PermissionStatus;
    /// Forces a fresh check of all OS permissions (bypassing background caches for user-initiated refreshes).
    async fn check_permissions_fresh(&self) -> PermissionStatus {
        self.check_permissions().await
    }
    /// Returns `true` when the OS is currently in Low Power / Energy Saver mode.
    fn is_low_power_mode(&self) -> bool {
        false
    }
    async fn request_permission(&self, kind: &str) -> anyhow::Result<PermissionStatus>;
    async fn open_permission_settings(&self, kind: &str) -> anyhow::Result<()>;
    async fn observe_active_window(&self) -> anyhow::Result<ActiveWindowObservation>;
    async fn capture_window_screenshot_ocr(
        &self,
        include_image: bool,
    ) -> anyhow::Result<WindowScreenshotOcr>;
    async fn capture_meeting_screenshot_ocr(
        &self,
        include_image: bool,
        _preferred_app: Option<&str>,
        _allow_fallback: bool,
    ) -> anyhow::Result<WindowScreenshotOcr> {
        self.capture_window_screenshot_ocr(include_image).await
    }
    /// Captures a meeting screen-share frame, optionally passing `last_dhash` so the native sensor
    /// can skip expensive Vision OCR & JPEG encoding when the frame is visually unchanged.
    async fn capture_meeting_screenshot_ocr_with_dhash(
        &self,
        include_image: bool,
        preferred_app: Option<&str>,
        allow_fallback: bool,
        _last_dhash: Option<u64>,
    ) -> anyhow::Result<WindowScreenshotOcr> {
        self.capture_meeting_screenshot_ocr(include_image, preferred_app, allow_fallback)
            .await
    }
    fn set_ocr_custom_words(&self, _words: Vec<String>) {}
    async fn observe_audio_environment(&self) -> anyhow::Result<AudioEnvironmentSignal>;
    async fn record_dual_audio_chunk(
        &self,
        out_dir: &str,
        duration_secs: u64,
    ) -> anyhow::Result<DualAudioCaptureChunk>;
    async fn start_dual_audio_stream(
        &self,
        out_dir: &str,
        chunk_secs: u64,
    ) -> anyhow::Result<DualAudioStreamSession>;
    async fn warmup_dictation(&self) {}
    async fn start_dictation_capture(
        &self,
        out_wav_path: &str,
    ) -> anyhow::Result<DictationCaptureSession>;
    /// Lightweight Smart-Context probe for Voice Typing: captures focused field role,
    /// cursor-adjacent text, single-line status, browser URL, and shallow window context
    /// without screenshots or OCR. Returns `Ok(None)` when unavailable.
    async fn observe_dictation_context(
        &self,
        _target_pid: Option<i32>,
    ) -> anyhow::Result<Option<DictationTargetContext>> {
        Ok(None)
    }
    /// Reads the currently focused text field for `expected_pid` during the post-paste
    /// Auto-Add Words observation window. Fail-closed on focus change, password fields,
    /// or private browsing windows. Returns `Ok(None)` when unavailable.
    async fn read_focused_field_text(
        &self,
        _expected_pid: i32,
    ) -> anyhow::Result<Option<FocusedFieldSnapshot>> {
        Ok(None)
    }
    /// Reads the complete selection of the focused field while `pid` is the frontmost app.
    /// Returns `Ok(None)` when unavailable.
    async fn read_selection(
        &self,
        _pid: i32,
    ) -> anyhow::Result<Option<crate::selection::SelectionSnapshot>> {
        Ok(None)
    }
    /// Ducks or mutes system media output during dictation and returns a snapshot for exact restoration.
    async fn duck_system_audio(&self, _mode: &str) -> anyhow::Result<AudioDuckSnapshot> {
        Ok(AudioDuckSnapshot::default())
    }
    /// Restores system output volume / mute state captured by `duck_system_audio`.
    async fn restore_system_audio(&self, _snapshot: &AudioDuckSnapshot) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// Mutes the user inside an active meeting app (Zoom, Teams, Google Meet, Slack, FaceTime, etc.)
    /// via non-activating Accessibility/MenuBar control without muting backtext's own dictation mic.
    /// Never presses mute if the user is already muted.
    async fn mute_active_meeting(&self) -> anyhow::Result<MeetingMuteSnapshot> {
        Ok(MeetingMuteSnapshot::default())
    }
    /// Unmutes the active meeting app ONLY if previously muted by `mute_active_meeting`.
    async fn unmute_active_meeting(&self, _snapshot: &MeetingMuteSnapshot) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// Restores keyboard focus to the originally active target application (`pid`) when another
    /// window took focus during dictation. Returns `Ok(true)` if focus was switched back.
    async fn restore_app_focus(&self, _pid: i32) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// Whether the user shares their own screen in a meeting app right now.
    async fn screen_share_state(&self) -> backtext_core::ScreenShareState {
        backtext_core::ScreenShareState::Unknown
    }
    /// Process id of the frontmost app, asked in this process. `None` when it is unknown.
    async fn frontmost_app_pid(&self) -> Option<i32> {
        None
    }
    async fn paste_text_at_cursor(&self, text: &str) -> anyhow::Result<bool>;
    async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> anyhow::Result<bool>;
    /// Writes the audio of a media file to `output` as 16 kHz mono PCM16 WAV.
    /// Without a native converter only PCM16 WAV input works, and it is copied as it is.
    async fn convert_media_to_wav(
        &self,
        input: &std::path::Path,
        output: &std::path::Path,
    ) -> anyhow::Result<crate::MediaConversion> {
        crate::media::copy_pcm16_wav(input, output)
    }
    async fn upcoming_calendar_events(&self) -> anyhow::Result<Vec<CalendarMeetingEvent>>;
    async fn read_safe_clipboard(&self) -> anyhow::Result<Option<SafeClipboardObservation>>;
    async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> anyhow::Result<String>;
    async fn send_native_notification(&self, title: &str, body: &str) -> anyhow::Result<()>;
}

#[cfg(test)]
mod dictation_context_tests {
    use crate::{
        parse_dictation_target_context, parse_focused_field_snapshot, DictationTargetContext,
        FocusedFieldSnapshot, PlatformSensors, SimulatorPlatformSensors,
    };
    use serde_json::json;

    #[test]
    fn dictation_context_deserializes_full_payload() {
        let raw = json!({
            "pid": 1234,
            "app_bundle_id": "com.google.Chrome",
            "app_name": "Google Chrome",
            "window_title": "Inbox - Gmail",
            "browser_url": "https://mail.google.com/mail/u/0/#inbox",
            "field_role": "AXTextArea",
            "field_subrole": "",
            "is_single_line": false,
            "is_secure_field": false,
            "is_private_browsing": false,
            "text_before_cursor": "Hi Siobhan 🚀, ",
            "text_after_cursor": " thanks!",
            "selected_text": "",
            "surrounding_snippet": "To: siobhan@example.com · Subject: Q4 Launch"
        });
        let ctx: DictationTargetContext =
            parse_dictation_target_context(raw).expect("full payload should deserialize");
        assert_eq!(ctx.pid, 1234);
        assert_eq!(ctx.app_bundle_id, "com.google.Chrome");
        assert_eq!(ctx.app_name, "Google Chrome");
        assert_eq!(ctx.window_title, "Inbox - Gmail");
        assert_eq!(
            ctx.browser_url.as_deref(),
            Some("https://mail.google.com/mail/u/0/#inbox")
        );
        assert_eq!(ctx.field_role, "AXTextArea");
        assert!(!ctx.is_single_line);
        assert!(!ctx.is_secure_field);
        assert!(!ctx.is_private_browsing);
        assert_eq!(ctx.text_before_cursor, "Hi Siobhan 🚀, ");
        assert_eq!(ctx.text_after_cursor, " thanks!");
        assert_eq!(
            ctx.surrounding_snippet,
            "To: siobhan@example.com · Subject: Q4 Launch"
        );
    }

    #[test]
    fn dictation_context_deserializes_minimal_no_ax_payload() {
        let raw = json!({
            "pid": 4242,
            "app_bundle_id": "com.apple.mail",
            "app_name": "Mail",
            "window_title": "New Message"
        });
        let ctx: DictationTargetContext =
            serde_json::from_value(raw).expect("minimal payload should deserialize");
        assert_eq!(ctx.pid, 4242);
        assert_eq!(ctx.app_bundle_id, "com.apple.mail");
        assert_eq!(ctx.app_name, "Mail");
        assert_eq!(ctx.window_title, "New Message");
        assert_eq!(ctx.browser_url, None);
        assert_eq!(ctx.field_role, "");
        assert_eq!(ctx.field_subrole, "");
        assert!(!ctx.is_single_line);
        assert!(!ctx.is_secure_field);
        assert!(!ctx.is_private_browsing);
        assert!(ctx.text_before_cursor.is_empty());
        assert!(ctx.text_after_cursor.is_empty());
        assert!(ctx.selected_text.is_empty());
        assert!(ctx.surrounding_snippet.is_empty());
    }

    #[test]
    fn dictation_context_fail_closed_redacts_secure_and_private_payloads() {
        let secure_raw = json!({
            "pid": 55,
            "app_bundle_id": "com.apple.Safari",
            "app_name": "Safari",
            "window_title": "Sign In",
            "browser_url": "https://bank.example.com",
            "field_role": "AXSecureTextField",
            "is_secure_field": true,
            "text_before_cursor": "super-secret",
            "text_after_cursor": "tail",
            "selected_text": "sel",
            "surrounding_snippet": "Password field"
        });
        let secure = parse_dictation_target_context(secure_raw).expect("secure parse");
        assert!(secure.is_secure_field);
        assert!(secure.browser_url.is_none());
        assert!(secure.text_before_cursor.is_empty());
        assert!(secure.text_after_cursor.is_empty());
        assert!(secure.selected_text.is_empty());
        assert!(secure.surrounding_snippet.is_empty());

        let private_raw = json!({
            "pid": 56,
            "app_bundle_id": "com.google.Chrome",
            "app_name": "Google Chrome",
            "window_title": "Incognito",
            "browser_url": "https://secret.example.com",
            "field_role": "AXTextArea",
            "is_private_browsing": true,
            "text_before_cursor": "private note",
            "text_after_cursor": "more",
            "selected_text": "sel",
            "surrounding_snippet": "Private tab"
        });
        let priv_ctx = parse_dictation_target_context(private_raw).expect("private parse");
        assert!(priv_ctx.is_private_browsing);
        assert!(priv_ctx.browser_url.is_none());
        assert!(priv_ctx.text_before_cursor.is_empty());
        assert!(priv_ctx.text_after_cursor.is_empty());
        assert!(priv_ctx.selected_text.is_empty());
        assert!(priv_ctx.surrounding_snippet.is_empty());
    }

    #[test]
    fn focused_field_snapshot_deserializes_full_and_focus_changed_payloads() {
        let full_raw = json!({
            "ok": true,
            "focus_changed": false,
            "is_secure_field": false,
            "is_private_browsing": false,
            "pid": 777,
            "app_bundle_id": "com.tinyspeck.slackmacgap",
            "app_name": "Slack",
            "window_title": "#engineering",
            "browser_url": null,
            "field_role": "AXTextArea",
            "text": "Let's check with Siobhan tomorrow",
            "cursor_offset": 24
        });
        let snap: FocusedFieldSnapshot =
            parse_focused_field_snapshot(full_raw).expect("full snapshot parse");
        assert!(snap.ok);
        assert!(!snap.focus_changed);
        assert!(!snap.is_secure_field);
        assert!(!snap.is_private_browsing);
        assert_eq!(snap.pid, 777);
        assert_eq!(snap.app_bundle_id, "com.tinyspeck.slackmacgap");
        assert_eq!(snap.app_name, "Slack");
        assert_eq!(snap.window_title, "#engineering");
        assert_eq!(snap.browser_url, None);
        assert_eq!(snap.field_role, "AXTextArea");
        assert_eq!(snap.text, "Let's check with Siobhan tomorrow");
        assert_eq!(snap.cursor_offset, Some(24));

        let focus_changed_raw = json!({
            "ok": false,
            "focus_changed": true,
            "pid": 999
        });
        let changed: FocusedFieldSnapshot =
            serde_json::from_value(focus_changed_raw).expect("minimal focus_changed parse");
        assert!(!changed.ok);
        assert!(changed.focus_changed);
        assert_eq!(changed.pid, 999);
        assert!(changed.text.is_empty());
        assert_eq!(changed.cursor_offset, None);
    }

    #[test]
    fn focused_field_snapshot_fail_closed_redacts_secure_private_and_focus_changed() {
        let secure_raw = json!({
            "ok": true,
            "focus_changed": false,
            "is_secure_field": true,
            "is_private_browsing": false,
            "pid": 100,
            "app_bundle_id": "com.apple.Safari",
            "app_name": "Safari",
            "window_title": "Login",
            "browser_url": "https://login.example.com",
            "field_role": "AXSecureTextField",
            "text": "hunter2",
            "cursor_offset": 7
        });
        let secure = parse_focused_field_snapshot(secure_raw).expect("secure snapshot");
        assert!(!secure.ok);
        assert!(secure.is_secure_field);
        assert!(secure.text.is_empty());
        assert!(secure.cursor_offset.is_none());
        assert!(secure.browser_url.is_none());

        let private_raw = json!({
            "ok": true,
            "focus_changed": false,
            "is_secure_field": false,
            "is_private_browsing": true,
            "pid": 101,
            "app_bundle_id": "com.google.Chrome",
            "app_name": "Google Chrome",
            "window_title": "Private Window",
            "browser_url": "https://private.example.com",
            "field_role": "AXTextArea",
            "text": "do not learn",
            "cursor_offset": 4
        });
        let priv_snap = parse_focused_field_snapshot(private_raw).expect("private snapshot");
        assert!(!priv_snap.ok);
        assert!(priv_snap.is_private_browsing);
        assert!(priv_snap.text.is_empty());
        assert!(priv_snap.cursor_offset.is_none());
        assert!(priv_snap.browser_url.is_none());

        let changed_raw = json!({
            "ok": true,
            "focus_changed": true,
            "pid": 202,
            "text": "wrong app text",
            "cursor_offset": 3
        });
        let changed = parse_focused_field_snapshot(changed_raw).expect("focus changed snapshot");
        assert!(!changed.ok);
        assert!(changed.focus_changed);
        assert!(changed.text.is_empty());
        assert!(changed.cursor_offset.is_none());
    }

    #[tokio::test]
    async fn dictation_context_default_trait_methods_return_none() {
        let sensors = SimulatorPlatformSensors::new();
        assert_eq!(
            sensors.observe_dictation_context(Some(1234)).await.unwrap(),
            None
        );
        assert_eq!(sensors.observe_dictation_context(None).await.unwrap(), None);
        assert_eq!(sensors.read_focused_field_text(1234).await.unwrap(), None);
        assert_eq!(sensors.read_selection(1234).await.unwrap(), None);
    }

    #[test]
    fn dictation_context_helpers_handle_roles_private_titles_and_unicode_caps() {
        use super::{
            is_secure_ax_field, is_single_line_ax_role, take_first_chars, take_last_chars,
            title_indicates_private_browsing,
        };

        assert!(is_single_line_ax_role("AXTextField", ""));
        assert!(is_single_line_ax_role("AXSearchField", ""));
        assert!(is_single_line_ax_role("AXComboBox", ""));
        assert!(is_single_line_ax_role("AXGroup", "AXSearchField"));
        assert!(!is_single_line_ax_role("AXTextArea", ""));

        assert!(is_secure_ax_field("AXSecureTextField", ""));
        assert!(is_secure_ax_field("AXTextField", "AXSecureTextField"));
        assert!(!is_secure_ax_field("AXTextField", "AXSearchField"));

        assert!(title_indicates_private_browsing(
            "com.google.Chrome",
            "Bank Login - Incognito"
        ));
        assert!(title_indicates_private_browsing(
            "com.apple.Safari",
            "Privates Surfen — Apple"
        ));
        assert!(!title_indicates_private_browsing(
            "com.microsoft.VSCode",
            "Private Window Notes.md"
        ));

        assert_eq!(take_last_chars("a🚀b", 2), "🚀b");
        assert_eq!(take_last_chars("short", 10), "short");
        assert_eq!(take_first_chars("🚀äöü!", 3), "🚀äö");

        // Defense-in-depth: AXSecureTextField role or browser Incognito title triggers fail-closed
        // even when boolean flags in JSON were omitted/false, and blank URL becomes None.
        let implicit_secure = parse_dictation_target_context(json!({
            "pid": 88,
            "app_bundle_id": "com.apple.mail",
            "field_role": "AXTextField",
            "field_subrole": "AXSecureTextField",
            "text_before_cursor": "secret",
            "browser_url": "   "
        }))
        .unwrap();
        assert!(implicit_secure.is_secure_field);
        assert!(implicit_secure.text_before_cursor.is_empty());
        assert!(implicit_secure.browser_url.is_none());

        let implicit_private = parse_focused_field_snapshot(json!({
            "ok": true,
            "pid": 89,
            "app_bundle_id": "com.google.Chrome",
            "window_title": "Secret Tab — Inkognito",
            "browser_url": "https://private.example.com",
            "text": "sensitive",
            "cursor_offset": 5
        }))
        .unwrap();
        assert!(implicit_private.is_private_browsing);
        assert!(!implicit_private.ok);
        assert!(implicit_private.text.is_empty());
        assert!(implicit_private.browser_url.is_none());
        assert!(implicit_private.cursor_offset.is_none());
    }

    #[test]
    fn focused_field_snapshot_clears_out_of_bounds_utf16_cursor_offset() {
        // "a🚀b" has 3 Unicode scalar values but 4 UTF-16 code units (surrogate pair for 🚀).
        let at_end = parse_focused_field_snapshot(json!({
            "ok": true,
            "pid": 42,
            "text": "a🚀b",
            "cursor_offset": 4
        }))
        .unwrap();
        assert_eq!(at_end.cursor_offset, Some(4));

        let past_end = parse_focused_field_snapshot(json!({
            "ok": true,
            "pid": 42,
            "text": "a🚀b",
            "cursor_offset": 5
        }))
        .unwrap();
        assert_eq!(past_end.cursor_offset, None);

        // Simulated caret beyond an 8,000-char truncated prefix must be cleared to None.
        let truncated_text = "x".repeat(8000);
        let past_truncated = parse_focused_field_snapshot(json!({
            "ok": true,
            "pid": 42,
            "text": truncated_text,
            "cursor_offset": 8001
        }))
        .unwrap();
        assert!(past_truncated.ok);
        assert_eq!(past_truncated.cursor_offset, None);

        let empty_zero = parse_focused_field_snapshot(json!({
            "ok": true,
            "pid": 42,
            "text": "",
            "cursor_offset": 0
        }))
        .unwrap();
        assert_eq!(empty_zero.cursor_offset, Some(0));

        let empty_oob = parse_focused_field_snapshot(json!({
            "ok": true,
            "pid": 42,
            "text": "",
            "cursor_offset": 1
        }))
        .unwrap();
        assert_eq!(empty_oob.cursor_offset, None);
    }

    #[test]
    fn dictation_probe_budget_helper_enforces_minimum_remaining_time() {
        use super::has_remaining_budget;
        use std::time::Duration;

        let now = tokio::time::Instant::now();
        assert!(has_remaining_budget(
            now + Duration::from_millis(200),
            Duration::from_millis(20)
        ));
        assert!(!has_remaining_budget(
            now + Duration::from_millis(5),
            Duration::from_millis(20)
        ));
        assert!(!has_remaining_budget(now, Duration::from_millis(20)));
    }
}
