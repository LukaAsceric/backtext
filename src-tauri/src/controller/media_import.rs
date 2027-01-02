//! Import of audio and video files: convert, transcribe piece by piece, summarize.
//!
//! An import is not a recording. It never touches `capture_status` or `pending_call_decline`,
//! so the detection of a real meeting keeps working while a file is being transcribed.

use super::recording::AudioTiming;
use super::{AppController, LiveMeetingRuntime};
use anyhow::{bail, Context, Result};
use backtext_ai::stt_readiness_status;
use backtext_core::*;
use backtext_meeting::wav_chunks::WavChunkReader;
use backtext_meeting::write_wav_pcm16;
use chrono::{DateTime, Duration, Utc};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{oneshot, watch};

pub const MEDIA_IMPORT_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "wav", "aac", "aif", "aiff", "caf", "flac", "mp4", "m4v", "mov",
];

const MAX_DURATION_MS: u64 = 4 * 60 * 60 * 1000;
const MAX_CHUNK_SECS: u32 = 60;
/// Next to the temporary audio; names the meeting of the running import.
const MEETING_ID_FILE: &str = "meeting-id";

/// Share of the whole import that is done when a stage begins.
const TRANSCRIBING_PCT: u64 = 5;
const SUMMARIZING_PCT: u64 = 90;

pub(crate) struct ActiveMediaImport {
    state: MediaImportState,
    cancel: watch::Sender<bool>,
}

enum ImportEnd {
    Cancelled,
    Failed(String),
}

impl From<anyhow::Error> for ImportEnd {
    fn from(err: anyhow::Error) -> Self {
        Self::Failed(err.to_string())
    }
}

struct MediaSource {
    path: PathBuf,
    file_name: String,
    title: String,
    modified_at: DateTime<Utc>,
}

impl MediaSource {
    fn open(path: &str) -> Result<Self> {
        let path = PathBuf::from(path);
        let supported = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| MEDIA_IMPORT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
        if !supported {
            bail!("Dieses Dateiformat wird nicht unterstützt.");
        }
        const UNREADABLE: &str = "Die Datei konnte nicht gelesen werden.";
        let meta = std::fs::File::open(&path)
            .and_then(|f| f.metadata())
            .context(UNREADABLE)?;
        if !meta.is_file() {
            bail!(UNREADABLE);
        }
        let name = |part: Option<&std::ffi::OsStr>| {
            part.map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Ok(Self {
            file_name: name(path.file_name()),
            title: name(path.file_stem()),
            modified_at: meta.modified().map_or_else(|_| Utc::now(), DateTime::from),
            path,
        })
    }
}

/// A finished conversion with its meeting in the database.
struct PreparedImport {
    meeting: Meeting,
    wav: PathBuf,
    duration_ms: u64,
}

impl AppController {
    /// Returns the id of the new meeting once the file is converted; transcription continues in
    /// the background. Every refusal is an error and creates no meeting.
    pub async fn start_media_import(&self, path: &str) -> Result<String> {
        if matches!(
            self.current_capture_status(),
            CaptureStatus::RecordingMeeting { .. }
        ) {
            bail!("Während einer Aufnahme kann keine Datei importiert werden.");
        }
        let source = MediaSource::open(path)?;
        if !self.is_stt_ready()? {
            bail!("Es ist keine Spracherkennung eingerichtet. Richte sie zuerst in den Einstellungen ein.");
        }

        let meeting_id = format!("mtg_{}", uuid::Uuid::new_v4().simple());
        let (cancel, cancel_rx) = watch::channel(false);
        let state = MediaImportState {
            meeting_id: meeting_id.clone(),
            file_name: source.file_name.clone(),
            stage: MediaImportStage::Converting,
            progress_pct: 0,
            error: None,
        };
        {
            let mut active = self.media_import.lock();
            if active.is_some() {
                bail!("Es wird bereits eine Datei importiert.");
            }
            *active = Some(ActiveMediaImport {
                state: state.clone(),
                cancel,
            });
        }
        self.events
            .publish(BacktextEvent::MediaImportProgress(state));

        // Runs in its own task, so it also cleans up when the caller goes away.
        let (reply_tx, reply_rx) = oneshot::channel();
        let ctrl = self.clone();
        let id = meeting_id.clone();
        tokio::spawn(async move { ctrl.run_media_import(id, source, cancel_rx, reply_tx).await });
        reply_rx.await.context("Der Import wurde beendet.")??;
        Ok(meeting_id)
    }

    pub fn cancel_media_import(&self) -> bool {
        match self.media_import.lock().as_ref() {
            Some(active) => active.cancel.send(true).is_ok(),
            None => false,
        }
    }

    /// State of the running import, `None` when there is none.
    pub fn get_media_import(&self) -> Option<MediaImportState> {
        self.media_import.lock().as_ref().map(|a| a.state.clone())
    }

    pub(super) fn is_importing_meeting(&self, meeting_id: &str) -> bool {
        self.media_import
            .lock()
            .as_ref()
            .is_some_and(|a| a.state.meeting_id == meeting_id)
    }

    /// Stops the import that writes to a meeting the user is deleting. `false` when there is none.
    pub(super) fn stop_import_of_meeting(&self, meeting_id: &str) -> bool {
        match self.media_import.lock().as_ref() {
            Some(active) if active.state.meeting_id == meeting_id => {
                let _ = active.cancel.send(true);
                true
            }
            _ => false,
        }
    }

    /// Deletes the meeting for good, bypassing the trash, if it has no transcript line. A meeting
    /// that is already in the trash is not touched.
    pub(super) fn remove_meeting_without_transcript(&self, meeting_id: &str) -> Result<bool> {
        let without_lines = self
            .storage
            .get_meeting_detail(meeting_id)?
            .is_some_and(|d| d.transcript.is_empty());
        if without_lines {
            self.storage.delete_meeting(meeting_id)?;
            self.remove_recordings(meeting_id);
        }
        Ok(without_lines)
    }

    fn media_import_dir(&self) -> PathBuf {
        self.storage
            .db_path()
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("media-import"))
            .unwrap_or_else(|| std::env::temp_dir().join("backtext-media-import"))
    }

    /// For app start and exit: an import that was cut off before its first transcript line leaves
    /// no meeting behind, unless the user has already written notes into it.
    pub fn clean_up_interrupted_import(&self) {
        if let Ok(id) = std::fs::read_to_string(self.media_import_dir().join(MEETING_ID_FILE)) {
            if let Err(err) = self.remove_interrupted_meeting(&id) {
                // The id file stays, so the next start tries again.
                tracing::warn!("Meeting of the interrupted import {id} was not deleted: {err}");
                return;
            }
        }
        self.remove_media_import_files();
    }

    fn remove_interrupted_meeting(&self, meeting_id: &str) -> Result<()> {
        let has_notes = self
            .storage
            .get_meeting_detail(meeting_id)?
            .is_some_and(|d| !d.meeting.raw_user_notes.trim().is_empty());
        if !has_notes {
            self.remove_meeting_without_transcript(meeting_id)?;
        }
        Ok(())
    }

    /// Deletes the temporary files of an import.
    fn remove_media_import_files(&self) {
        let dir = self.media_import_dir();
        if let Err(err) = std::fs::remove_dir_all(&dir) {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("Temporary import audio was not deleted: {err}");
            }
        }
    }

    fn is_stt_ready(&self) -> Result<bool> {
        #[cfg(test)]
        if self.import_fakes.lock().stt.is_some() {
            return Ok(true);
        }
        let settings = self.storage.get_ai_settings()?;
        Ok(stt_readiness_status(&settings, self.storage.secrets()).0)
    }

    async fn run_media_import(
        &self,
        meeting_id: String,
        source: MediaSource,
        cancel_rx: watch::Receiver<bool>,
        reply: oneshot::Sender<Result<()>>,
    ) {
        // Inner tasks, so that even a panic ends the import instead of blocking all later ones.
        let ctrl = self.clone();
        let (id, cancel) = (meeting_id.clone(), cancel_rx.clone());
        let prepared = join_step(tokio::spawn(async move {
            ctrl.prepare_media_import(id, source, cancel).await
        }))
        .await;
        match prepared {
            Err(end) => {
                let message = match &end {
                    ImportEnd::Cancelled => "Der Import wurde abgebrochen.".to_string(),
                    ImportEnd::Failed(message) => message.clone(),
                };
                self.finish_media_import(&meeting_id, Err(end));
                let _ = reply.send(Err(anyhow::anyhow!(message)));
            }
            Ok(prepared) => {
                let _ = reply.send(Ok(()));
                let ctrl = self.clone();
                let result = join_step(tokio::spawn(async move {
                    ctrl.transcribe_media_import(prepared, cancel_rx).await
                }))
                .await;
                self.finish_media_import(&meeting_id, result);
            }
        }
    }

    async fn prepare_media_import(
        &self,
        meeting_id: String,
        source: MediaSource,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<PreparedImport, ImportEnd> {
        self.clean_up_interrupted_import();
        let dir = self.media_import_dir();
        create_private_dir(&dir).context("Der Import konnte nicht vorbereitet werden.")?;
        let wav = dir.join("audio.wav");

        let converted = tokio::select! {
            biased;
            _ = Self::wait_for_ai_cancel(&mut cancel_rx) => return Err(ImportEnd::Cancelled),
            res = self.sensors.convert_media_to_wav(&source.path, &wav) => res?,
        };
        let duration_ms = converted.duration_ms;
        if duration_ms > MAX_DURATION_MS {
            return Err(ImportEnd::Failed(
                "Die Datei ist länger als 4 Stunden.".into(),
            ));
        }

        let template_id = self
            .storage
            .get_ai_settings()
            .ok()
            .map(|s| s.default_meeting_template_id)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "general".into());
        let meeting = Meeting {
            id: meeting_id,
            series_key: compute_series_key(&source.title),
            title: source.title,
            calendar_event_id: None,
            detected_app: "Datei-Import".into(),
            project_tag: None,
            started_at: source.modified_at - Duration::milliseconds(duration_ms as i64),
            ended_at: Some(source.modified_at),
            status: MeetingStatus::Completed,
            template_id,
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
        };
        std::fs::write(dir.join(MEETING_ID_FILE), &meeting.id)
            .context("Der Import konnte nicht vorbereitet werden.")?;
        self.storage.save_meeting(&meeting)?;
        self.set_media_import_progress(MediaImportStage::Transcribing, TRANSCRIBING_PCT);
        Ok(PreparedImport {
            meeting,
            wav,
            duration_ms,
        })
    }

    async fn transcribe_media_import(
        &self,
        import: PreparedImport,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<(), ImportEnd> {
        let meeting_id = import.meeting.id.as_str();
        let self_name = self.storage.get_user_profile()?.display_name;
        let runtime =
            LiveMeetingRuntime::new(meeting_id, &self_name, vec![], import.meeting.started_at);
        self.live_sessions
            .lock()
            .insert(meeting_id.to_string(), runtime);

        let chunk_wav = import.wav.with_file_name("chunk.wav");
        let chunk_path = chunk_wav.display().to_string();
        let mut total_samples = 0usize;
        for chunk in WavChunkReader::open(&import.wav, MAX_CHUNK_SECS)? {
            let chunk = chunk?;
            write_wav_pcm16(&chunk_wav, chunk.sample_rate, &chunk.samples)?;
            let timing = AudioTiming::File {
                base_ms: chunk.start_ms,
            };
            // File audio has no microphone channel.
            let transcribed = self.process_recorded_audio_pair(
                meeting_id,
                None,
                Some(chunk_path.clone()),
                timing,
            );
            tokio::select! {
                biased;
                _ = Self::wait_for_ai_cancel(&mut cancel_rx) => return Err(ImportEnd::Cancelled),
                res = transcribed => res.map_err(|err| {
                    tracing::warn!("Import transcription failed: {err:#}");
                    ImportEnd::Failed(format!("Transkription fehlgeschlagen: {err}"))
                })?,
            };
            total_samples += chunk.samples.len();
            let chunk_ms = chunk.samples.len() as u64 * 1000 / u64::from(chunk.sample_rate.max(1));
            let done_ms = (chunk.start_ms + chunk_ms).min(import.duration_ms);
            self.set_media_import_progress(
                MediaImportStage::Transcribing,
                TRANSCRIBING_PCT
                    + (SUMMARIZING_PCT - TRANSCRIBING_PCT) * done_ms / import.duration_ms.max(1),
            );
        }

        if !self.has_transcript(meeting_id)? {
            return Err(ImportEnd::Failed(
                "Keine Sprache in der Datei erkannt.".into(),
            ));
        }
        self.set_media_import_progress(MediaImportStage::Summarizing, SUMMARIZING_PCT);

        // The runtime keeps a limited amount of audio. Separating speakers on a part of the file
        // would give the rest to one speaker, so longer files keep the live attribution.
        let runtime = self
            .live_sessions
            .lock()
            .remove(meeting_id)
            .filter(|rt| rt.sys_pcm_full.len() == total_samples);
        let stopped = Arc::new(Mutex::new(false));
        let finish = async {
            if let Some(rt) = runtime {
                self.diarize_finished_audio(meeting_id, rt, stopped.clone())
                    .await;
            }
            if let Err(err) = self.polish_and_summarize(meeting_id).await {
                tracing::warn!("Summary of the imported file {meeting_id} failed: {err}");
            }
        };
        tokio::select! {
            biased;
            _ = Self::wait_for_ai_cancel(&mut cancel_rx) => {
                // The speaker separation runs on a thread of its own and cannot be aborted.
                *stopped.lock() = true;
                Err(ImportEnd::Cancelled)
            }
            _ = finish => Ok(()),
        }
    }

    fn has_transcript(&self, meeting_id: &str) -> Result<bool> {
        Ok(self
            .storage
            .get_meeting_detail(meeting_id)?
            .is_some_and(|d| !d.transcript.is_empty()))
    }

    fn set_media_import_progress(&self, stage: MediaImportStage, progress_pct: u64) {
        let state = {
            let mut active = self.media_import.lock();
            let Some(active) = active.as_mut() else {
                return;
            };
            active.state.stage = stage;
            active.state.progress_pct = progress_pct.min(100) as u8;
            active.state.clone()
        };
        self.events
            .publish(BacktextEvent::MediaImportProgress(state));
    }

    /// The only way an import ends: cleans up, frees the slot and reports the final stage.
    fn finish_media_import(&self, meeting_id: &str, result: Result<(), ImportEnd>) {
        self.live_sessions.lock().remove(meeting_id);
        // The meeting first: its id file goes with the other files.
        if result.is_err() {
            if let Err(err) = self.remove_meeting_without_transcript(meeting_id) {
                tracing::warn!("Meeting of the stopped import {meeting_id} was not deleted: {err}");
            }
        }
        self.remove_media_import_files();

        let Some(active) = self.media_import.lock().take() else {
            return;
        };

        let mut state = active.state;
        match result {
            Ok(()) => {
                state.stage = MediaImportStage::Done;
                state.progress_pct = 100;
            }
            Err(ImportEnd::Cancelled) => state.stage = MediaImportStage::Cancelled,
            // Failed only because the user stopped it or deleted the meeting
            Err(_) if *active.cancel.borrow() => state.stage = MediaImportStage::Cancelled,
            Err(ImportEnd::Failed(message)) => {
                state.stage = MediaImportStage::Error;
                state.error = Some(message);
            }
        }
        self.events
            .publish(BacktextEvent::MediaImportProgress(state));
    }
}

async fn join_step<T>(step: tokio::task::JoinHandle<Result<T, ImportEnd>>) -> Result<T, ImportEnd> {
    step.await.unwrap_or_else(|err| {
        tracing::error!("Media import stopped unexpectedly: {err}");
        Err(ImportEnd::Failed(
            "Der Import wurde unerwartet beendet.".into(),
        ))
    })
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}
