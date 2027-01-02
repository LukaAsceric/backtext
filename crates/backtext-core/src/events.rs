use crate::live_assist::{CheatSheetOverlayState, LiveAssistState};
use crate::models::{
    ActionItem, CaptureStatus, ContextDiagnosticEntry, ContextEpisode, ContextTask,
    DaemonTelemetry, McpAuditEntry, MeetingParticipant, ScreenShareFrame, TranscriptSegment,
};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// Rectangle in global logical screen points with the origin at the top left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaImportStage {
    Converting,
    Transcribing,
    Summarizing,
    Done,
    Error,
    Cancelled,
}

/// Progress of the one running audio/video import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaImportState {
    /// The meeting exists from the `transcribing` stage on.
    pub meeting_id: String,
    pub file_name: String,
    pub stage: MediaImportStage,
    /// Progress of the whole import, not of the stage.
    pub progress_pct: u8,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum BacktextEvent {
    CaptureStatusChanged(CaptureStatus),
    MeetingDetected {
        meeting_id: String,
        title: String,
        detected_app: String,
        confidence: f32,
    },
    TranscriptSegmentAdded(TranscriptSegment),
    TranscriptSegmentUpdated(TranscriptSegment),
    ParticipantUpdated {
        meeting_id: String,
        participant: MeetingParticipant,
    },
    ScreenShareCaptured(ScreenShareFrame),
    MeetingSummarized {
        meeting_id: String,
        executive_summary: String,
        #[serde(default)]
        updated_title: Option<String>,
    },
    MeetingActionItemUpdated {
        meeting_id: String,
        action_item: ActionItem,
    },
    MeetingActionItemDeleted {
        meeting_id: String,
        action_id: String,
    },
    ContextEpisodeUpdated(ContextEpisode),
    ContextTaskUpdated(Box<ContextTask>),
    ContextSnapshotCaptured {
        app_name: String,
        window_title: String,
    },
    ContextDiagnosticLogged(ContextDiagnosticEntry),
    NativeNotificationRequested {
        title: String,
        body: String,
        #[serde(default)]
        meeting_id: Option<String>,
        #[serde(default)]
        open_route: Option<String>,
    },
    McpToolInvoked(McpAuditEntry),
    ChatStreamDelta {
        thread_id: String,
        message_id: String,
        delta: String,
        done: bool,
    },
    DaemonTelemetryUpdated(DaemonTelemetry),
    CalendarSynced {
        imported_count: usize,
    },
    /// A scheduled recipe run started, ended or failed.
    RecipeScheduleUpdated {
        schedule_id: String,
    },
    ModelDownloadProgress {
        model_id: String,
        progress_pct: u8,
        installed: bool,
        error: Option<String>,
    },
    RecordingAudioLevel {
        meeting_id: String,
        mic_level: f32,
        system_level: f32,
        mic_active: bool,
        system_active: bool,
        elapsed_secs: u64,
        stt_ready: bool,
        stt_status: String,
        warning: Option<String>,
    },
    VoiceTypingStateChanged {
        active: bool,
        mode: String,
        status: String,
        text: Option<String>,
        target_app: Option<String>,
        #[serde(default)]
        with_screen_context: bool,
    },
    DictationWordAutoAdded {
        entry_id: String,
        term: String,
        #[serde(default)]
        replaced_from: Option<String>,
        #[serde(default)]
        added_misspelling_only: Option<String>,
        /// Text cursor (or its field) on screen, so the toast can appear right above it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor: Option<ScreenRect>,
    },
    VoiceTypingAudioLevel {
        level: f32,
    },
    MeetingNotesUpdated {
        meeting_id: String,
        enhanced_markdown: String,
    },
    LiveAssistUpdated(Box<LiveAssistState>),
    CheatSheetOverlayUpdated(Box<CheatSheetOverlayState>),
    MeetingPrepUpdated {
        meeting_id: String,
        prep_brief: String,
    },
    UpdateInstallProgress {
        stage: String,
        progress_pct: u8,
        message: String,
        error: Option<String>,
    },
    MediaImportProgress(MediaImportState),
    GranolaImportProgress {
        stage: String,
        current_meeting: usize,
        total_meetings: usize,
        imported_meetings: usize,
        skipped_duplicates: usize,
        imported_segments: usize,
        #[serde(default)]
        current_title: Option<String>,
        progress_pct: u8,
        message: String,
    },
}

#[derive(Clone)]
pub struct EventBus {
    sender: broadcast::Sender<BacktextEvent>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(512)
    }
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity);
        Self { sender }
    }

    pub fn publish(&self, event: BacktextEvent) {
        let _ = self.sender.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BacktextEvent> {
        self.sender.subscribe()
    }
}
