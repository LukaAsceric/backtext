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
}

pub struct DualAudioStreamSession {
    pub rx: tokio::sync::mpsc::UnboundedReceiver<DualAudioStreamEvent>,
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl DualAudioStreamSession {
    pub fn new(
        rx: tokio::sync::mpsc::UnboundedReceiver<DualAudioStreamEvent>,
        stop_tx: tokio::sync::oneshot::Sender<()>,
    ) -> Self {
        Self {
            rx,
            stop_tx: Some(stop_tx),
        }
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
    async fn paste_text_at_cursor(&self, text: &str) -> anyhow::Result<bool>;
    async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> anyhow::Result<bool>;
    async fn upcoming_calendar_events(&self) -> anyhow::Result<Vec<CalendarMeetingEvent>>;
    async fn read_safe_clipboard(&self) -> anyhow::Result<Option<SafeClipboardObservation>>;
    async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> anyhow::Result<String>;
    async fn send_native_notification(&self, title: &str, body: &str) -> anyhow::Result<()>;
}
