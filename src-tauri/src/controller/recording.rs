use super::{AppController, LiveMeetingRuntime, RawSystemUtterance, MAX_FULL_DIARIZATION_SAMPLES};
use anyhow::Result;
#[cfg(test)]
use backtext_ai::TranscribedUtterance;
use backtext_ai::{
    stop_crispasr_server, stop_whisper_server, stt_readiness_status, transcribe_wav_file,
    transcribe_wav_file_strict, EnhancedMeetingResult,
};
use backtext_context::{check_privacy_gate_with_shield, RawContextCandidate};
use backtext_core::*;
use backtext_meeting::{
    assign_windows_to_turns_with_ids, extract_best_voiceprint_256,
    extract_best_voiceprint_for_window, read_wav_and_spans, recluster_windows_session_normalized,
    run_inprocess_neural_diarization, run_speakrs_diarization, scheduled_meeting_matches_time,
    suppress_speaker_echo_in_mic, write_wav_pcm16, DiarizationWindow, ScreenShareDeduplicator,
};
use backtext_platform::DualAudioStreamEvent;
use backtext_storage::StorageEngine;
use chrono::Utc;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(super) fn build_rolling_stt_prompt(vocab_prompt: &str, recent_tail: &str) -> String {
    let tail = recent_tail.trim();
    if tail.is_empty() {
        return vocab_prompt.to_string();
    }
    // Keep trailing ~140 chars of previous utterance on this channel for Whisper sentence continuity
    let chars: Vec<char> = tail.chars().collect();
    let snippet: String = if chars.len() > 140 {
        chars[chars.len() - 140..].iter().collect()
    } else {
        tail.to_string()
    };
    if vocab_prompt.trim().is_empty() {
        snippet
    } else {
        format!("{vocab_prompt} {snippet}")
    }
}

pub(super) fn append_rolling_tail(current: &mut String, next: &str) {
    let clean = next.trim();
    if clean.is_empty() {
        return;
    }
    if !current.is_empty() {
        current.push(' ');
    }
    current.push_str(clean);
    let chars: Vec<char> = current.chars().collect();
    if chars.len() > 180 {
        *current = chars[chars.len() - 180..].iter().collect();
    }
}

pub(super) fn merge_utterance_text(prev: &str, next: &str) -> String {
    let a = prev.trim();
    let b = next.trim();
    if a.is_empty() {
        return b.to_string();
    }
    if b.is_empty() {
        return a.to_string();
    }
    // If next starts with punctuation, attach without inserting a stray space
    if b.starts_with([',', '.', '!', '?', ';', ':', '…']) {
        return format!("{a}{b}");
    }
    // Avoid duplicating exact overlapping boundary words across chunks
    let a_words: Vec<&str> = a.split_whitespace().collect();
    let b_words: Vec<&str> = b.split_whitespace().collect();
    let max_overlap = a_words.len().min(b_words.len()).min(3);
    for overlap in (1..=max_overlap).rev() {
        let a_tail = &a_words[a_words.len() - overlap..];
        let b_head = &b_words[..overlap];
        if a_tail.iter().zip(b_head.iter()).all(|(x, y)| {
            x.trim_matches(|c: char| !c.is_alphanumeric())
                .eq_ignore_ascii_case(y.trim_matches(|c: char| !c.is_alphanumeric()))
        }) {
            let rest = b_words[overlap..].join(" ");
            return if rest.is_empty() {
                a.to_string()
            } else {
                format!("{a} {rest}")
            };
        }
    }
    format!("{a} {b}")
}

/// Where the transcript timestamps of a piece of audio come from.
#[derive(Clone, Copy)]
pub(super) enum AudioTiming {
    /// Just recorded: the piece ends now.
    Live,
    /// Read from a file: the piece starts at this position.
    File { base_ms: u64 },
}

impl AudioTiming {
    fn chunk_base_ms(self, rt: &LiveMeetingRuntime, chunk_dur_ms: u64) -> u64 {
        match self {
            Self::File { base_ms } => base_ms,
            Self::Live => {
                let wall_ms = (Utc::now() - rt.started_at).num_milliseconds().max(0) as u64;
                rt.session_offset_ms
                    .saturating_add(wall_ms.saturating_sub(chunk_dur_ms))
                    .max(rt.elapsed_ms.saturating_sub(1500))
                    .max(rt.session_offset_ms)
            }
        }
    }
}

impl AppController {
    /// Applies dictionary misspellings to freshly transcribed meeting utterances and tracks usage.
    pub(super) fn correct_transcribed_misspellings(
        &self,
        utterances: &mut [backtext_ai::TranscribedUtterance],
        vocab: &[VocabularyEntry],
    ) {
        let mut matched: Vec<String> = Vec::new();
        for utt in utterances {
            let res = apply_vocabulary_misspellings(&utt.text, vocab);
            if !res.matched_entry_ids.is_empty() {
                utt.text = res.text;
                matched.extend(res.matched_entry_ids);
            }
        }
        if let Err(err) = self.storage.record_vocabulary_usage(&matched) {
            tracing::debug!("Vocabulary usage update skipped: {err}");
        }
    }

    /// Finds a scheduled (`MeetingStatus::Scheduled`, unrecorded) meeting in storage ONLY if its
    /// date and start time strictly match `now` within the `[-10 min, +15 min]` tolerance window
    /// (and the meeting has not already ended and is not an all-day / >6h calendar blocker).
    pub fn find_matching_scheduled_meeting(
        &self,
        now: chrono::DateTime<Utc>,
        calendar_event_id: Option<&str>,
        detected_title: Option<&str>,
    ) -> Option<Meeting> {
        let meetings = self.storage.list_scheduled_meetings().ok()?;
        let cal_id = calendar_event_id.map(str::trim).filter(|s| !s.is_empty());
        let title_low = detected_title.unwrap_or("").trim().to_lowercase();

        meetings
            .into_iter()
            .filter(|m| {
                m.status == MeetingStatus::Scheduled
                    && m.transcript_count == 0
                    && scheduled_meeting_matches_time(now, m.started_at, m.ended_at)
            })
            .min_by_key(|m| {
                let cal_rank: u8 = match (cal_id, m.calendar_event_id.as_deref()) {
                    (Some(a), Some(b)) if a == b => 0,
                    _ => 1,
                };
                let title_rank: u8 = if !title_low.is_empty()
                    && !m.title.trim().is_empty()
                    && (title_low.contains(&m.title.trim().to_lowercase())
                        || m.title.trim().to_lowercase().contains(&title_low))
                {
                    0
                } else {
                    1
                };
                let delta_secs = (m.started_at - now).num_seconds().abs();
                (cal_rank, title_rank, delta_secs)
            })
    }

    pub fn start_live_meeting(
        &self,
        existing_meeting_id: Option<String>,
        title: Option<String>,
        detected_app: Option<String>,
    ) -> Result<MeetingDetail> {
        let profile = self.storage.get_user_profile()?;
        let default_template_id = self
            .storage
            .get_ai_settings()
            .ok()
            .map(|s| s.default_meeting_template_id)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "general".into());
        let now = Utc::now();
        if existing_meeting_id
            .as_deref()
            .is_some_and(|id| self.is_importing_meeting(id))
        {
            anyhow::bail!("Diese Datei wird noch importiert.");
        }

        let mut resume_offset_ms = 0u64;
        let mut prior_system_tail = String::new();
        let mut prior_mic_tail = String::new();

        let mut meeting = if let Some(ref mid) = existing_meeting_id {
            if let Some(detail) = self.storage.get_meeting_detail(mid)? {
                let has_prior_transcript = !detail.transcript.is_empty();
                if let Some(max_end_ms) = detail.transcript.iter().map(|s| s.end_ms).max() {
                    if max_end_ms > 0 {
                        resume_offset_ms = max_end_ms.saturating_add(1_500);
                    }
                }
                if let Some(last_sys) = detail
                    .transcript
                    .iter()
                    .rev()
                    .find(|s| s.channel == AudioChannel::System)
                {
                    append_rolling_tail(&mut prior_system_tail, &last_sys.text);
                }
                if let Some(last_mic) = detail
                    .transcript
                    .iter()
                    .rev()
                    .find(|s| s.channel == AudioChannel::Microphone)
                {
                    append_rolling_tail(&mut prior_mic_tail, &last_mic.text);
                }
                let mut m = detail.meeting;
                let was_scheduled = m.status == MeetingStatus::Scheduled;
                m.status = MeetingStatus::Live;
                m.ended_at = None;
                if was_scheduled {
                    if let Some(app_name) = detected_app
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        m.detected_app = app_name.to_string();
                    }
                }
                // Only update started_at when recording a scheduled/empty meeting for the first time;
                // when resuming an already-transcribed meeting, preserve its original start timestamp.
                if !has_prior_transcript {
                    m.started_at = now;
                }
                m
            } else {
                anyhow::bail!("Meeting '{mid}' not found");
            }
        } else {
            let new_id = format!("mtg_{}", uuid::Uuid::new_v4().simple());
            let title_val = title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Live Produkt- & Agenten-Sync".to_string());
            let series_key = compute_series_key(&title_val);
            Meeting {
                id: new_id,
                title: title_val,
                calendar_event_id: None,
                detected_app: detected_app.unwrap_or_else(|| "Zoom (Auto-Erkennung ohne Bot)".into()),
                project_tag: profile.active_projects.first().cloned(),
                started_at: now,
                ended_at: None,
                status: MeetingStatus::Live,
                template_id: default_template_id,
                prep_brief: Some("Bot-freie Dual-Channel-Aufnahme aktiv (Kanal 0: Eigenes Mikrofon · Kanal 1: ScreenCaptureKit System-Audio).".into()),
                calendar_description: None,
                raw_user_notes: String::new(),
                executive_summary: String::new(),
                enhanced_markdown: String::new(),
                action_items: vec![],
                participants: vec![MeetingParticipant {
                    speaker_label: "SELF".into(),
                    display_name: format!("{} (Ich)", profile.display_name),
                    person_id: None,
                    email: None,
                    is_self: true,
                    identification_source: IdentificationSource::MicSelf,
                    confidence: 1.0,
                    talk_time_ms: 0,
                }],
                transcript_count: 0,
                screenshare_count: 0,
                duration_ms: None,
                folder_ids: vec![],
                series_key,
            }
        };

        if !meeting.participants.iter().any(|p| p.is_self) {
            meeting.participants.insert(
                0,
                MeetingParticipant {
                    speaker_label: "SELF".into(),
                    display_name: format!("{} (Ich)", profile.display_name),
                    person_id: None,
                    email: None,
                    is_self: true,
                    identification_source: IdentificationSource::MicSelf,
                    confidence: 1.0,
                    talk_time_ms: 0,
                },
            );
        }

        self.storage.save_meeting(&meeting)?;

        // Only treat genuine calendar/email attendees as calendar priors so anonymous prior-session
        // clusters (`Sprecher 1`) never force 1:1 clustering on a resumed multi-speaker recording.
        let cal_attendees: Vec<(String, String)> = meeting
            .participants
            .iter()
            .filter(|p| {
                !p.is_self
                    && (p.identification_source == IdentificationSource::CalendarPrior
                        || p.email.is_some())
            })
            .map(|p| {
                (
                    p.display_name.clone(),
                    p.email
                        .clone()
                        .unwrap_or_else(|| "invitee@company.io".into()),
                )
            })
            .collect();

        let mut rt =
            LiveMeetingRuntime::new(&meeting.id, &profile.display_name, cal_attendees, now);
        rt.session_offset_ms = resume_offset_ms;
        rt.elapsed_ms = resume_offset_ms;
        rt.last_system_tail = prior_system_tail;
        rt.last_mic_tail = prior_mic_tail;
        rt.attribution
            .seed_existing_talk_times(&meeting.participants);

        self.live_sessions.lock().insert(meeting.id.clone(), rt);

        let status = CaptureStatus::RecordingMeeting {
            meeting_id: meeting.id.clone(),
            meeting_title: meeting.title.clone(),
            started_at: now,
        };
        *self.capture_status.lock() = status.clone();
        self.events
            .publish(BacktextEvent::CaptureStatusChanged(status));

        // Immediately start continuous dual-channel audio recording (Mic + ScreenCaptureKit System Audio)
        self.start_continuous_recorder_for_meeting(&meeting.id);

        self.storage
            .get_meeting_detail(&meeting.id)?
            .ok_or_else(|| anyhow::anyhow!("Failed to load started meeting"))
    }

    pub fn stop_recorder_for_meeting(&self, meeting_id: &str) -> Option<Arc<AtomicBool>> {
        self.close_live_assist_overlays(meeting_id);
        if let Some((tx, done)) = self.active_recorders.lock().remove(meeting_id) {
            let _ = tx.send(());
            return Some(done);
        }
        None
    }

    fn stop_all_recorders(&self) {
        let drains: Vec<tokio::sync::oneshot::Sender<()>> = self
            .active_recorders
            .lock()
            .drain()
            .map(|(mid, (tx, _))| {
                self.close_live_assist_overlays(&mid);
                tx
            })
            .collect();
        for tx in drains {
            let _ = tx.send(());
        }
    }

    pub(super) fn meeting_recordings_dir(&self, meeting_id: &str) -> PathBuf {
        let base = std::env::var("HOME")
            .map(|h| PathBuf::from(h).join(".backtext-data").join("recordings"))
            .unwrap_or_else(|_| std::env::temp_dir().join("backtext-recordings"));
        base.join(meeting_id)
    }

    /// Spawns a persistent background dual-audio recording & live transcription task for `meeting_id`.
    /// Streams real-time audio levels every 500ms and flushes WAV chunks with natural sentence-pause detection.
    pub fn start_continuous_recorder_for_meeting(&self, meeting_id: &str) {
        self.stop_all_recorders();
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        let finished = Arc::new(AtomicBool::new(false));
        self.active_recorders
            .lock()
            .insert(meeting_id.to_string(), (stop_tx, finished.clone()));

        let ctrl = self.clone();
        let mid = meeting_id.to_string();
        let session_offset_secs = self
            .live_sessions
            .lock()
            .get(meeting_id)
            .map(|r| r.session_offset_ms / 1000)
            .unwrap_or(0);
        rt.spawn(async move {
            // Isolate each recording/resume session in its own subdir so WAV chunk files never collide
            let rec_dir = ctrl
                .meeting_recordings_dir(&mid)
                .join(format!("session_{}", Utc::now().timestamp_millis()));
            let _ = std::fs::create_dir_all(&rec_dir);
            let chunk_secs = ctrl
                .storage
                .get_ai_settings()
                .map(|s| s.stt_max_chunk_secs.clamp(6, 20) as u64)
                .unwrap_or(12);

            let mut session = match ctrl
                .sensors
                .start_dual_audio_stream(&rec_dir.display().to_string(), chunk_secs)
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    ctrl.events.publish(BacktextEvent::RecordingAudioLevel {
                        meeting_id: mid.clone(),
                        mic_level: 0.0,
                        system_level: 0.0,
                        mic_active: false,
                        system_active: false,
                        elapsed_secs: session_offset_secs,
                        stt_ready: false,
                        stt_status: "Audio-Aufnahme konnte nicht gestartet werden".into(),
                        warning: Some(err.to_string()),
                    });
                    ctrl.active_recorders.lock().remove(&mid);
                    finished.store(true, Ordering::Release);
                    return;
                }
            };

            let flush_waiters = ctrl.set_recorder_flush(&mid, session.flush_sender());
            let mut tick_idx: u64 = 0;
            let mut cached_stt = (false, String::new());
            let mut last_stt_error: Option<String> = None;

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        session.stop();
                        // Drain final flushed chunk if emitted during graceful shutdown
                        let _ = tokio::time::timeout(std::time::Duration::from_millis(3200), async {
                            while let Some(ev) = session.rx.recv().await {
                                if let DualAudioStreamEvent::Chunk { mic_wav_path, system_wav_path, .. } = ev {
                                    let _ = ctrl.process_recorded_audio_pair(&mid, mic_wav_path, system_wav_path, AudioTiming::Live).await;
                                }
                            }
                        }).await;
                        break;
                    }
                    maybe_ev = session.rx.recv() => {
                        let Some(ev) = maybe_ev else {
                            break;
                        };
                        match ev {
                            DualAudioStreamEvent::FlushDone => {
                                for waiter in flush_waiters.lock().drain(..) {
                                    let _ = waiter.send(());
                                }
                            }
                            DualAudioStreamEvent::Level {
                                mic_rms,
                                system_rms,
                                mic_active,
                                system_active,
                                elapsed_secs,
                                error,
                            } => {
                                if tick_idx.is_multiple_of(8) {
                                    if let Ok(ai_cfg) = ctrl.storage.get_ai_settings() {
                                        cached_stt = stt_readiness_status(&ai_cfg, ctrl.storage.secrets());
                                    }
                                }
                                tick_idx += 1;
                                ctrl.events.publish(BacktextEvent::RecordingAudioLevel {
                                    meeting_id: mid.clone(),
                                    mic_level: mic_rms,
                                    system_level: system_rms,
                                    mic_active,
                                    system_active,
                                    elapsed_secs: elapsed_secs.saturating_add(session_offset_secs),
                                    stt_ready: cached_stt.0,
                                    stt_status: cached_stt.1.clone(),
                                    warning: error.or_else(|| last_stt_error.clone()),
                                });
                            }
                            DualAudioStreamEvent::Chunk {
                                mic_wav_path,
                                system_wav_path,
                                ..
                            } => {
                                match ctrl
                                    .process_recorded_audio_pair(
                                        &mid,
                                        mic_wav_path,
                                        system_wav_path,
                                        AudioTiming::Live,
                                    )
                                    .await
                                {
                                    Ok(_) => {
                                        last_stt_error = None;
                                    }
                                    Err(err) => {
                                        last_stt_error = Some(format!("Transkription: {err}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            ctrl.active_recorders.lock().remove(&mid);
            finished.store(true, Ordering::Release);
        });
    }

    /// Captures a targeted macOS ScreenCaptureKit screenshot of the active meeting window
    /// (Teams Desktop, Teams Browser/PWA, Zoom, Meet, or frontmost presentation) during a live
    /// meeting, deduplicates via `ScreenShareDeduplicator`, runs Apple Vision OCR, and persists
    /// new Screen-Captures with accurate meeting timestamps.
    pub async fn capture_live_screenshare_if_changed(
        &self,
        meeting_id: &str,
        preferred_app: Option<&str>,
        force: bool,
    ) -> Result<bool> {
        const MAX_AUTO_SCREENSHARES_PER_MEETING: usize = 120;
        const MAX_MANUAL_SCREENSHARES_PER_MEETING: usize = 200;

        let last_dhash = if force {
            None
        } else {
            self.live_sessions
                .lock()
                .get(meeting_id)
                .and_then(|rt| rt.screenshare_dedup.last_saved_dhash())
        };

        let shot = self
            .sensors
            .capture_meeting_screenshot_ocr_with_dhash(true, preferred_app, force, last_dhash)
            .await?;
        if !shot.ok || (shot.image_data_url.is_none() && shot.ocr_text.trim().len() < 6) {
            tracing::debug!(
                "Live meeting screen capture skipped (meeting_id={meeting_id}, ok={}, has_img={}, ocr_len={})",
                shot.ok,
                shot.image_data_url.is_some(),
                shot.ocr_text.trim().len()
            );
            return Ok(false);
        }
        // Fail-closed Privacy Shield check on the shared window (protects against accidentally sharing 1Password etc.)
        let rules = self.storage.list_privacy_rules()?;
        let shield = self.storage.get_privacy_shield_settings()?;
        let share_app = shot.app_name.as_deref().unwrap_or("");
        let share_title = shot.window_title.as_deref().unwrap_or("");
        if !share_app.is_empty() || !share_title.is_empty() {
            let pre_candidate = RawContextCandidate {
                app_bundle_id: String::new(),
                app_name: share_app.to_string(),
                window_title: share_title.to_string(),
                browser_url: None,
                dwell_ms: 0,
                dhash_u64: shot.dhash_u64,
                visible_text: String::new(),
                extraction_method: ExtractionMethod::VisionOcr,
                is_private_browsing: false,
                is_secure_field_focused: false,
            };
            if let Some(reason) = check_privacy_gate_with_shield(&pre_candidate, &rules, &shield) {
                tracing::debug!(
                    "Live meeting screen capture blocked by Privacy Shield (meeting_id={meeting_id}): {reason}"
                );
                return Ok(false);
            }
        }
        // Uniform single-color slides can legitimately compute dHash == 0; derive a deterministic
        // non-zero fallback hash from OCR/title/image length so valid frames are never silently dropped.
        let effective_dhash = if shot.dhash_u64 != 0 {
            shot.dhash_u64
        } else {
            let mut h: u64 = 0xcbf29ce484222325;
            for b in shot
                .ocr_text
                .as_bytes()
                .iter()
                .chain(shot.window_title.as_deref().unwrap_or("").as_bytes())
                .chain(
                    shot.image_data_url
                        .as_deref()
                        .unwrap_or("")
                        .as_bytes()
                        .iter()
                        .take(512),
                )
            {
                h ^= *b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
            if h == 0 {
                1
            } else {
                h
            }
        };
        let effective_dhash_hex = if shot.dhash_u64 != 0 {
            shot.dhash_hex
        } else {
            format!("{effective_dhash:016x}")
        };

        let elapsed_ms = {
            let mut sessions = self.live_sessions.lock();
            let Some(rt) = sessions.get_mut(meeting_id) else {
                return Ok(false);
            };
            let max_frames = if force {
                MAX_MANUAL_SCREENSHARES_PER_MEETING
            } else {
                MAX_AUTO_SCREENSHARES_PER_MEETING
            };
            if rt.screenshare_saved_count >= max_frames {
                return Ok(false);
            }
            let wall_ms = (Utc::now() - rt.started_at).num_milliseconds().max(0) as u64;
            let real_elapsed_ms = rt.session_offset_ms.saturating_add(wall_ms);
            if !force
                && !rt.screenshare_dedup.should_capture_periodic_frame(
                    effective_dhash,
                    real_elapsed_ms,
                    6_000,
                )
            {
                return Ok(false);
            }
            rt.screenshare_saved_count += 1;
            real_elapsed_ms
        };

        let presenter_banner = shot
            .presenter_hint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                shot.ocr_text.lines().map(|l| l.trim()).find(|l| {
                    let low = l.to_lowercase();
                    l.len() >= 6
                        && l.len() <= 96
                        && (low.contains("teilt den bildschirm")
                            || low.contains("präsentiert")
                            || low.contains("is sharing")
                            || low.contains("is presenting"))
                })
            });

        let slide_title = pick_screenshare_slide_title(
            &shot.ocr_text,
            presenter_banner,
            shot.window_title.as_deref(),
        );

        let base_label =
            format_screenshare_source_label(shot.app_name.as_deref(), shot.window_title.as_deref());

        let source_label = match shot.share_mode.as_deref() {
            Some("local_window" | "local_display" | "local_active_window") => {
                format!("Eigene Freigabe — {base_label}")
            }
            Some("remote_share") => {
                if let Some(banner) = presenter_banner {
                    format!("Geteilter Bildschirm — {banner}")
                } else {
                    format!("Geteilter Bildschirm — {base_label}")
                }
            }
            _ => presenter_banner.map(str::to_string).unwrap_or(base_label),
        };

        let frame = ScreenShareFrame {
            id: format!("frame_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: meeting_id.to_string(),
            captured_at_ms: elapsed_ms,
            presenter_name: Some(source_label),
            dhash_hex: effective_dhash_hex,
            image_data_url: shot.image_data_url,
            ocr_text: shot.ocr_text,
            slide_title,
        };
        self.storage.insert_screenshare_frame(&frame)?;
        self.events
            .publish(BacktextEvent::ScreenShareCaptured(frame));
        Ok(true)
    }

    pub fn delete_screenshare_frame(
        &self,
        meeting_id: &str,
        frame_id: &str,
    ) -> Result<Option<MeetingDetail>> {
        let removed = self
            .storage
            .delete_screenshare_frame(meeting_id, frame_id)?;
        if removed {
            let mut sessions = self.live_sessions.lock();
            if let Some(rt) = sessions.get_mut(meeting_id) {
                rt.screenshare_saved_count = rt.screenshare_saved_count.saturating_sub(1);
            }
        }
        self.storage.get_meeting_detail(meeting_id)
    }

    pub(super) async fn process_recorded_audio_pair(
        &self,
        meeting_id: &str,
        mic_wav_path: Option<String>,
        system_wav_path: Option<String>,
        timing: AudioTiming,
    ) -> Result<usize> {
        let profile = self.storage.get_user_profile()?;
        let profile_lang = profile.preferred_output_language.as_code().to_string();
        let vocab = self.storage.list_vocabulary()?;
        let ai_settings = self.storage.get_ai_settings()?;
        let attendee_names: Vec<String> = self
            .storage
            .get_meeting_detail(meeting_id)?
            .map(|d| {
                d.meeting
                    .participants
                    .into_iter()
                    .map(|p| p.display_name)
                    .collect()
            })
            .unwrap_or_default();
        let vocab_prompt = build_stt_vocabulary_prompt(&profile, &vocab, &attendee_names);

        // The window on screen says nothing about who speaks in a file.
        let visual_speaker_hint = match timing {
            AudioTiming::Live => self
                .sensors
                .observe_active_window()
                .await
                .ok()
                .and_then(|w| w.detected_active_speaker_tile),
            AudioTiming::File { .. } => None,
        };

        // Preload both WAV tracks so we can suppress loudspeaker bleed from the mic track BEFORE STT
        // (a live piece without readable audio is skipped, in a file it would be a silent gap).
        let sys_loaded = match system_wav_path.map(PathBuf::from) {
            Some(path) => match (read_wav_and_spans(&path), timing) {
                (Ok(audio), _) => Some((path, audio)),
                (Err(_), AudioTiming::Live) => None,
                (Err(err), AudioTiming::File { .. }) => {
                    return Err(err.context("Ein Teil der Tonspur konnte nicht gelesen werden."))
                }
            },
            None => None,
        };
        let mic_loaded = mic_wav_path.as_ref().and_then(|p| {
            read_wav_and_spans(PathBuf::from(p))
                .ok()
                .map(|d| (PathBuf::from(p), d))
        });

        let mut added = 0usize;
        // Seed with recent System utterances + rolling Whisper tails for continuity across chunks
        let (mut system_utterance_texts, sys_tail_snapshot, mic_tail_snapshot) = {
            let sessions = self.live_sessions.lock();
            sessions
                .get(meeting_id)
                .map(|rt| {
                    (
                        rt.recent_system_texts.clone(),
                        rt.last_system_tail.clone(),
                        rt.last_mic_tail.clone(),
                    )
                })
                .unwrap_or_default()
        };

        // Helper to coalesce consecutive segments from the exact same speaker/channel cleanly.
        // Avoids chopping mid-sentence: once a segment passes ~360 chars or ~26s, wait until
        // the previous text finishes a sentence (`. ! ? …`) before starting a new citation anchor,
        // up to a hard safety ceiling of 820 chars / 55s.
        let coalesce_or_commit =
            |rt: &mut LiveMeetingRuntime, seg: TranscriptSegment| -> (TranscriptSegment, bool) {
                if let Some(prev) = rt.last_segment.as_mut() {
                    let gap_ms = seg.start_ms.saturating_sub(prev.end_ms);
                    let combined_chars = prev.text.chars().count() + seg.text.chars().count();
                    let combined_span_ms = seg.end_ms.saturating_sub(prev.start_ms);
                    let prev_ends_sentence = prev.text.trim_end().ends_with(['.', '!', '?', '…']);
                    let below_soft_cap = combined_chars <= 380 && combined_span_ms <= 26_000;
                    let continue_mid_sentence =
                        !prev_ends_sentence && combined_chars <= 820 && combined_span_ms <= 55_000;
                    if prev.speaker_label == seg.speaker_label
                        && prev.channel == seg.channel
                        && gap_ms <= 6_500
                        && (below_soft_cap || continue_mid_sentence)
                    {
                        prev.text = merge_utterance_text(&prev.text, &seg.text);
                        prev.end_ms = prev.end_ms.max(seg.end_ms);
                        return (prev.clone(), true);
                    }
                }
                rt.last_segment = Some(seg.clone());
                (seg, false)
            };

        // A failed system track must not cost the microphone track; it is reported at the end.
        let mut system_error = None;

        // 1. Always transcribe System Audio FIRST so we can deduplicate residual loudspeaker echo on the mic channel
        if let Some((sys_path, (sr, samples, spans))) = sys_loaded.as_ref() {
            let chunk_dur_ms =
                ((samples.len() as u64).saturating_mul(1000)) / ((*sr).max(1) as u64);

            // Always append raw system PCM into the continuous recording buffer (even quiet chunks)
            // so post-recording neural diarization (`speakrs` / CMVN) aligns 1:1 with utterance offsets.
            let chunk_audio_offset_ms = {
                let mut sessions = self.live_sessions.lock();
                let rt = sessions.entry(meeting_id.to_string()).or_insert_with(|| {
                    LiveMeetingRuntime::new(meeting_id, &profile.display_name, vec![], Utc::now())
                });
                let offset_ms = rt.sys_audio_cursor_ms;
                if *sr > 0 && !samples.is_empty() {
                    if rt.sys_pcm_full.is_empty() {
                        rt.sys_sample_rate = *sr;
                    }
                    if rt.sys_sample_rate == *sr
                        && rt.sys_pcm_full.len() + samples.len() <= MAX_FULL_DIARIZATION_SAMPLES
                    {
                        rt.sys_pcm_full.extend_from_slice(samples);
                        rt.sys_audio_cursor_ms = ((rt.sys_pcm_full.len() as u64)
                            .saturating_mul(1000))
                            / (rt.sys_sample_rate.max(1) as u64);
                    }
                }
                offset_ms
            };

            if !spans.is_empty() {
                let (chunk_vp, chunk_vp_model) = extract_best_voiceprint_256(samples, *sr, false);
                let sys_prompt = build_rolling_stt_prompt(&vocab_prompt, &sys_tail_snapshot);
                let transcribed = self
                    .transcribe_system_wav(
                        sys_path,
                        &sys_prompt,
                        &profile_lang,
                        &ai_settings,
                        timing,
                    )
                    .await;
                let mut utterances = match (transcribed, timing) {
                    (Ok(utterances), _) => utterances,
                    (Err(err), AudioTiming::File { .. }) => return Err(err),
                    (Err(err), AudioTiming::Live) => {
                        system_error = Some(err);
                        Vec::new()
                    }
                };
                self.correct_transcribed_misspellings(&mut utterances, &vocab);

                let chunk_base_ms = {
                    let mut sessions = self.live_sessions.lock();
                    let rt = sessions.entry(meeting_id.to_string()).or_insert_with(|| {
                        LiveMeetingRuntime::new(
                            meeting_id,
                            &profile.display_name,
                            vec![],
                            Utc::now(),
                        )
                    });
                    rt.attribution.begin_audio_chunk();
                    timing.chunk_base_ms(rt, chunk_dur_ms)
                };

                for utt in utterances {
                    if !utt.text.trim().is_empty() {
                        system_utterance_texts.push(utt.text.clone());
                    }
                    let (seg_vp, seg_vp_model) = extract_best_voiceprint_for_window(
                        samples,
                        *sr,
                        utt.start_ms,
                        utt.end_ms,
                        false,
                    )
                    .unwrap_or_else(|| (chunk_vp.clone(), chunk_vp_model));

                    let mut sessions = self.live_sessions.lock();
                    let rt = sessions.entry(meeting_id.to_string()).or_insert_with(|| {
                        LiveMeetingRuntime::new(
                            meeting_id,
                            &profile.display_name,
                            vec![],
                            Utc::now(),
                        )
                    });
                    if !utt.text.trim().is_empty() {
                        rt.recent_system_texts.push(utt.text.clone());
                        if rt.recent_system_texts.len() > 5 {
                            let excess = rt.recent_system_texts.len() - 5;
                            rt.recent_system_texts.drain(0..excess);
                        }
                        append_rolling_tail(&mut rt.last_system_tail, &utt.text);
                    }

                    let start_ms = chunk_base_ms + utt.start_ms;
                    let end_ms = chunk_base_ms + utt.end_ms.max(utt.start_ms + 800);
                    rt.elapsed_ms = rt.elapsed_ms.max(end_ms);

                    if !utt.text.trim().is_empty() {
                        let audio_start = chunk_audio_offset_ms + utt.start_ms;
                        let audio_end = chunk_audio_offset_ms + utt.end_ms.max(utt.start_ms + 400);
                        rt.raw_system_utterances.push(RawSystemUtterance {
                            audio_start_ms: audio_start,
                            audio_end_ms: audio_end,
                            wall_start_ms: start_ms,
                            wall_end_ms: end_ms,
                            text: utt.text.clone(),
                            confidence: utt.confidence,
                            visual_hint: visual_speaker_hint.clone(),
                            voiceprint: seg_vp.clone(),
                            voiceprint_model: seg_vp_model.to_string(),
                        });
                    }

                    let hint = utt
                        .speaker_hint
                        .as_deref()
                        .or(visual_speaker_hint.as_deref());
                    let (seg, participant) = rt.attribution.attribute_segment_with_model(
                        &self.storage,
                        AudioChannel::System,
                        start_ms,
                        end_ms,
                        &utt.text,
                        &seg_vp,
                        seg_vp_model,
                        hint,
                    )?;
                    let cluster_centroid = rt
                        .attribution
                        .cluster_centroid_with_model_for_label(&participant.speaker_label);
                    let (final_seg, is_update) = coalesce_or_commit(rt, seg);
                    drop(sessions);

                    if !self.storage.insert_transcript_segment(&final_seg)? {
                        // The meeting was deleted while this piece was being transcribed.
                        return Ok(added);
                    }
                    self.match_live_cheat_sheet(&final_seg);
                    if is_update {
                        self.events
                            .publish(BacktextEvent::TranscriptSegmentUpdated(final_seg));
                    } else {
                        self.events
                            .publish(BacktextEvent::TranscriptSegmentAdded(final_seg));
                    }
                    added += 1;
                    if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                        upsert_participant_vec(
                            &mut detail.meeting.participants,
                            participant.clone(),
                        );
                        self.storage.update_meeting(&detail.meeting)?;
                        if let Some((ref cent, ref cent_model)) = cluster_centroid {
                            let _ = self.storage.save_meeting_participant_voiceprint_with_model(
                                meeting_id,
                                &participant.speaker_label,
                                cent,
                                cent_model,
                            );
                        }
                        self.events.publish(BacktextEvent::ParticipantUpdated {
                            meeting_id: meeting_id.to_string(),
                            participant,
                        });
                    }
                }
            }
        }

        // 2. Transcribe Microphone channel AFTER Layer 2 Dual-Channel Echo Gate & Layer 3 Post-STT Echo Dedup
        if let Some((mic_path, (sr, mic_samples, mic_spans))) = mic_loaded {
            if !mic_spans.is_empty() {
                let mut temp_clean_path: Option<PathBuf> = None;
                let (effective_wav_path, effective_samples, should_transcribe_mic) =
                    if let Some((_, (_, sys_samples, _))) = sys_loaded.as_ref() {
                        if !sys_samples.is_empty() {
                            let (cleaned, has_self_speech) =
                                suppress_speaker_echo_in_mic(&mic_samples, sys_samples, sr);
                            if !has_self_speech {
                                // Entire mic chunk was loudspeaker bleed -> skip STT completely (cuts heat & kills false "Ich"!)
                                (mic_path.clone(), cleaned, false)
                            } else {
                                let clean_p = mic_path.with_extension("clean.wav");
                                if write_wav_pcm16(&clean_p, sr, &cleaned).is_ok() {
                                    temp_clean_path = Some(clean_p.clone());
                                    (clean_p, cleaned, true)
                                } else {
                                    (mic_path.clone(), mic_samples, true)
                                }
                            }
                        } else {
                            (mic_path.clone(), mic_samples, true)
                        }
                    } else {
                        (mic_path.clone(), mic_samples, true)
                    };

                if should_transcribe_mic {
                    let (chunk_vp, chunk_vp_model) =
                        extract_best_voiceprint_256(&effective_samples, sr, false);
                    let mic_prompt = build_rolling_stt_prompt(&vocab_prompt, &mic_tail_snapshot);
                    let utterances = transcribe_wav_file(
                        self.ai.http_client(),
                        &effective_wav_path,
                        &mic_prompt,
                        &profile_lang,
                        &ai_settings,
                        self.storage.secrets(),
                    )
                    .await;
                    if let Some(p) = temp_clean_path {
                        let _ = std::fs::remove_file(p);
                    }
                    let mut utterances = utterances?;
                    self.correct_transcribed_misspellings(&mut utterances, &vocab);

                    let chunk_dur_ms = ((effective_samples.len() as u64).saturating_mul(1000))
                        / (sr.max(1) as u64);
                    let chunk_base_ms = {
                        let mut sessions = self.live_sessions.lock();
                        let rt = sessions.entry(meeting_id.to_string()).or_insert_with(|| {
                            LiveMeetingRuntime::new(
                                meeting_id,
                                &profile.display_name,
                                vec![],
                                Utc::now(),
                            )
                        });
                        timing.chunk_base_ms(rt, chunk_dur_ms)
                    };

                    for utt in utterances {
                        // Layer 3: Drop residual loudspeaker bleed duplicated from System Audio (current or previous chunk)
                        if is_echo_duplicate_of_system(&utt.text, &system_utterance_texts) {
                            continue;
                        }
                        let (seg_vp, seg_vp_model) = extract_best_voiceprint_for_window(
                            &effective_samples,
                            sr,
                            utt.start_ms,
                            utt.end_ms,
                            false,
                        )
                        .unwrap_or_else(|| (chunk_vp.clone(), chunk_vp_model));

                        let mut sessions = self.live_sessions.lock();
                        let rt = sessions.entry(meeting_id.to_string()).or_insert_with(|| {
                            LiveMeetingRuntime::new(
                                meeting_id,
                                &profile.display_name,
                                vec![],
                                Utc::now(),
                            )
                        });
                        append_rolling_tail(&mut rt.last_mic_tail, &utt.text);

                        let start_ms = chunk_base_ms + utt.start_ms;
                        let end_ms = chunk_base_ms + utt.end_ms.max(utt.start_ms + 800);
                        rt.elapsed_ms = rt.elapsed_ms.max(end_ms);

                        let hint = utt
                            .speaker_hint
                            .as_deref()
                            .or(visual_speaker_hint.as_deref());
                        let (seg, participant) = rt.attribution.attribute_segment_with_model(
                            &self.storage,
                            AudioChannel::Microphone,
                            start_ms,
                            end_ms,
                            &utt.text,
                            &seg_vp,
                            seg_vp_model,
                            hint,
                        )?;
                        let remote_side_heard = !rt.raw_system_utterances.is_empty();
                        let (final_seg, is_update) = coalesce_or_commit(rt, seg);
                        drop(sessions);

                        if !self.storage.insert_transcript_segment(&final_seg)? {
                            // The meeting was deleted while this piece was being transcribed.
                            return Ok(added);
                        }
                        // On site everyone speaks into the microphone, so questions arrive there.
                        if !remote_side_heard {
                            self.match_live_cheat_sheet(&final_seg);
                        }
                        if is_update {
                            self.events
                                .publish(BacktextEvent::TranscriptSegmentUpdated(final_seg));
                        } else {
                            self.events
                                .publish(BacktextEvent::TranscriptSegmentAdded(final_seg));
                        }
                        added += 1;
                        if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                            upsert_participant_vec(
                                &mut detail.meeting.participants,
                                participant.clone(),
                            );
                            self.storage.update_meeting(&detail.meeting)?;
                            self.events.publish(BacktextEvent::ParticipantUpdated {
                                meeting_id: meeting_id.to_string(),
                                participant,
                            });
                        }
                    }
                } else if let Some(p) = temp_clean_path {
                    let _ = std::fs::remove_file(p);
                }
            }
        }

        match system_error {
            Some(err) => Err(err),
            None => Ok(added),
        }
    }

    pub(super) async fn transcribe_system_wav(
        &self,
        wav_path: &std::path::Path,
        prompt: &str,
        profile_lang: &str,
        ai_settings: &AiProviderSettings,
        timing: AudioTiming,
    ) -> Result<Vec<backtext_ai::TranscribedUtterance>> {
        #[cfg(test)]
        {
            let fake = self.import_fakes.lock().stt.clone();
            if let Some(fake) = fake {
                return fake(wav_path.to_path_buf()).await;
            }
        }
        let http = self.ai.http_client();
        let vault = self.storage.secrets();
        match timing {
            AudioTiming::Live => {
                transcribe_wav_file(http, wav_path, prompt, profile_lang, ai_settings, vault).await
            }
            // A failed engine must not look like a part without speech.
            AudioTiming::File { .. } => {
                transcribe_wav_file_strict(http, wav_path, prompt, profile_lang, ai_settings, vault)
                    .await
            }
        }
    }

    /// Records a single dual-channel audio turn (Mic + ScreenCaptureKit System Audio),
    /// extracts 256-dim acoustic MFCC/pitch voiceprints, runs configured STT,
    /// and attributes speakers into the live meeting transcript.
    pub async fn capture_real_dual_audio_turn(
        &self,
        meeting_id: &str,
        duration_secs: u64,
    ) -> Result<MeetingDetail> {
        let chunk_dir =
            std::env::temp_dir().join(format!("backtext_chunk_{}", uuid::Uuid::new_v4().simple()));
        let capture = self
            .sensors
            .record_dual_audio_chunk(&chunk_dir.display().to_string(), duration_secs.clamp(3, 15))
            .await?;

        let _ = self
            .process_recorded_audio_pair(
                meeting_id,
                capture.mic_wav_path,
                capture.system_wav_path,
                AudioTiming::Live,
            )
            .await;

        let _ = std::fs::remove_dir_all(&chunk_dir);
        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))
    }

    /// Feeds a realistic multi-modal simulation step (Mic Self, Voiceprint Recognition,
    /// Visual Active-Speaker Recognition, and Screen-Share OCR Slide).
    pub fn simulate_live_meeting_activity(&self, meeting_id: &str) -> Result<MeetingDetail> {
        let profile = self.storage.get_user_profile()?;
        let mut sessions = self.live_sessions.lock();
        let rt = sessions.entry(meeting_id.to_string()).or_insert_with(|| {
            LiveMeetingRuntime::new(
                meeting_id,
                &profile.display_name,
                vec![("Clara Novak".into(), "clara.novak@velox-ai.com".into())],
                Utc::now(),
            )
        });

        let step = rt.sim_step % 4;
        rt.sim_step += 1;
        let start_ms = rt.elapsed_ms + 2_000;
        let end_ms = start_ms + 14_000;
        rt.elapsed_ms = end_ms;

        let (channel, text, emb, visual_hint, maybe_slide) = match step {
            0 => (
                AudioChannel::Microphone,
                "Willkommen! Lass uns kurz auf die Live-Integration unseres MCP-Servers mit deinen Coding-Agenten schauen.",
                vec![0.0; EMBEDDING_DIM],
                None,
                None,
            ),
            1 => (
                AudioChannel::System,
                "Sehr gerne! Ich teile kurz meinen Bildschirm mit den Messwerten aus Cursor: Wenn get_live_context aktiv ist, sparen wir uns jedes manuelle Kopieren von Tickets und Meeting-Notizen.",
                embed_text_local_256("voiceprint::clara_novak_clear_mezzo_en_de_210hz"),
                None,
                Some((
                    0x91A2_F00D_77CC_1011_u64,
                    "Cursor + backtext MCP Workflow",
                    vec![
                        "Zero-Prompt Backstory: Agent liest aktive Episode & letztes Meeting automatisch".to_string(),
                        "Durchschnittliche Zeitersparnis pro Feature-Ticket: ~11 Minuten".to_string(),
                        "Datenschutz: API-Keys & 1Password wurden zu 100% lokal herausgefiltert".to_string(),
                    ],
                    Some("Clara Novak".to_string()),
                )),
            ),
            2 => (
                AudioChannel::System,
                "Und von meiner Seite aus dem Security-Team: Super, dass wir über das Audit-Log jederzeit sehen, welcher Client auf Transkripte zugreift. Ich schicke bis Freitag die Freigabe-Checkliste.",
                embed_text_local_256("voiceprint::jan_berger_new_security_lead_140hz"),
                Some("Jan Berger"),
                None,
            ),
            _ => (
                AudioChannel::Microphone,
                "Klasse, danke euch beiden! Ich übernehme bis morgen die erweiterte `/agent-handoff` Recipe-Vorlage und stelle das Update bereit.",
                vec![0.0; EMBEDDING_DIM],
                None,
                Some((
                    0x22EE_8811_00AA_55FF_u64,
                    "Vereinbarte Roadmap & Rollout",
                    vec![
                        "Luka: /agent-handoff Recipe mit Clipboard-Filter bis morgen ausrollen".to_string(),
                        "Jan Berger: Security-Freigabe-Checkliste bis Freitag senden".to_string(),
                        "Clara Novak: Multi-Meeting-Test über 10 Kunden-Calls starten".to_string(),
                    ],
                    Some("Clara Novak".to_string()),
                )),
            ),
        };

        if let Some((dhash, slide_title, ocr_lines, presenter)) = maybe_slide {
            let _ = rt.screenshare_dedup.should_capture_frame(dhash, start_ms);
            if rt
                .screenshare_dedup
                .should_capture_frame(dhash, start_ms + 1_800)
            {
                let frame = ScreenShareDeduplicator::build_screenshare_frame(
                    meeting_id,
                    start_ms + 1_800,
                    presenter,
                    dhash,
                    slide_title,
                    &ocr_lines,
                );
                self.storage.insert_screenshare_frame(&frame)?;
                self.events
                    .publish(BacktextEvent::ScreenShareCaptured(frame));
            }
        }

        let (seg, participant) = rt.attribution.attribute_segment(
            &self.storage,
            channel,
            start_ms,
            end_ms,
            text,
            &emb,
            visual_hint,
        )?;
        if let Some(vh) = visual_hint {
            let (_, promoted_part) = rt.attribution.attribute_segment(
                &self.storage,
                channel,
                end_ms,
                end_ms + 100,
                text,
                &emb,
                Some(vh),
            )?;
            let mut seg_final = seg;
            seg_final.speaker_name = promoted_part.display_name.clone();
            seg_final.person_id = promoted_part.person_id.clone();
            self.storage.insert_transcript_segment(&seg_final)?;
            if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                upsert_participant_vec(&mut detail.meeting.participants, promoted_part);
                self.storage.update_meeting(&detail.meeting)?;
            }
        } else {
            self.storage.insert_transcript_segment(&seg)?;
            if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
                upsert_participant_vec(&mut detail.meeting.participants, participant);
                self.storage.update_meeting(&detail.meeting)?;
            }
        }

        drop(sessions);
        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found"))
    }

    pub async fn stop_and_summarize_meeting(&self, meeting_id: &str) -> Result<MeetingDetail> {
        self.stop_and_summarize_meeting_internal(meeting_id, true)
            .await
    }

    pub async fn stop_and_summarize_meeting_internal(
        &self,
        meeting_id: &str,
        manual: bool,
    ) -> Result<MeetingDetail> {
        // Stop continuous audio stream and wait for the final flushed chunk to finish transcribing
        if let Some(done_flag) = self.stop_recorder_for_meeting(meeting_id) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(3_800);
            while !done_flag.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            }
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        self.release_stt_servers().await;

        let finished_runtime = self.live_sessions.lock().remove(meeting_id);
        if let Some(rt) = finished_runtime {
            self.diarize_finished_audio(meeting_id, rt, Arc::default())
                .await;
        }

        if let Some(mut detail) = self.storage.get_meeting_detail(meeting_id)? {
            detail.meeting.status = MeetingStatus::Completed;
            detail.meeting.ended_at = Some(Utc::now());
            self.storage.update_meeting(&detail.meeting)?;
        }

        {
            let mut status = self.capture_status.lock();
            *status = CaptureStatus::Active;
            if manual {
                *self.pending_call_decline.lock() = true;
            }
        }
        self.events
            .publish(BacktextEvent::CaptureStatusChanged(CaptureStatus::Active));

        // The recording is already stopped & persisted as Completed above, so cancellation leaves the meeting intact.
        self.polish_and_summarize(meeting_id).await?;

        self.storage
            .get_meeting_detail(meeting_id)?
            .ok_or_else(|| anyhow::anyhow!("Meeting not found after summary"))
    }

    /// Frees the warm local Metal STT server once live transcription ends. A running file import
    /// still needs it; afterwards the daemon's idle reaper stops it.
    async fn release_stt_servers(&self) {
        if self.get_media_import().is_none() {
            stop_whisper_server().await;
            stop_crispasr_server().await;
        }
    }

    /// Recording-wide neural speaker diarization (`speakrs` CoreML/CPU -> CMVN fallback).
    /// Runs BEFORE optional LLM transcript correction and AI summarization!
    /// Keeps running when the future is dropped; setting `stopped` to true makes it write nothing.
    pub(super) async fn diarize_finished_audio(
        &self,
        meeting_id: &str,
        rt: LiveMeetingRuntime,
        stopped: Arc<Mutex<bool>>,
    ) {
        if rt.raw_system_utterances.len() < 2
            || rt.sys_pcm_full.len() < (rt.sys_sample_rate as usize * 2)
        {
            return;
        }
        let storage_clone = self.storage.clone();
        let rec_dir = self.meeting_recordings_dir(meeting_id);
        let mid = meeting_id.to_string();
        #[cfg(test)]
        let fake = self.import_fakes.lock().diarization.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let run = move || {
                finalize_recording_wide_diarization(
                    &storage_clone,
                    &rec_dir,
                    &mid,
                    rt,
                    false,
                    &stopped,
                )
            };
            #[cfg(test)]
            if let Some(fake) = fake {
                fake(Box::new(|| drop(run())));
                return Ok(0);
            }
            run()
        })
        .await;
        let tel = self.get_telemetry();
        self.events
            .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
    }

    /// Optional provider-agnostic LLM Transcript Polish + AI Summary (both cancellable via cancel_ai_run).
    pub(super) async fn polish_and_summarize(&self, meeting_id: &str) -> Result<()> {
        #[cfg(test)]
        if self.import_fakes.lock().summary_fails {
            anyhow::bail!("summary failed");
        }
        let (_ai_guard, mut cancel_rx) = self.register_ai_run(&format!("meeting:{meeting_id}"));
        let ai_settings = self.storage.get_ai_settings().unwrap_or_default();
        let mut cancelled_by_user = false;
        if ai_settings.llm_transcript_polish {
            let polish_fut = self.ai.polish_meeting_transcript(&self.storage, meeting_id);
            tokio::select! {
                biased;
                _ = Self::wait_for_ai_cancel(&mut cancel_rx) => {
                    cancelled_by_user = true;
                }
                polish_res = polish_fut => {
                    match polish_res {
                        Ok(updated) if updated > 0 => {
                            tracing::info!(
                                "LLM transcript polish refined {updated} segments for meeting {meeting_id}"
                            );
                        }
                        Ok(_) => {}
                        Err(e) => {
                            tracing::warn!("LLM transcript polish skipped for {meeting_id}: {e}");
                        }
                    }
                }
            }
        }

        if !cancelled_by_user {
            let summary_fut = self.ai.enhance_meeting_summary(&self.storage, meeting_id);
            tokio::select! {
                biased;
                _ = Self::wait_for_ai_cancel(&mut cancel_rx) => {
                    tracing::info!("AI summary generation cancelled by user for meeting {meeting_id}");
                }
                summary_res = summary_fut => {
                    let res = summary_res?;
                    self.events.publish(BacktextEvent::MeetingSummarized {
                        meeting_id: meeting_id.to_string(),
                        executive_summary: res.executive_summary,
                        updated_title: Some(res.title),
                    });
                }
            }
        }
        Ok(())
    }

    /// Stops a running recording and moves the meeting into the trash.
    pub fn delete_meeting(&self, meeting_id: &str) -> Result<Option<TrashItem>> {
        let was_importing = self.stop_import_of_meeting(meeting_id);
        self.stop_recorder_for_meeting(meeting_id);
        self.live_sessions.lock().remove(meeting_id);
        let was_active = {
            let mut status = self.capture_status.lock();
            let was_active = matches!(
                &*status,
                CaptureStatus::RecordingMeeting { meeting_id: active_id, .. } if active_id == meeting_id
            );
            if was_active {
                *status = CaptureStatus::Active;
                // Discarding a running recording means: do not record this call.
                *self.pending_call_decline.lock() = true;
            }
            was_active
        };
        if was_active {
            self.events
                .publish(BacktextEvent::CaptureStatusChanged(CaptureStatus::Active));
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                let ctrl = self.clone();
                rt.spawn(async move { ctrl.release_stt_servers().await });
            }
        }
        // An import without transcript and notes leaves nothing worth restoring.
        if was_importing && self.remove_empty_import_meeting(meeting_id)? {
            return Ok(None);
        }
        self.storage.trash_meeting(meeting_id)
    }

    /// Deletes one trash item or the whole trash for good, including recorded audio.
    pub fn delete_trash(&self, id: Option<&str>) -> Result<()> {
        let removed = self.storage.delete_trash(id)?;
        self.remove_trashed_recordings(&removed);
        Ok(())
    }

    /// Daily housekeeping: trash items and replaced databases are kept for 30 days.
    pub fn purge_expired_trash(&self) -> Result<()> {
        let removed = self.storage.purge_expired_trash()?;
        self.remove_trashed_recordings(&removed);
        self.storage.purge_replaced_database();
        Ok(())
    }

    fn remove_trashed_recordings(&self, removed: &[TrashItem]) {
        for item in removed.iter().filter(|item| item.kind == "meeting") {
            self.remove_recordings(&item.item_id);
        }
    }

    pub(super) fn remove_recordings(&self, meeting_id: &str) {
        let rec_dir = self.meeting_recordings_dir(meeting_id);
        if rec_dir.exists() {
            std::thread::spawn(move || {
                let _ = std::fs::remove_dir_all(&rec_dir);
            });
        }
    }

    pub async fn enhance_meeting(&self, meeting_id: &str) -> Result<EnhancedMeetingResult> {
        let (_ai_guard, mut cancel_rx) = self.register_ai_run(&format!("meeting:{meeting_id}"));
        let enhance_fut = self.ai.enhance_meeting_summary(&self.storage, meeting_id);
        let res = tokio::select! {
            biased;
            _ = Self::wait_for_ai_cancel(&mut cancel_rx) => {
                tracing::info!("enhance_meeting cancelled by user for meeting {meeting_id}");
                anyhow::bail!("{}", super::AI_RUN_CANCELLED_ERR);
            }
            out = enhance_fut => out?,
        };
        self.events.publish(BacktextEvent::MeetingSummarized {
            meeting_id: meeting_id.to_string(),
            executive_summary: res.executive_summary.clone(),
            updated_title: Some(res.title.clone()),
        });
        Ok(res)
    }
}

pub(super) fn upsert_participant_vec(list: &mut Vec<MeetingParticipant>, next: MeetingParticipant) {
    if let Some(existing) = list
        .iter_mut()
        .find(|p| p.speaker_label == next.speaker_label)
    {
        let keep_existing_identity = matches!(
            existing.identification_source,
            IdentificationSource::Manual
                | IdentificationSource::Voiceprint
                | IdentificationSource::CalendarPrior
                | IdentificationSource::VisualActiveSpeaker
        ) && next.identification_source
            == IdentificationSource::UnidentifiedCluster;

        if keep_existing_identity {
            existing.talk_time_ms = existing.talk_time_ms.max(next.talk_time_ms);
            existing.confidence = existing.confidence.max(next.confidence);
        } else {
            let prev_talk = existing.talk_time_ms;
            *existing = next;
            existing.talk_time_ms = existing.talk_time_ms.max(prev_talk);
        }
    } else {
        list.push(next);
    }
}

pub(super) fn tokenize_echo_words(text: &str) -> std::collections::HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| w.to_string())
        .collect()
}

/// Layer 3 Post-STT Echo Deduplicator: detects when a Microphone utterance in the same
/// chunk is a loudspeaker echo duplicate of a System Audio utterance (token overlap >= 0.55).
pub(super) fn is_echo_duplicate_of_system(mic_text: &str, system_texts: &[String]) -> bool {
    if system_texts.is_empty() {
        return false;
    }
    let mic_tokens = tokenize_echo_words(mic_text);
    if mic_tokens.is_empty() {
        return false;
    }
    for sys_text in system_texts {
        let sys_tokens = tokenize_echo_words(sys_text);
        if sys_tokens.is_empty() {
            continue;
        }
        let overlap = mic_tokens.intersection(&sys_tokens).count();
        let min_len = mic_tokens.len().min(sys_tokens.len());
        let union_len = mic_tokens.union(&sys_tokens).count();
        let containment = overlap as f32 / min_len.max(1) as f32;
        let jaccard = overlap as f32 / union_len.max(1) as f32;
        if jaccard >= 0.55 || (min_len >= 2 && containment >= 0.70) {
            return true;
        }
    }
    false
}

/// Rebuilds [`RawSystemUtterance`] entries from post-recording OpenRouter Nemotron 3.5 Transcribe
/// output, re-extracting neural/DSP voiceprint windows over the continuous PCM buffer and carrying
/// forward overlapping visual active-speaker hints from live capture.
#[cfg(test)]
pub(super) fn rebuild_raw_system_utterances_from_post_stt(
    sys_pcm: &[f32],
    sample_rate: u32,
    session_offset_ms: u64,
    prior_raw: &[RawSystemUtterance],
    refined: Vec<TranscribedUtterance>,
) -> Vec<RawSystemUtterance> {
    let mut out = Vec::with_capacity(refined.len());
    for utt in refined {
        let text = utt.text.trim();
        if text.is_empty() {
            continue;
        }
        let audio_start = utt.start_ms;
        let audio_end = utt.end_ms.max(audio_start + 350);
        let (vp, vp_model) =
            extract_best_voiceprint_for_window(sys_pcm, sample_rate, audio_start, audio_end, false)
                .unwrap_or_else(|| (Vec::new(), VOICEPRINT_MODEL_DSP));

        // Carry forward visual active-speaker hint from whichever live utterance overlapped most
        let visual_hint = prior_raw
            .iter()
            .filter_map(|p| {
                let hint = p.visual_hint.as_ref()?;
                let ov_start = audio_start.max(p.audio_start_ms);
                let ov_end = audio_end.min(p.audio_end_ms);
                if ov_end > ov_start {
                    Some((ov_end - ov_start, hint.clone()))
                } else {
                    None
                }
            })
            .max_by_key(|(ov, _)| *ov)
            .map(|(_, h)| h);

        out.push(RawSystemUtterance {
            audio_start_ms: audio_start,
            audio_end_ms: audio_end,
            wall_start_ms: session_offset_ms.saturating_add(audio_start),
            wall_end_ms: session_offset_ms.saturating_add(audio_end),
            text: text.to_string(),
            confidence: utt.confidence,
            visual_hint,
            voiceprint: vp,
            voiceprint_model: vp_model.to_string(),
        });
    }
    out
}

pub(super) fn finalize_recording_wide_diarization(
    storage: &StorageEngine,
    rec_dir: &std::path::Path,
    meeting_id: &str,
    rt: LiveMeetingRuntime,
    force_rewrite: bool,
    stopped: &Mutex<bool>,
) -> Result<usize> {
    let min_utts = if force_rewrite { 1 } else { 2 };
    if rt.raw_system_utterances.len() < min_utts || rt.sys_pcm_full.is_empty() {
        return Ok(0);
    }

    let windows: Vec<DiarizationWindow> = rt
        .raw_system_utterances
        .iter()
        .map(|u| DiarizationWindow {
            audio_start_ms: u.audio_start_ms,
            audio_end_ms: u.audio_end_ms,
        })
        .collect();

    // 1. Primary: Native in-process `speakrs` v0.8.1 (CoreML on macOS, native Rust CPU elsewhere)
    //    Produces BOTH exact speaker turns AND genuine 256-dim WeSpeaker ResNet34 neural centroids!
    let mut used_neural = false;
    let mut neural_centroids: HashMap<usize, Vec<f32>> = HashMap::new();
    let mut neural_assignments: Option<Vec<usize>> = None;

    if let Ok(diar_out) =
        run_inprocess_neural_diarization(&rt.sys_pcm_full, rt.sys_sample_rate, !cfg!(test))
    {
        if !diar_out.turns.is_empty() {
            let (assigned, ordered_raw_ids) =
                assign_windows_to_turns_with_ids(&windows, &diar_out.turns);
            for (spk_idx, raw_id) in ordered_raw_ids.iter().enumerate() {
                if let Some(cent) = diar_out.centroids.get(raw_id) {
                    neural_centroids.insert(spk_idx, cent.clone());
                }
            }
            used_neural = true;
            neural_assignments = Some(assigned);
        }
    }

    // 2. Secondary: external `speakrs` CLI fallback if present and in-process was unavailable
    if neural_assignments.is_none() {
        let _ = std::fs::create_dir_all(rec_dir);
        let full_wav = rec_dir.join("system_full.wav");
        if write_wav_pcm16(&full_wav, rt.sys_sample_rate, &rt.sys_pcm_full).is_ok() {
            let res = run_speakrs_diarization(&full_wav);
            // Privacy: remove full temporary audio immediately after diarization completes
            let _ = std::fs::remove_file(&full_wav);
            if let Ok(turns) = res {
                if !turns.is_empty() {
                    used_neural = true;
                    neural_assignments = Some(assign_windows_to_turns_with_ids(&windows, &turns).0);
                }
            }
        }
    }

    let mut speaker_indices: Vec<usize> = if let Some(assigned) = neural_assignments {
        assigned
    } else {
        let max_speakers = if rt.calendar_attendees.len() == 1 {
            1usize
        } else {
            6usize
        };
        recluster_windows_session_normalized(
            &rt.sys_pcm_full,
            rt.sys_sample_rate,
            &windows,
            max_speakers,
        )
    };

    if speaker_indices.len() != rt.raw_system_utterances.len() {
        return Ok(0);
    }

    let mut num_speakers = speaker_indices
        .iter()
        .copied()
        .max()
        .map(|m| m + 1)
        .unwrap_or(1);
    let cal_emails: Vec<String> = rt
        .calendar_attendees
        .iter()
        .map(|(_, email)| email.clone())
        .collect();

    // Post-clustering conservative merge guard: if two clusters share a very similar voiceprint
    // centroid (e.g. same speaker shifted by room/mic acoustics), merge them before attribution.
    if num_speakers > 1 {
        let mut cluster_centroids: Vec<Option<(Vec<f32>, &'static str, f32)>> =
            vec![None; num_speakers];
        for (spk_idx, slot) in cluster_centroids.iter_mut().enumerate() {
            if let Some(nc) = neural_centroids.get(&spk_idx) {
                let mut v = nc.clone();
                l2_normalize(&mut v);
                *slot = Some((v, VOICEPRINT_MODEL_NEURAL, 10.0));
                continue;
            }
            let mut n_sum = vec![0.0f32; EMBEDDING_DIM];
            let mut n_w = 0.0f32;
            let mut d_sum = vec![0.0f32; EMBEDDING_DIM];
            let mut d_w = 0.0f32;
            for (utt, &assigned_idx) in rt.raw_system_utterances.iter().zip(speaker_indices.iter())
            {
                if assigned_idx != spk_idx || utt.voiceprint.len() != EMBEDDING_DIM {
                    continue;
                }
                let norm_sq: f32 = utt.voiceprint.iter().map(|x| x * x).sum();
                if norm_sq <= 0.05 {
                    continue;
                }
                let dur = utt.wall_end_ms.saturating_sub(utt.wall_start_ms).max(400);
                let w = (dur as f32 / 1000.0).clamp(0.5, 10.0);
                if normalize_voiceprint_model(&utt.voiceprint_model) == VOICEPRINT_MODEL_NEURAL {
                    n_w += w;
                    for (c, &val) in n_sum.iter_mut().zip(utt.voiceprint.iter()) {
                        *c += val * w;
                    }
                } else {
                    d_w += w;
                    for (c, &val) in d_sum.iter_mut().zip(utt.voiceprint.iter()) {
                        *c += val * w;
                    }
                }
            }
            if n_w > 0.0 {
                l2_normalize(&mut n_sum);
                *slot = Some((n_sum, VOICEPRINT_MODEL_NEURAL, n_w));
            } else if d_w > 0.0 {
                l2_normalize(&mut d_sum);
                *slot = Some((d_sum, VOICEPRINT_MODEL_DSP, d_w));
            }
        }

        let mut parent: Vec<usize> = (0..num_speakers).collect();
        fn find_root(parent: &mut [usize], mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }
        for i in 0..num_speakers {
            for j in (i + 1)..num_speakers {
                if let (Some((va, ma, _)), Some((vb, mb, _))) =
                    (&cluster_centroids[i], &cluster_centroids[j])
                {
                    if ma == mb {
                        let merge_thresh =
                            backtext_meeting::ModelThresholds::for_model(ma).post_cluster_merge;
                        if cosine_similarity(va, vb) >= merge_thresh {
                            let ra = find_root(&mut parent, i);
                            let rb = find_root(&mut parent, j);
                            if ra != rb {
                                let (keep, drop_idx) = if ra < rb { (ra, rb) } else { (rb, ra) };
                                parent[drop_idx] = keep;
                            }
                        }
                    }
                }
            }
        }

        let mut remap: HashMap<usize, usize> = HashMap::new();
        let mut next_compact = 0usize;
        for idx in &mut speaker_indices {
            let root = find_root(&mut parent, *idx);
            let compact = *remap.entry(root).or_insert_with(|| {
                let c = next_compact;
                next_compact += 1;
                c
            });
            *idx = compact;
        }
        if next_compact < num_speakers {
            tracing::info!(
                "Conservative diarization merge collapsed {} clusters -> {} for meeting {}",
                num_speakers,
                next_compact,
                meeting_id
            );
            let mut merged_neural: HashMap<usize, (Vec<f32>, f32)> = HashMap::new();
            for (old_idx, vec) in neural_centroids.drain() {
                let root = find_root(&mut parent, old_idx);
                if let Some(&new_idx) = remap.get(&root) {
                    let weight = cluster_centroids
                        .get(old_idx)
                        .and_then(|c| c.as_ref().map(|(_, _, w)| *w))
                        .unwrap_or(1.0);
                    let entry = merged_neural
                        .entry(new_idx)
                        .or_insert_with(|| (vec![0.0f32; EMBEDDING_DIM], 0.0));
                    for (acc, v) in entry.0.iter_mut().zip(vec.iter()) {
                        *acc += v * weight;
                    }
                    entry.1 += weight;
                }
            }
            for (new_idx, (mut sum, _)) in merged_neural {
                l2_normalize(&mut sum);
                neural_centroids.insert(new_idx, sum);
            }
            num_speakers = next_compact;
        }
    }

    // Resolve each detected speaker cluster against known voiceprints, visual hints, or clean labels
    struct ResolvedSpeaker {
        label: String,
        display_name: String,
        person_id: Option<String>,
        email: Option<String>,
        is_self: bool,
        source: IdentificationSource,
        confidence: f32,
        talk_time_ms: u64,
        centroid: Option<(Vec<f32>, String)>,
    }

    // From here on only quick work and writes. Holding the lock means: once `stopped` is set,
    // nothing is written any more.
    let stopped = stopped.lock();
    if *stopped {
        return Ok(0);
    }

    let mut resolved: Vec<ResolvedSpeaker> = Vec::with_capacity(num_speakers);
    let mut used_person_ids: Vec<String> = Vec::new();
    let mut used_self = false;

    for spk_idx in 0..num_speakers {
        let mut neural_sum = vec![0.0f32; EMBEDDING_DIM];
        let mut neural_weight = 0.0f32;
        let mut dsp_sum = vec![0.0f32; EMBEDDING_DIM];
        let mut dsp_weight = 0.0f32;
        let mut visual_votes: HashMap<String, usize> = HashMap::new();
        let mut talk_ms = 0u64;

        for (utt, &assigned_idx) in rt.raw_system_utterances.iter().zip(speaker_indices.iter()) {
            if assigned_idx != spk_idx {
                continue;
            }
            let dur = utt.wall_end_ms.saturating_sub(utt.wall_start_ms).max(400);
            talk_ms += dur;
            if utt.voiceprint.len() == EMBEDDING_DIM {
                let norm_sq: f32 = utt.voiceprint.iter().map(|x| x * x).sum();
                if norm_sq > 0.05 {
                    let w = (dur as f32 / 1000.0).clamp(0.5, 10.0);
                    if normalize_voiceprint_model(&utt.voiceprint_model) == VOICEPRINT_MODEL_NEURAL
                    {
                        neural_weight += w;
                        for (c, &v) in neural_sum.iter_mut().zip(utt.voiceprint.iter()) {
                            *c += v * w;
                        }
                    } else {
                        dsp_weight += w;
                        for (c, &v) in dsp_sum.iter_mut().zip(utt.voiceprint.iter()) {
                            *c += v * w;
                        }
                    }
                }
            }
            if let Some(ref vh) = utt.visual_hint {
                let clean = vh.trim();
                if !clean.is_empty() && !clean.starts_with("DG_SPK_") && !clean.starts_with("SPK_")
                {
                    *visual_votes.entry(clean.to_string()).or_insert(0) += 1;
                }
            }
        }

        // Priority 1: Genuine WeSpeaker ResNet34 neural centroid directly from `speakrs` DiarizationResult!
        // Priority 2: Aggregated per-utterance WeSpeaker neural embeddings.
        // Priority 3: Aggregated per-utterance DSP embeddings (offline fallback).
        let best_centroid: Option<(Vec<f32>, &'static str)> =
            if let Some(mut nc) = neural_centroids.remove(&spk_idx) {
                l2_normalize(&mut nc);
                Some((nc, VOICEPRINT_MODEL_NEURAL))
            } else if neural_weight > 0.0 {
                l2_normalize(&mut neural_sum);
                Some((neural_sum, VOICEPRINT_MODEL_NEURAL))
            } else if dsp_weight > 0.0 {
                l2_normalize(&mut dsp_sum);
                Some((dsp_sum, VOICEPRINT_MODEL_DSP))
            } else {
                None
            };

        let mut spk = ResolvedSpeaker {
            label: format!("SPK_{}", spk_idx + 1),
            display_name: format!("Sprecher {}", spk_idx + 1),
            person_id: None,
            email: None,
            is_self: false,
            source: IdentificationSource::UnidentifiedCluster,
            confidence: if used_neural { 0.94 } else { 0.80 },
            talk_time_ms: talk_ms,
            centroid: best_centroid
                .as_ref()
                .map(|(v, m)| (v.clone(), (*m).to_string())),
        };

        // 1. Automatically match saved voiceprints strictly within matching model space
        if let Some((ref centroid, centroid_model)) = best_centroid {
            let thresh = backtext_meeting::ModelThresholds::for_model(centroid_model);
            let person_thresh = thresh.stabilized_person;
            let self_thresh = thresh.stabilized_self;
            let reinforce_thresh = thresh.reinforce_person;

            let person_hit = storage
                .match_voiceprint_for_model(
                    centroid,
                    centroid_model,
                    &cal_emails,
                    &used_person_ids,
                    person_thresh,
                )
                .ok()
                .flatten();
            let self_hit = if !used_self {
                storage
                    .match_self_voiceprint_for_model(centroid, centroid_model, self_thresh)
                    .ok()
                    .flatten()
            } else {
                None
            };

            match (person_hit, self_hit) {
                (Some((_person, p_sim)), Some((self_name, s_sim))) if s_sim > p_sim + 0.02 => {
                    used_self = true;
                    spk.label = "SELF".to_string();
                    spk.display_name = format!("{self_name} (Ich)");
                    spk.is_self = true;
                    spk.source = IdentificationSource::Voiceprint;
                    spk.confidence = s_sim;
                }
                (Some((person, p_sim)), _) => {
                    used_person_ids.push(person.id.clone());
                    // Slowly reinforce the known person's voiceprint within the exact same model space
                    if p_sim >= reinforce_thresh {
                        if let Ok(vps) = storage.list_person_voiceprints() {
                            if let Some((_, old_vp)) = vps.into_iter().find(|(p, _)| {
                                p.id == person.id
                                    && normalize_voiceprint_model(&p.voiceprint_model)
                                        == centroid_model
                            }) {
                                let updated = update_voiceprint_centroid(
                                    &old_vp,
                                    person.voiceprint_samples.max(1),
                                    centroid,
                                );
                                let _ = storage.save_person_voiceprint_with_model(
                                    &person.id,
                                    &updated,
                                    centroid_model,
                                    person.voiceprint_samples + 1,
                                    p_sim.max(person.voiceprint_confidence),
                                );
                            }
                        }
                    }
                    spk.label = format!("VP_{}", person.id);
                    spk.display_name = person.full_name;
                    spk.person_id = Some(person.id);
                    spk.email = person.email;
                    spk.source = IdentificationSource::Voiceprint;
                    spk.confidence = p_sim;
                }
                (None, Some((self_name, s_sim))) => {
                    used_self = true;
                    spk.label = "SELF".to_string();
                    spk.display_name = format!("{self_name} (Ich)");
                    spk.is_self = true;
                    spk.source = IdentificationSource::Voiceprint;
                    spk.confidence = s_sim;
                }
                (None, None) => {}
            }
        }

        // 2. Fall back to dominant visual active-speaker tile if available
        if spk.person_id.is_none() && !spk.is_self {
            if let Some((best_visual, &votes)) = visual_votes.iter().max_by_key(|(_, &v)| v) {
                if votes >= 2 {
                    spk.display_name = best_visual.clone();
                    spk.source = IdentificationSource::VisualActiveSpeaker;
                    spk.confidence = 0.88;
                }
            }
        }

        // 3. Solo 1:1 calendar prior if exactly 1 remote speaker & 1 calendar invitee
        if spk.person_id.is_none()
            && !spk.is_self
            && spk.source == IdentificationSource::UnidentifiedCluster
            && num_speakers == 1
            && rt.calendar_attendees.len() == 1
        {
            spk.display_name = rt.calendar_attendees[0].0.clone();
            spk.email = Some(rt.calendar_attendees[0].1.clone());
            spk.source = IdentificationSource::CalendarPrior;
            spk.confidence = 0.85;
        }

        resolved.push(spk);
    }

    // Re-coalesce consecutive utterances from the same final speaker without chopping mid-sentence
    let mut coalesced: Vec<TranscriptSegment> = Vec::new();
    for (utt, &spk_idx) in rt.raw_system_utterances.iter().zip(speaker_indices.iter()) {
        let spk = &resolved[spk_idx];
        let seg = TranscriptSegment {
            id: format!("seg_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: meeting_id.to_string(),
            speaker_label: spk.label.clone(),
            speaker_name: spk.display_name.clone(),
            person_id: spk.person_id.clone(),
            channel: AudioChannel::System,
            start_ms: utt.wall_start_ms,
            end_ms: utt.wall_end_ms,
            text: utt.text.clone(),
            confidence: utt.confidence,
        };
        if let Some(prev) = coalesced.last_mut() {
            let gap_ms = seg.start_ms.saturating_sub(prev.end_ms);
            let combined_chars = prev.text.chars().count() + seg.text.chars().count();
            let combined_span_ms = seg.end_ms.saturating_sub(prev.start_ms);
            let prev_ends_sentence = prev.text.trim_end().ends_with(['.', '!', '?', '…']);
            let below_soft_cap = combined_chars <= 380 && combined_span_ms <= 26_000;
            let continue_mid_sentence =
                !prev_ends_sentence && combined_chars <= 820 && combined_span_ms <= 55_000;
            if prev.speaker_label == seg.speaker_label
                && gap_ms <= 6_500
                && (below_soft_cap || continue_mid_sentence)
            {
                prev.text = merge_utterance_text(&prev.text, &seg.text);
                prev.end_ms = prev.end_ms.max(seg.end_ms);
                continue;
            }
        }
        coalesced.push(seg);
    }

    let centroids_to_save: Vec<(String, Vec<f32>, String)> = resolved
        .iter()
        .filter_map(|s| {
            s.centroid
                .as_ref()
                .map(|(c, m)| (s.label.clone(), c.clone(), m.clone()))
        })
        .collect();

    let participants: Vec<MeetingParticipant> = resolved
        .into_iter()
        .map(|s| MeetingParticipant {
            speaker_label: s.label,
            display_name: s.display_name,
            person_id: s.person_id,
            email: s.email,
            is_self: s.is_self,
            identification_source: s.source,
            confidence: s.confidence,
            talk_time_ms: s.talk_time_ms,
        })
        .collect();

    storage.replace_system_transcript_segments_from(
        meeting_id,
        rt.session_offset_ms,
        &coalesced,
        &participants,
    )?;

    // Persist every speaker cluster's voiceprint centroid (with its model tag!) so renaming any
    // speaker after a single meeting immediately enrolls their genuine WeSpeaker neural voiceprint!
    for (label, cent, model) in centroids_to_save {
        let _ = storage
            .save_meeting_participant_voiceprint_with_model(meeting_id, &label, &cent, &model);
    }

    Ok(num_speakers)
}

fn clean_meeting_window_title(raw: &str) -> String {
    let mut s = raw.trim();
    while let Some(rest) = s.strip_prefix('(') {
        let Some(close_idx) = rest.find(')') else {
            break;
        };
        let inner = &rest[..close_idx];
        let is_badge = !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit() || b == b'+');
        if !is_badge {
            break;
        }
        s = rest[close_idx + 1..].trim_start();
    }
    s.trim().to_string()
}

fn is_meeting_ui_chrome_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.chars().count() < 4 {
        return true;
    }
    let low = trimmed.to_lowercase();
    let chrome_substrings = [
        "suchen oder copilot",
        "search or ask copilot",
        "https://teams.",
        "teams.cloud.microsoft",
        "teams.microsoft.com",
        "teams.live.com",
        "meet.google.com",
        "jetzt besprechen",
        "nachricht eingeben",
        "type a message",
        "ungelesen",
        "steuerung anfordern",
        "request control",
        "inhalt an fenster anpassen",
        "fit to frame",
    ];
    if chrome_substrings.iter().any(|p| low.contains(p)) {
        return true;
    }
    let exact_toolbar_words = [
        "chat",
        "personen",
        "people",
        "reagieren",
        "react",
        "ansicht",
        "view",
        "mehr",
        "more",
        "kamera",
        "camera",
        "mikro",
        "mic",
        "stumm",
        "mute",
        "teilen",
        "share",
        "verlassen",
        "leave",
        "auflegen",
        "freigegeben",
        "notizen",
        "zusammenfassung",
        "copilot",
        "aktivität",
        "activity",
        "kalender",
        "calendar",
        "teams",
        "anrufe",
        "calls",
        "onedrive",
        "apps",
        "kanäle",
        "channels",
    ];
    if exact_toolbar_words.contains(&low.as_str()) {
        return true;
    }
    // Pure call timer like "52:43" or "01:02:15"
    if trimmed.contains(':')
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b':' || b == b' ')
    {
        return true;
    }
    false
}

fn pick_screenshare_slide_title(
    ocr_text: &str,
    presenter_banner: Option<&str>,
    window_title: Option<&str>,
) -> String {
    let first_ocr_line = ocr_text
        .lines()
        .map(str::trim)
        .find(|l| Some(*l) != presenter_banner && !is_meeting_ui_chrome_line(l));

    if let Some(line) = first_ocr_line {
        return line.chars().take(72).collect();
    }
    if let Some(raw_win) = window_title {
        let cleaned = clean_meeting_window_title(raw_win);
        if !cleaned.is_empty() && !is_meeting_ui_chrome_line(&cleaned) {
            return cleaned.chars().take(72).collect();
        }
    }
    "Geteilter Bildschirm".to_string()
}

fn format_screenshare_source_label(app_name: Option<&str>, window_title: Option<&str>) -> String {
    let app = app_name.map(str::trim).filter(|s| !s.is_empty());
    let cleaned_win = window_title
        .map(clean_meeting_window_title)
        .filter(|s| !s.is_empty());

    match (app, cleaned_win.as_deref()) {
        (Some(app), Some(win)) => {
            let app_low = app.to_lowercase();
            let win_low = win.to_lowercase();
            if app_low == win_low
                || app_low.starts_with(&win_low)
                || win_low == "https://teams.cloud.microsoft"
                || win_low == "teams.cloud.microsoft"
            {
                app.to_string()
            } else {
                let short_win: String = win.chars().take(48).collect();
                format!("{app} — {short_win}")
            }
        }
        (Some(app), None) => app.to_string(),
        (None, Some(win)) => win.chars().take(56).collect(),
        (None, None) => "Screen-Capture".into(),
    }
}

#[cfg(test)]
mod screenshare_label_tests {
    use super::*;

    #[test]
    fn strips_unread_badge_prefixes_but_keeps_regular_parentheses() {
        assert_eq!(
            clean_meeting_window_title("(1) Chat | Stützer, Massimo | Microsoft Teams"),
            "Chat | Stützer, Massimo | Microsoft Teams"
        );
        assert_eq!(
            clean_meeting_window_title("(99+) Aktivität | Microsoft Teams"),
            "Aktivität | Microsoft Teams"
        );
        assert_eq!(
            clean_meeting_window_title("(WIP) Roadmap Q4"),
            "(WIP) Roadmap Q4"
        );
    }

    #[test]
    fn skips_teams_search_bar_and_toolbar_chrome_for_slide_title() {
        let ocr = "\
Suchen oder Copilot fragen (T 9 E) BE 0365 MS-CI.
52:43
Chat
Personen
Reagieren
Verlassen
Q4 Projektplanung & Budgetübersicht
Tabelle 1: Umsatzprognose";
        assert_eq!(
            pick_screenshare_slide_title(ocr, None, Some("Microsoft Teams (PWA)")),
            "Q4 Projektplanung & Budgetübersicht"
        );
    }

    #[test]
    fn deduplicates_identical_app_and_window_title_labels() {
        assert_eq!(
            format_screenshare_source_label(
                Some("Microsoft Teams (PWA)"),
                Some("Microsoft Teams (PWA)")
            ),
            "Microsoft Teams (PWA)"
        );
        assert_eq!(
            format_screenshare_source_label(Some("Microsoft Teams (PWA)"), Some("Microsoft Teams")),
            "Microsoft Teams (PWA)"
        );
        assert_eq!(
            format_screenshare_source_label(
                Some("Microsoft Teams (PWA)"),
                Some("https://teams.cloud.microsoft")
            ),
            "Microsoft Teams (PWA)"
        );
        assert_eq!(
            format_screenshare_source_label(
                Some("Microsoft Teams (PWA)"),
                Some("(2) Weekly Architecture Review")
            ),
            "Microsoft Teams (PWA) — Weekly Architecture Review"
        );
    }
}
