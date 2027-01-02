pub mod audio_dsp;
pub mod diarizer;
pub mod neural_embeddings;
pub mod wav_chunks;

pub use audio_dsp::{
    detect_speech_spans, extract_acoustic_voiceprint_256, extract_voiceprint_for_window,
    extract_voiceprint_from_wav, read_wav_and_spans, read_wav_pcm16, suppress_speaker_echo_in_mic,
    write_wav_pcm16, SpeechSpan,
};
pub use diarizer::{
    assign_windows_to_turns, assign_windows_to_turns_with_ids, detect_speakrs_binary_path,
    parse_rttm_turns, recluster_embeddings_session_normalized,
    recluster_windows_session_normalized, run_speakrs_diarization, speakrs_models_cache_dir,
    DiarizationTurn, DiarizationWindow,
};
pub use neural_embeddings::{
    are_neural_voiceprint_models_cached, ensure_neural_voiceprint_models_downloaded,
    extract_best_voiceprint_256, extract_best_voiceprint_for_window,
    extract_best_voiceprint_from_wav, neural_voiceprint_model_status,
    preferred_neural_backend_label, run_inprocess_neural_diarization,
    try_extract_neural_voiceprint_256, warm_neural_embedding_model, NeuralDiarizationOutput,
};

use anyhow::Result;
use backtext_context::dhash_hamming_distance;
use backtext_core::*;
use backtext_platform::{AudioEnvironmentSignal, CalendarMeetingEvent};
use backtext_storage::StorageEngine;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// =============================================================================
// 1. Automatic Meeting Start & End State Machine
// =============================================================================

/// Maximum minutes BEFORE scheduled `starts_at` that an auto-started recording may attach.
pub const SCHEDULED_MATCH_EARLY_TOLERANCE_MINS: i64 = 10;
/// Maximum minutes AFTER scheduled `starts_at` that an auto-started recording may attach.
pub const SCHEDULED_MATCH_LATE_TOLERANCE_MINS: i64 = 15;
/// Maximum duration (in minutes) for a calendar event to be eligible as a matchable meeting
/// (prevents all-day or 8h "Homeoffice" / "Fokuszeit" blocker entries from hijacking ad-hoc calls).
pub const SCHEDULED_MATCH_MAX_DURATION_MINS: i64 = 360;

/// Returns `true` strictly when `now` matches the scheduled meeting's **date and start time**
/// within `[-10 min, +15 min]` of `starts_at`, the meeting has not already ended, and the event
/// is not an all-day / multi-hour (> 6h) calendar blocker.
pub fn scheduled_meeting_matches_time(
    now: DateTime<Utc>,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
) -> bool {
    let effective_end = ends_at.unwrap_or_else(|| starts_at + chrono::Duration::minutes(60));
    let duration_secs = (effective_end - starts_at).num_seconds();
    if duration_secs <= 0 || duration_secs > SCHEDULED_MATCH_MAX_DURATION_MINS * 60 {
        return false;
    }
    if now >= effective_end {
        return false;
    }
    let secs_from_start = (now - starts_at).num_seconds();
    (-(SCHEDULED_MATCH_EARLY_TOLERANCE_MINS * 60)..=SCHEDULED_MATCH_LATE_TOLERANCE_MINS * 60)
        .contains(&secs_from_start)
}

fn title_has_meaningful_overlap(a: &str, b: &str) -> bool {
    let normalize = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|tok| {
                tok.chars().count() >= 3
                    && !matches!(
                        *tok,
                        "microsoft"
                            | "teams"
                            | "zoom"
                            | "google"
                            | "meet"
                            | "meeting"
                            | "besprechung"
                            | "call"
                            | "anruf"
                            | "browser"
                            | "adhoc"
                    )
            })
            .map(|t| t.to_string())
            .collect()
    };
    let a_toks = normalize(a);
    if a_toks.is_empty() {
        return false;
    }
    let b_toks = normalize(b);
    a_toks.iter().any(|t| b_toks.iter().any(|bt| bt == t))
}

/// Selects the single best-matching scheduled calendar event whose date & start time match `now`
/// within the strict tolerance window (`[-10 min, +15 min]` of `starts_at`, before `ends_at`).
/// When multiple meetings overlap the same start window, prefers a title overlap first and then
/// the smallest absolute start-time difference.
pub fn select_best_matching_calendar_event<'a>(
    now: DateTime<Utc>,
    events: &'a [CalendarMeetingEvent],
    detected_title: Option<&str>,
) -> Option<&'a CalendarMeetingEvent> {
    let title_hint = detected_title.unwrap_or("").trim();
    events
        .iter()
        .filter(|ev| scheduled_meeting_matches_time(now, ev.starts_at, Some(ev.ends_at)))
        .min_by_key(|ev| {
            let title_rank: u8 =
                if !title_hint.is_empty() && title_has_meaningful_overlap(title_hint, &ev.title) {
                    0
                } else {
                    1
                };
            let delta_secs = (ev.starts_at - now).num_seconds().abs();
            (title_rank, delta_secs)
        })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum DetectorPhase {
    Idle,
    Candidate {
        since: DateTime<Utc>,
        title_hint: String,
        app_hint: String,
        confidence: f32,
    },
    Active {
        meeting_id: String,
        started_at: DateTime<Utc>,
    },
    GraceCooldown {
        meeting_id: String,
        started_at: DateTime<Utc>,
        quiet_since: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DetectorTransition {
    None,
    CandidateDetected {
        title: String,
        app: String,
        confidence: f32,
    },
    StartMeeting {
        title: String,
        app: String,
        calendar_event_id: Option<String>,
        confidence: f32,
    },
    EndMeeting {
        meeting_id: String,
    },
}

/// A call the user chose not to record (recording stopped manually or discarded).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclinedCall {
    /// First tick without a call signal; `None` while the declined call is still running.
    pub quiet_since: Option<DateTime<Utc>>,
}

pub struct MeetingDetector {
    pub phase: DetectorPhase,
    pub candidate_hold_secs: i64,
    pub cooldown_grace_secs: i64,
    /// While set, auto-start stays off until the declined call has ended.
    pub declined_call: Option<DeclinedCall>,
    pub auto_end_armed: bool,
    pub observed_meeting_app: bool,
}

impl Default for MeetingDetector {
    fn default() -> Self {
        Self {
            phase: DetectorPhase::Idle,
            candidate_hold_secs: 3,
            cooldown_grace_secs: 30,
            declined_call: None,
            auto_end_armed: false,
            observed_meeting_app: false,
        }
    }
}

impl MeetingDetector {
    pub fn compute_signal_confidence(
        signal: &AudioEnvironmentSignal,
        calendar_match: Option<&CalendarMeetingEvent>,
    ) -> f32 {
        let mut score = 0.0_f32;
        if signal.microphone_in_use {
            score += 0.45;
        }
        if signal.detected_meeting_app.is_some() {
            score += 0.40;
        }
        if signal.has_call_controls_ui {
            score += 0.15;
        }
        if calendar_match.is_some() {
            score += 0.25;
        }
        score.clamp(0.0, 1.0)
    }

    pub fn evaluate_tick(
        &mut self,
        now: DateTime<Utc>,
        signal: &AudioEnvironmentSignal,
        calendar_events: &[CalendarMeetingEvent],
        auto_record: bool,
    ) -> DetectorTransition {
        let matched_cal = select_best_matching_calendar_event(
            now,
            calendar_events,
            signal.detected_meeting_title.as_deref(),
        );

        let confidence = Self::compute_signal_confidence(signal, matched_cal);
        let is_live_signal = confidence >= 0.75;
        if signal.detected_meeting_app.is_some()
            && matches!(
                self.phase,
                DetectorPhase::Active { .. } | DetectorPhase::GraceCooldown { .. }
            )
        {
            self.observed_meeting_app = true;
        }
        let has_external_call = if self.observed_meeting_app {
            signal.detected_meeting_app.is_some()
                || (signal.microphone_in_use && signal.has_call_controls_ui)
        } else {
            signal.microphone_in_use || signal.detected_meeting_app.is_some()
        };

        let inferred_app = signal
            .detected_meeting_app
            .clone()
            .unwrap_or_else(|| "System-Audio Meeting".to_string());
        let inferred_title = matched_cal
            .map(|c| c.title.clone())
            .or_else(|| signal.detected_meeting_title.clone())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| format!("Ad-hoc Call ({inferred_app})"));

        match self.phase.clone() {
            DetectorPhase::Idle => {
                if let Some(declined) = self.declined_call.as_mut() {
                    // Same notion of "the call is over" as for ending a recording: no meeting app
                    // for `cooldown_grace_secs`. A bare open microphone does not count as a call.
                    let call_running = signal.detected_meeting_app.is_some()
                        || (signal.microphone_in_use && signal.has_call_controls_ui);
                    if call_running {
                        declined.quiet_since = None;
                    } else {
                        let quiet_since = *declined.quiet_since.get_or_insert(now);
                        if (now - quiet_since).num_seconds() >= self.cooldown_grace_secs {
                            self.declined_call = None;
                        }
                    }
                    return DetectorTransition::None;
                }
                if is_live_signal {
                    self.phase = DetectorPhase::Candidate {
                        since: now,
                        title_hint: inferred_title.clone(),
                        app_hint: inferred_app.clone(),
                        confidence,
                    };
                    return DetectorTransition::CandidateDetected {
                        title: inferred_title,
                        app: inferred_app,
                        confidence,
                    };
                }
                DetectorTransition::None
            }
            DetectorPhase::Candidate {
                since,
                title_hint,
                app_hint,
                ..
            } => {
                if !is_live_signal {
                    self.phase = DetectorPhase::Idle;
                    return DetectorTransition::None;
                }
                if (now - since).num_seconds() >= self.candidate_hold_secs && auto_record {
                    self.auto_end_armed = true;
                    self.observed_meeting_app = signal.detected_meeting_app.is_some();
                    let final_title = matched_cal.map(|c| c.title.clone()).unwrap_or(title_hint);
                    return DetectorTransition::StartMeeting {
                        title: final_title,
                        app: app_hint,
                        calendar_event_id: matched_cal.map(|c| c.event_id.clone()),
                        confidence,
                    };
                }
                DetectorTransition::None
            }
            DetectorPhase::Active {
                meeting_id,
                started_at,
            } => {
                if has_external_call {
                    // External call app/mic observed during recording -> arm automatic end detection!
                    self.auto_end_armed = true;
                } else if self.auto_end_armed {
                    self.phase = DetectorPhase::GraceCooldown {
                        meeting_id,
                        started_at,
                        quiet_since: now,
                    };
                }
                DetectorTransition::None
            }
            DetectorPhase::GraceCooldown {
                meeting_id,
                started_at,
                quiet_since,
            } => {
                if has_external_call || (!self.observed_meeting_app && is_live_signal) {
                    // Reconnected within grace window — seamlessly resume!
                    self.phase = DetectorPhase::Active {
                        meeting_id,
                        started_at,
                    };
                    return DetectorTransition::None;
                }
                if (now - quiet_since).num_seconds() >= self.cooldown_grace_secs {
                    self.phase = DetectorPhase::Idle;
                    self.auto_end_armed = false;
                    self.observed_meeting_app = false;
                    return DetectorTransition::EndMeeting { meeting_id };
                }
                DetectorTransition::None
            }
        }
    }

    pub fn mark_active(&mut self, meeting_id: String, started_at: DateTime<Utc>) {
        self.declined_call = None;
        self.phase = DetectorPhase::Active {
            meeting_id,
            started_at,
        };
    }

    pub fn mark_idle(&mut self) {
        self.phase = DetectorPhase::Idle;
        self.auto_end_armed = false;
        self.observed_meeting_app = false;
    }

    /// The user does not want the running call recorded: no auto-start until that call is over.
    pub fn mark_call_declined(&mut self) {
        self.mark_idle();
        self.declined_call = Some(DeclinedCall::default());
    }
}

// =============================================================================
// 2. 4-Stage Meeting Participant Identification & Voiceprint Clustering
// =============================================================================

#[derive(Debug, Clone)]
struct ResolvedClusterIdentity {
    person_id: Option<String>,
    display_name: String,
    email: Option<String>,
    is_self: bool,
    source: IdentificationSource,
    confidence: f32,
}

#[derive(Debug, Clone)]
struct UnknownCluster {
    label: String,
    centroid: Vec<f32>,
    voiceprint_model: String,
    samples: u32,
    visual_name_votes: HashMap<String, u32>,
    resolved_person: Option<ResolvedClusterIdentity>,
}

#[derive(Debug, Clone)]
struct PendingSpeakerCandidate {
    centroid: Vec<f32>,
    voiceprint_model: String,
    hits: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct ModelThresholds {
    pub direct_person: f32,
    pub direct_self: f32,
    pub reinforce_person: f32,
    pub spawn_person: f32,
    pub spawn_self: f32,
    pub stabilized_person: f32,
    pub stabilized_self: f32,
    pub cluster_spawn_clear: f32,
    pub cluster_spawn_ambiguous: f32,
    pub cluster_spawn_long: f32,
    pub cluster_cand_match: f32,
    pub cluster_reinforce: f32,
    pub cluster_clear_pending: f32,
    pub post_cluster_merge: f32,
}

impl ModelThresholds {
    pub fn for_model(model: &str) -> Self {
        if normalize_voiceprint_model(model) == VOICEPRINT_MODEL_NEURAL {
            // WeSpeaker ResNet34-LM calibrated cosine thresholds:
            // Higher voiceprint match precision for large speaker galleries + conservative
            // clustering to prevent over-splitting a single speaker across mic/room shifts.
            Self {
                direct_person: 0.68,
                direct_self: 0.72,
                reinforce_person: 0.78,
                spawn_person: 0.66,
                spawn_self: 0.70,
                stabilized_person: 0.63,
                stabilized_self: 0.67,
                cluster_spawn_clear: 0.30,
                cluster_spawn_ambiguous: 0.42,
                cluster_spawn_long: 0.36,
                cluster_cand_match: 0.50,
                cluster_reinforce: 0.50,
                cluster_clear_pending: 0.54,
                post_cluster_merge: 0.72,
            }
        } else {
            // Legacy pure-Rust DSP MFCC+pitch calibrated thresholds
            Self {
                direct_person: 0.80,
                direct_self: 0.83,
                reinforce_person: 0.88,
                spawn_person: 0.78,
                spawn_self: 0.82,
                stabilized_person: 0.76,
                stabilized_self: 0.80,
                cluster_spawn_clear: 0.44,
                cluster_spawn_ambiguous: 0.58,
                cluster_spawn_long: 0.50,
                cluster_cand_match: 0.62,
                cluster_reinforce: 0.68,
                cluster_clear_pending: 0.68,
                post_cluster_merge: 0.84,
            }
        }
    }
}

pub struct SpeakerAttributionSession {
    pub meeting_id: String,
    pub self_name: String,
    pub calendar_attendees: Vec<(String, String)>, // (name, email)
    clusters: Vec<UnknownCluster>,
    last_remote_cluster_idx: Option<usize>,
    /// Tracks Deepgram per-chunk diarization tags (`DG_SPK_0`, `DG_SPK_1`, ...) -> cluster idx
    /// within the CURRENT audio chunk only, preventing cross-chunk tag-reset speaker swaps
    /// while enforcing cannot-link separation between distinct tags inside the same chunk.
    chunk_tag_to_cluster: HashMap<String, usize>,
    pending_candidate: Option<PendingSpeakerCandidate>,
    talk_time_by_label: HashMap<String, u64>,
}

impl SpeakerAttributionSession {
    pub fn new(
        meeting_id: impl Into<String>,
        self_name: impl Into<String>,
        calendar_attendees: Vec<(String, String)>,
    ) -> Self {
        Self {
            meeting_id: meeting_id.into(),
            self_name: self_name.into(),
            calendar_attendees,
            clusters: Vec::new(),
            last_remote_cluster_idx: None,
            chunk_tag_to_cluster: HashMap::new(),
            pending_candidate: None,
            talk_time_by_label: HashMap::new(),
        }
    }

    /// Marks the start of a new independent audio chunk so per-chunk STT diarization tags
    /// (e.g. Deepgram resetting `DG_SPK_0` on every WAV upload) are matched acoustically
    /// across chunks instead of blindly assuming chunk-2 `DG_SPK_0` == chunk-1 `DG_SPK_0`.
    pub fn begin_audio_chunk(&mut self) {
        self.chunk_tag_to_cluster.clear();
    }

    /// Seeds cumulative talk times from prior recording sessions when resuming an existing meeting.
    pub fn seed_existing_talk_times(&mut self, participants: &[MeetingParticipant]) {
        for p in participants {
            let entry = self
                .talk_time_by_label
                .entry(p.speaker_label.clone())
                .or_insert(0);
            *entry = (*entry).max(p.talk_time_ms);
        }
    }

    /// Returns the accumulated voiceprint centroid for a live speaker label.
    pub fn cluster_centroid_for_label(&self, label: &str) -> Option<Vec<f32>> {
        self.cluster_centroid_with_model_for_label(label)
            .map(|(v, _)| v)
    }

    /// Returns the accumulated voiceprint centroid AND its model family (`wespeaker_v2` / `dsp_v1`).
    pub fn cluster_centroid_with_model_for_label(&self, label: &str) -> Option<(Vec<f32>, String)> {
        self.clusters
            .iter()
            .find(|c| c.label == label)
            .filter(|c| c.centroid.iter().map(|x| x * x).sum::<f32>() > 0.05)
            .map(|c| (c.centroid.clone(), c.voiceprint_model.clone()))
    }

    /// Updates a live cluster immediately after manual speaker assignment during an active call.
    /// If another cluster in the active session is already mapped to the same `person_id`,
    /// merges both live clusters automatically so future segments stay unified.
    pub fn mark_cluster_resolved(
        &mut self,
        label: &str,
        person_id: Option<String>,
        display_name: String,
        email: Option<String>,
    ) {
        if let Some(c) = self.clusters.iter_mut().find(|c| c.label == label) {
            c.resolved_person = Some(ResolvedClusterIdentity {
                person_id: person_id.clone(),
                display_name,
                email,
                is_self: false,
                source: IdentificationSource::Manual,
                confidence: 0.99,
            });
        }
        if let Some(ref pid) = person_id {
            let existing_other = self
                .clusters
                .iter()
                .find(|c| {
                    c.label != label
                        && c.resolved_person
                            .as_ref()
                            .and_then(|r| r.person_id.as_deref())
                            == Some(pid.as_str())
                })
                .map(|c| c.label.clone());
            if let Some(target_label) = existing_other {
                self.merge_clusters(label, &target_label);
            }
        }
    }

    /// Merges two live speaker clusters (`source_label` -> `target_label`) by combining
    /// their centroids, sample counts, and talk times so subsequent segments unify cleanly.
    pub fn merge_clusters(&mut self, source_label: &str, target_label: &str) {
        if source_label == target_label || source_label == "SELF" {
            return;
        }
        if let Some(src_talk) = self.talk_time_by_label.remove(source_label) {
            *self
                .talk_time_by_label
                .entry(target_label.to_string())
                .or_insert(0) += src_talk;
        }

        let Some(src_idx) = self.clusters.iter().position(|c| c.label == source_label) else {
            return;
        };

        if target_label == "SELF" {
            let self_display = format!("{} (Ich)", self.self_name);
            let c = &mut self.clusters[src_idx];
            c.label = "SELF".to_string();
            c.resolved_person = Some(ResolvedClusterIdentity {
                person_id: None,
                display_name: self_display,
                email: None,
                is_self: true,
                source: IdentificationSource::Manual,
                confidence: 0.99,
            });
            return;
        }

        let Some(tgt_idx) = self.clusters.iter().position(|c| c.label == target_label) else {
            // Target isn't a live cluster (e.g. a calendar participant); relabel source to target
            self.clusters[src_idx].label = target_label.to_string();
            return;
        };
        if src_idx == tgt_idx {
            return;
        }

        let src_cluster = self.clusters.remove(src_idx);
        let adjusted_tgt_idx = if src_idx < tgt_idx {
            tgt_idx - 1
        } else {
            tgt_idx
        };

        if let Some(tgt) = self.clusters.get_mut(adjusted_tgt_idx) {
            let src_norm: f32 = src_cluster.centroid.iter().map(|x| x * x).sum();
            let tgt_norm: f32 = tgt.centroid.iter().map(|x| x * x).sum();
            if src_norm > 0.05
                && tgt_norm > 0.05
                && normalize_voiceprint_model(&src_cluster.voiceprint_model)
                    == normalize_voiceprint_model(&tgt.voiceprint_model)
                && src_cluster.centroid.len() == tgt.centroid.len()
            {
                let w_t = tgt.samples.max(1) as f32;
                let w_s = src_cluster.samples.max(1) as f32;
                let denom = w_t + w_s;
                for (t_val, s_val) in tgt.centroid.iter_mut().zip(src_cluster.centroid.iter()) {
                    *t_val = (*t_val * w_t + *s_val * w_s) / denom;
                }
                l2_normalize(&mut tgt.centroid);
            }
            tgt.samples = tgt.samples.saturating_add(src_cluster.samples);
        }

        // Remap chunk tags & last_remote_cluster_idx after removing src_idx
        for idx in self.chunk_tag_to_cluster.values_mut() {
            if *idx == src_idx {
                *idx = adjusted_tgt_idx;
            } else if *idx > src_idx {
                *idx -= 1;
            }
        }
        if let Some(last_idx) = self.last_remote_cluster_idx {
            self.last_remote_cluster_idx = Some(if last_idx == src_idx {
                adjusted_tgt_idx
            } else if last_idx > src_idx {
                last_idx - 1
            } else {
                last_idx
            });
        }
    }

    fn claimed_person_ids(&self, exclude_idx: Option<usize>) -> Vec<String> {
        self.clusters
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != exclude_idx)
            .filter_map(|(_, c)| c.resolved_person.as_ref().and_then(|r| r.person_id.clone()))
            .collect()
    }

    /// Checks a probe/cluster embedding against all enrolled `Person` voiceprints
    /// as well as the user's calibrated `self_voiceprint` strictly within `model`.
    #[allow(clippy::too_many_arguments)]
    fn match_known_voice_profile(
        &self,
        storage: &StorageEngine,
        embedding: &[f32],
        model: &str,
        cal_emails: &[String],
        excluded_person_ids: &[String],
        person_threshold: f32,
        self_threshold: f32,
    ) -> Result<Option<ResolvedClusterIdentity>> {
        let person_hit = storage.match_voiceprint_for_model(
            embedding,
            model,
            cal_emails,
            excluded_person_ids,
            person_threshold,
        )?;
        let self_hit = storage.match_self_voiceprint_for_model(embedding, model, self_threshold)?;

        match (person_hit, self_hit) {
            (Some((person, p_sim)), Some((self_name, s_sim))) => {
                if s_sim > p_sim + 0.02 {
                    Ok(Some(ResolvedClusterIdentity {
                        person_id: None,
                        display_name: format!("{self_name} (Ich)"),
                        email: None,
                        is_self: true,
                        source: IdentificationSource::Voiceprint,
                        confidence: s_sim,
                    }))
                } else {
                    Ok(Some(ResolvedClusterIdentity {
                        person_id: Some(person.id),
                        display_name: person.full_name,
                        email: person.email,
                        is_self: false,
                        source: IdentificationSource::Voiceprint,
                        confidence: p_sim,
                    }))
                }
            }
            (Some((person, p_sim)), None) => Ok(Some(ResolvedClusterIdentity {
                person_id: Some(person.id),
                display_name: person.full_name,
                email: person.email,
                is_self: false,
                source: IdentificationSource::Voiceprint,
                confidence: p_sim,
            })),
            (None, Some((self_name, s_sim))) => Ok(Some(ResolvedClusterIdentity {
                person_id: None,
                display_name: format!("{self_name} (Ich)"),
                email: None,
                is_self: true,
                source: IdentificationSource::Voiceprint,
                confidence: s_sim,
            })),
            (None, None) => Ok(None),
        }
    }

    fn remote_calendar_attendees(&self) -> Vec<&(String, String)> {
        let self_low = self.self_name.trim().to_lowercase();
        self.calendar_attendees
            .iter()
            .filter(|(name, _)| {
                let n = name.trim().to_lowercase();
                !n.is_empty() && n != self_low && !n.contains("(ich)")
            })
            .collect()
    }

    /// Attributes an incoming speech segment using legacy DSP (`dsp_v1`) voiceprint thresholds.
    #[allow(clippy::too_many_arguments)]
    pub fn attribute_segment(
        &mut self,
        storage: &StorageEngine,
        channel: AudioChannel,
        start_ms: u64,
        end_ms: u64,
        text: &str,
        voice_embedding: &[f32],
        visual_active_speaker_hint: Option<&str>,
    ) -> Result<(TranscriptSegment, MeetingParticipant)> {
        self.attribute_segment_with_model(
            storage,
            channel,
            start_ms,
            end_ms,
            text,
            voice_embedding,
            VOICEPRINT_MODEL_DSP,
            visual_active_speaker_hint,
        )
    }

    /// Attributes an incoming speech segment using 4-stage multi-modal sensor fusion with
    /// model-calibrated thresholds (`wespeaker_v2` neural embeddings OR `dsp_v1` fallback):
    /// 1. Microphone channel -> verified Self
    /// 2. System channel + Known Voiceprint Check (enrolled persons + calibrated self profile)
    /// 3. Visual Active-Speaker tile correlation (OCR / Accessibility active border)
    /// 4. Hysteresis-stabilized online speaker embedding clustering (`SPK_1`, `SPK_2`, ...)
    ///    with automatic known-profile checks on every new speaker spawn & centroid stabilization.
    #[allow(clippy::too_many_arguments)]
    pub fn attribute_segment_with_model(
        &mut self,
        storage: &StorageEngine,
        channel: AudioChannel,
        start_ms: u64,
        end_ms: u64,
        text: &str,
        voice_embedding: &[f32],
        voiceprint_model: &str,
        visual_active_speaker_hint: Option<&str>,
    ) -> Result<(TranscriptSegment, MeetingParticipant)> {
        let duration_ms = end_ms.saturating_sub(start_ms);
        let vp_model = normalize_voiceprint_model(voiceprint_model);
        let thresh = ModelThresholds::for_model(vp_model);

        // Stage 1: Dedicated Microphone Channel -> 100% deterministic Self
        if channel == AudioChannel::Microphone {
            let label = "SELF".to_string();
            let total = self.talk_time_by_label.entry(label.clone()).or_insert(0);
            *total += duration_ms;

            let participant = MeetingParticipant {
                speaker_label: label.clone(),
                display_name: format!("{} (Ich)", self.self_name),
                person_id: None,
                email: None,
                is_self: true,
                identification_source: IdentificationSource::MicSelf,
                confidence: 1.0,
                talk_time_ms: *total,
            };
            let seg = TranscriptSegment {
                id: format!("seg_{}", uuid::Uuid::new_v4().simple()),
                meeting_id: self.meeting_id.clone(),
                speaker_label: label,
                speaker_name: self.self_name.clone(),
                person_id: None,
                channel,
                start_ms,
                end_ms,
                text: text.to_string(),
                confidence: 0.98,
            };
            return Ok((seg, participant));
        }

        // Separate synthetic STT diarization hints (`DG_SPK_0`) from real human visual speaker names
        let (diarization_tag, real_visual_name) = match visual_active_speaker_hint.map(|s| s.trim())
        {
            Some(h) if h.starts_with("DG_SPK_") || h.starts_with("SPK_") => (Some(h), None),
            Some(h) if !h.is_empty() => (None, Some(h)),
            _ => (None, None),
        };

        let cal_emails: Vec<String> = self
            .calendar_attendees
            .iter()
            .map(|(_, e)| e.clone())
            .collect();

        // Stage 2: Direct check against known Voiceprints (strictly within matching model family)
        if let Some(matched) = self.match_known_voice_profile(
            storage,
            voice_embedding,
            vp_model,
            &cal_emails,
            &[],
            thresh.direct_person,
            thresh.direct_self,
        )? {
            let label = if matched.is_self {
                "SELF".to_string()
            } else if let Some(ref pid) = matched.person_id {
                format!("VP_{pid}")
            } else {
                "SPK_1".to_string()
            };

            // Keep an internal cluster entry synchronized without mixing incompatible model spaces
            let cluster_idx = if let Some(pos) = self.clusters.iter().position(|c| c.label == label)
            {
                let c = &mut self.clusters[pos];
                if c.voiceprint_model == vp_model {
                    c.centroid =
                        update_voiceprint_centroid(&c.centroid, c.samples, voice_embedding);
                    c.samples += 1;
                } else if vp_model == VOICEPRINT_MODEL_NEURAL {
                    let mut cent = voice_embedding.to_vec();
                    l2_normalize(&mut cent);
                    c.centroid = cent;
                    c.voiceprint_model = VOICEPRINT_MODEL_NEURAL.to_string();
                    c.samples = 1;
                }
                pos
            } else {
                let mut cent = voice_embedding.to_vec();
                l2_normalize(&mut cent);
                self.clusters.push(UnknownCluster {
                    label: label.clone(),
                    centroid: cent,
                    voiceprint_model: vp_model.to_string(),
                    samples: 1,
                    visual_name_votes: HashMap::new(),
                    resolved_person: Some(matched.clone()),
                });
                self.clusters.len() - 1
            };
            if let Some(tag) = diarization_tag {
                self.chunk_tag_to_cluster
                    .insert(tag.to_string(), cluster_idx);
            }
            self.last_remote_cluster_idx = Some(cluster_idx);

            let total = self.talk_time_by_label.entry(label.clone()).or_insert(0);
            *total += duration_ms;

            // Reinforce person voiceprint online when match is high-confidence (same model space only)
            if let Some(ref pid) = matched.person_id {
                if matched.confidence >= thresh.reinforce_person {
                    if let Some((person, old_vp)) = storage
                        .list_person_voiceprints()?
                        .into_iter()
                        .find(|(p, _)| {
                            p.id == *pid
                                && normalize_voiceprint_model(&p.voiceprint_model) == vp_model
                        })
                    {
                        let updated = update_voiceprint_centroid(
                            &old_vp,
                            person.voiceprint_samples.max(1),
                            voice_embedding,
                        );
                        let _ = storage.save_person_voiceprint_with_model(
                            &person.id,
                            &updated,
                            vp_model,
                            person.voiceprint_samples + 1,
                            matched.confidence.max(person.voiceprint_confidence),
                        );
                    }
                }
            }

            let participant = MeetingParticipant {
                speaker_label: label.clone(),
                display_name: matched.display_name.clone(),
                person_id: matched.person_id.clone(),
                email: matched.email.clone(),
                is_self: matched.is_self,
                identification_source: IdentificationSource::Voiceprint,
                confidence: matched.confidence,
                talk_time_ms: *total,
            };
            let speaker_name = if matched.is_self {
                self.self_name.clone()
            } else {
                matched.display_name
            };
            let seg = TranscriptSegment {
                id: format!("seg_{}", uuid::Uuid::new_v4().simple()),
                meeting_id: self.meeting_id.clone(),
                speaker_label: label,
                speaker_name,
                person_id: matched.person_id,
                channel,
                start_ms,
                end_ms,
                text: text.to_string(),
                confidence: matched.confidence,
            };
            return Ok((seg, participant));
        }

        // Stage 3 & 4: Hysteresis Online Voice Clustering + Chunk-Scoped Deepgram Constraints
        let word_count = text.split_whitespace().count();
        let is_short_snippet = duration_ms < 1_600 || word_count < 3;
        let (remote_attendee_count, solo_remote_name) = {
            let remote_attendees = self.remote_calendar_attendees();
            let count = remote_attendees.len();
            let solo = if count == 1 {
                Some(remote_attendees[0].0.clone())
            } else {
                None
            };
            (count, solo)
        };
        let max_acoustic_clusters = if remote_attendee_count == 1 && diarization_tag.is_none() {
            // 1:1 calendar call with exactly 1 remote invitee -> never fracture into phantom speakers
            1usize
        } else {
            6usize
        };

        let emb_norm_sq: f32 = voice_embedding.iter().map(|x| x * x).sum();
        let has_valid_embedding = emb_norm_sq > 0.05;

        // If this exact Deepgram tag was already bound inside the CURRENT audio chunk, reuse it!
        let existing_chunk_binding =
            diarization_tag.and_then(|tag| self.chunk_tag_to_cluster.get(tag).copied());

        // Clusters already claimed by OTHER Deepgram tags in this same chunk (cannot-link set)
        let forbidden_in_chunk: Vec<usize> = match diarization_tag {
            Some(tag) => self
                .chunk_tag_to_cluster
                .iter()
                .filter(|(k, _)| k.as_str() != tag)
                .map(|(_, &v)| v)
                .collect(),
            None => Vec::new(),
        };

        let mut best_idx: Option<usize> = None;
        let mut best_sim = -1.0_f32;
        if let Some(bound_idx) = existing_chunk_binding {
            best_idx = Some(bound_idx);
            best_sim = 1.0;
        } else {
            for (idx, cluster) in self.clusters.iter().enumerate() {
                if forbidden_in_chunk.contains(&idx) {
                    continue;
                }
                let sim = if has_valid_embedding && cluster.voiceprint_model == vp_model {
                    cosine_similarity(voice_embedding, &cluster.centroid)
                } else {
                    thresh.cluster_clear_pending
                };
                if sim > best_sim {
                    best_sim = sim;
                    best_idx = Some(idx);
                }
            }
        }

        // Decide whether to spawn a new speaker cluster using model-calibrated thresholds.
        // (Final recording-wide in-process `speakrs` neural pass refines speaker boundaries + centroids on stop.)
        let mut spawn_centroid: Option<Vec<f32>> = None;
        let should_spawn_new = if self.clusters.is_empty() {
            true
        } else if existing_chunk_binding.is_some() {
            false
        } else if diarization_tag.is_some() && best_idx.is_none() {
            self.clusters.len() < max_acoustic_clusters
        } else if is_short_snippet || !has_valid_embedding {
            false
        } else if best_sim < thresh.cluster_spawn_clear
            && self.clusters.len() < max_acoustic_clusters
        {
            true
        } else if best_sim < thresh.cluster_spawn_ambiguous
            && self.clusters.len() < max_acoustic_clusters
        {
            if duration_ms >= 3_600 && word_count >= 8 && best_sim < thresh.cluster_spawn_long {
                true
            } else if let Some(ref mut cand) = self.pending_candidate {
                if cand.voiceprint_model == vp_model {
                    let cand_sim = cosine_similarity(voice_embedding, &cand.centroid);
                    if cand_sim >= thresh.cluster_cand_match && cand_sim > best_sim + 0.06 {
                        let promoted =
                            update_voiceprint_centroid(&cand.centroid, cand.hits, voice_embedding);
                        spawn_centroid = Some(promoted);
                        self.pending_candidate = None;
                        true
                    } else {
                        let mut c = voice_embedding.to_vec();
                        l2_normalize(&mut c);
                        *cand = PendingSpeakerCandidate {
                            centroid: c,
                            voiceprint_model: vp_model.to_string(),
                            hits: 1,
                        };
                        false
                    }
                } else {
                    let mut c = voice_embedding.to_vec();
                    l2_normalize(&mut c);
                    *cand = PendingSpeakerCandidate {
                        centroid: c,
                        voiceprint_model: vp_model.to_string(),
                        hits: 1,
                    };
                    false
                }
            } else {
                let mut c = voice_embedding.to_vec();
                l2_normalize(&mut c);
                self.pending_candidate = Some(PendingSpeakerCandidate {
                    centroid: c,
                    voiceprint_model: vp_model.to_string(),
                    hits: 1,
                });
                false
            }
        } else {
            if best_sim >= thresh.cluster_clear_pending {
                self.pending_candidate = None;
            }
            false
        };

        let idx = if !should_spawn_new {
            let target = best_idx.or(self.last_remote_cluster_idx).unwrap_or(0);
            let mut centroid_updated_count: Option<u32> = None;
            if has_valid_embedding && best_sim >= thresh.cluster_reinforce && duration_ms >= 1_500 {
                let c = &mut self.clusters[target];
                if c.voiceprint_model == vp_model {
                    c.centroid =
                        update_voiceprint_centroid(&c.centroid, c.samples, voice_embedding);
                    c.samples += 1;
                    centroid_updated_count = Some(c.samples);
                } else if vp_model == VOICEPRINT_MODEL_NEURAL {
                    let mut cent = voice_embedding.to_vec();
                    l2_normalize(&mut cent);
                    c.centroid = cent;
                    c.voiceprint_model = VOICEPRINT_MODEL_NEURAL.to_string();
                    c.samples = 1;
                    centroid_updated_count = Some(2);
                }
            }

            // Stage 4b: When an unidentified cluster's centroid stabilizes (samples 2, 3, 5, 8),
            // automatically re-check all known voice profiles and retroactively promote the speaker!
            let is_unresolved = match &self.clusters[target].resolved_person {
                None => true,
                Some(r) => r.source == IdentificationSource::CalendarPrior,
            };
            if is_unresolved && matches!(centroid_updated_count, Some(2 | 3 | 5 | 8)) {
                let claimed = self.claimed_person_ids(Some(target));
                let centroid_copy = self.clusters[target].centroid.clone();
                let cluster_model = self.clusters[target].voiceprint_model.clone();
                let c_thresh = ModelThresholds::for_model(&cluster_model);
                if let Some(matched) = self.match_known_voice_profile(
                    storage,
                    &centroid_copy,
                    &cluster_model,
                    &cal_emails,
                    &claimed,
                    c_thresh.stabilized_person,
                    c_thresh.stabilized_self,
                )? {
                    let old_label = self.clusters[target].label.clone();
                    let new_label = if matched.is_self {
                        "SELF".to_string()
                    } else if let Some(ref pid) = matched.person_id {
                        format!("VP_{pid}")
                    } else {
                        old_label.clone()
                    };
                    let seg_display = if matched.is_self {
                        self.self_name.clone()
                    } else {
                        matched.display_name.clone()
                    };
                    let _ = storage.rename_meeting_speaker_cluster(
                        &self.meeting_id,
                        &old_label,
                        &new_label,
                        &seg_display,
                        matched.person_id.as_deref(),
                        matched.email.as_deref(),
                        matched.is_self,
                        IdentificationSource::Voiceprint,
                        matched.confidence,
                    );
                    if let Some(prev_talk) = self.talk_time_by_label.remove(&old_label) {
                        *self
                            .talk_time_by_label
                            .entry(new_label.clone())
                            .or_insert(0) += prev_talk;
                    }
                    self.clusters[target].label = new_label;
                    self.clusters[target].resolved_person = Some(matched);
                }
            }
            target
        } else {
            self.pending_candidate = None;
            let next_num = self.clusters.len() + 1;
            let mut centroid = spawn_centroid.unwrap_or_else(|| voice_embedding.to_vec());
            l2_normalize(&mut centroid);

            // Stage 4a: Whenever a brand-new speaker is detected, automatically check all
            // known person voiceprints and the user's calibrated self voiceprint first!
            let claimed = self.claimed_person_ids(None);
            let auto_vp_match = if has_valid_embedding {
                self.match_known_voice_profile(
                    storage,
                    &centroid,
                    vp_model,
                    &cal_emails,
                    &claimed,
                    thresh.spawn_person,
                    thresh.spawn_self,
                )?
            } else {
                None
            };

            let (cluster_label, resolved_identity) = if let Some(matched) = auto_vp_match {
                let lbl = if matched.is_self {
                    "SELF".to_string()
                } else if let Some(ref pid) = matched.person_id {
                    format!("VP_{pid}")
                } else {
                    format!("SPK_{next_num}")
                };
                (lbl, Some(matched))
            } else if next_num == 1 && real_visual_name.is_none() {
                let cal_res = solo_remote_name.map(|cal_name| ResolvedClusterIdentity {
                    person_id: None,
                    display_name: cal_name,
                    email: self
                        .remote_calendar_attendees()
                        .first()
                        .map(|(_, e)| e.clone()),
                    is_self: false,
                    source: IdentificationSource::CalendarPrior,
                    confidence: 0.85,
                });
                (format!("SPK_{next_num}"), cal_res)
            } else {
                (format!("SPK_{next_num}"), None)
            };

            self.clusters.push(UnknownCluster {
                label: cluster_label,
                centroid,
                voiceprint_model: vp_model.to_string(),
                samples: 1,
                visual_name_votes: HashMap::new(),
                resolved_person: resolved_identity,
            });
            self.clusters.len() - 1
        };

        if let Some(tag) = diarization_tag {
            self.chunk_tag_to_cluster.insert(tag.to_string(), idx);
        }
        self.last_remote_cluster_idx = Some(idx);

        // Accumulate visual active-speaker cue if Zoom/Meet/Teams highlights a speaker tile
        if let Some(clean_name) = real_visual_name {
            let votes = {
                let c = &mut self.clusters[idx];
                let entry = c
                    .visual_name_votes
                    .entry(clean_name.to_string())
                    .or_insert(0);
                *entry += 1;
                *entry
            };

            let is_on_calendar = self
                .calendar_attendees
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case(clean_name));

            // Promote cluster if visual speaker matches calendar invitee (1+ hit) or 2+ consistent hits
            if votes >= 2 || is_on_calendar {
                let cal_email = self
                    .calendar_attendees
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(clean_name))
                    .map(|(_, e)| e.as_str());
                let centroid_copy = self.clusters[idx].centroid.clone();
                let model_copy = self.clusters[idx].voiceprint_model.clone();
                let label_copy = self.clusters[idx].label.clone();
                let learned_person = storage.assign_speaker_identity_with_model(
                    &self.meeting_id,
                    &label_copy,
                    clean_name,
                    cal_email,
                    Some((&centroid_copy, &model_copy)),
                )?;
                self.clusters[idx].resolved_person = Some(ResolvedClusterIdentity {
                    person_id: Some(learned_person.id),
                    display_name: learned_person.full_name,
                    email: learned_person.email,
                    is_self: false,
                    source: IdentificationSource::VisualActiveSpeaker,
                    confidence: 0.90,
                });
            }
        }

        let cluster = &self.clusters[idx];
        let total = self
            .talk_time_by_label
            .entry(cluster.label.clone())
            .or_insert(0);
        *total += duration_ms;

        let (person_id, display_name, email, is_self, source, conf) = match &cluster.resolved_person
        {
            Some(r) => (
                r.person_id.clone(),
                r.display_name.clone(),
                r.email.clone(),
                r.is_self,
                r.source,
                r.confidence,
            ),
            None => (
                None,
                format!("Sprecher {}", idx + 1),
                None,
                false,
                IdentificationSource::UnidentifiedCluster,
                0.72,
            ),
        };

        let seg_speaker_name = if is_self {
            self.self_name.clone()
        } else {
            display_name.clone()
        };

        let participant = MeetingParticipant {
            speaker_label: cluster.label.clone(),
            display_name,
            person_id: person_id.clone(),
            email,
            is_self,
            identification_source: source,
            confidence: conf,
            talk_time_ms: *total,
        };
        let seg = TranscriptSegment {
            id: format!("seg_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: self.meeting_id.clone(),
            speaker_label: cluster.label.clone(),
            speaker_name: seg_speaker_name,
            person_id,
            channel,
            start_ms,
            end_ms,
            text: text.to_string(),
            confidence: conf,
        };
        Ok((seg, participant))
    }
}

// =============================================================================
// 3. Screen-Sharing Screenshot Deduplicator & Slide SVG Generator
// =============================================================================

pub struct ScreenShareDeduplicator {
    pub min_dhash_distance: u32,
    pub min_settle_ms: u64,
    last_saved_dhash: Option<u64>,
    last_saved_at_ms: Option<u64>,
    pending_candidate: Option<(u64, u64)>, // (dhash, first_seen_ms)
}

impl Default for ScreenShareDeduplicator {
    fn default() -> Self {
        Self {
            min_dhash_distance: 6,
            min_settle_ms: 1_500,
            last_saved_dhash: None,
            last_saved_at_ms: None,
            pending_candidate: None,
        }
    }
}

impl ScreenShareDeduplicator {
    pub fn last_saved_dhash(&self) -> Option<u64> {
        self.last_saved_dhash
    }

    /// Returns `true` for periodic (e.g. every 8s) meeting screen-share snapshots whenever
    /// the frame is non-blank (`dhash != 0`), differs meaningfully from the last saved snapshot
    /// (`dHash` Hamming distance >= `min_dhash_distance`), and respects `min_interval_ms`.
    pub fn should_capture_periodic_frame(
        &mut self,
        current_dhash: u64,
        elapsed_meeting_ms: u64,
        min_interval_ms: u64,
    ) -> bool {
        if current_dhash == 0 {
            return false;
        }
        if let Some(prev) = self.last_saved_dhash {
            if dhash_hamming_distance(prev, current_dhash) < self.min_dhash_distance {
                return false;
            }
        }
        if let Some(last_ms) = self.last_saved_at_ms {
            if elapsed_meeting_ms.saturating_sub(last_ms) < min_interval_ms {
                return false;
            }
        }
        self.last_saved_dhash = Some(current_dhash);
        self.last_saved_at_ms = Some(elapsed_meeting_ms);
        self.pending_candidate = None;
        true
    }

    /// Returns `true` only when a screen-share frame represents a genuinely new slide/view
    /// (`dHash` distance >= 6) AND has stabilized on screen for at least `min_settle_ms`.
    pub fn should_capture_frame(&mut self, current_dhash: u64, elapsed_meeting_ms: u64) -> bool {
        if current_dhash == 0 {
            self.pending_candidate = None;
            return false;
        }
        if let Some(prev) = self.last_saved_dhash {
            if dhash_hamming_distance(prev, current_dhash) < self.min_dhash_distance {
                self.pending_candidate = None;
                return false;
            }
        }

        match self.pending_candidate {
            None => {
                self.pending_candidate = Some((current_dhash, elapsed_meeting_ms));
                false
            }
            Some((cand_hash, first_seen_ms)) => {
                if dhash_hamming_distance(cand_hash, current_dhash) >= 4 {
                    // Still actively scrolling/changing — reset settle timer
                    self.pending_candidate = Some((current_dhash, elapsed_meeting_ms));
                    false
                } else if elapsed_meeting_ms.saturating_sub(first_seen_ms) >= self.min_settle_ms {
                    self.last_saved_dhash = Some(current_dhash);
                    self.last_saved_at_ms = Some(elapsed_meeting_ms);
                    self.pending_candidate = None;
                    true
                } else {
                    false
                }
            }
        }
    }

    pub fn build_screenshare_frame(
        meeting_id: &str,
        captured_at_ms: u64,
        presenter_name: Option<String>,
        dhash: u64,
        slide_title: &str,
        ocr_lines: &[String],
    ) -> ScreenShareFrame {
        use base64::Engine;
        let mins = captured_at_ms / 60_000;
        let secs = (captured_at_ms % 60_000) / 1_000;
        let badge = format!("SCREEN SHARE · {mins:02}:{secs:02}");

        let mut bullets_svg = String::new();
        for (i, line) in ocr_lines.iter().take(5).enumerate() {
            let y = 136 + i * 34;
            let safe = line
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            bullets_svg.push_str(&format!(
                r##"<circle cx="44" cy="{cy}" r="4" fill="#D96B43"/><text x="60" y="{y}" font-family="Inter, -apple-system, sans-serif" font-size="14" fill="#1E2024">{safe}</text>"##,
                cy = y - 5,
                y = y,
                safe = safe
            ));
        }
        let safe_title = slide_title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360" viewBox="0 0 640 360"><rect width="640" height="360" rx="14" fill="#F6F4EE"/><rect x="16" y="16" width="608" height="328" rx="10" fill="#FFFFFF" stroke="#E2DDD3"/><rect x="36" y="38" width="176" height="24" rx="6" fill="#FDF1EC"/><text x="48" y="54" font-family="JetBrains Mono, monospace" font-size="11" font-weight="600" fill="#C2552D">{badge}</text><text x="36" y="96" font-family="Inter, -apple-system, sans-serif" font-size="20" font-weight="700" fill="#141619">{safe_title}</text><line x1="36" y1="112" x2="604" y2="112" stroke="#ECE8E0"/>{bullets_svg}</svg>"##
        );
        let b64 = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());

        ScreenShareFrame {
            id: format!("frame_{}", uuid::Uuid::new_v4().simple()),
            meeting_id: meeting_id.to_string(),
            captured_at_ms,
            presenter_name,
            dhash_hex: format!("{dhash:016x}"),
            image_data_url: Some(format!("data:image/svg+xml;base64,{b64}")),
            ocr_text: format!("{slide_title} — {}", ocr_lines.join(" · ")),
            slide_title: slide_title.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn detector_handles_auto_start_reconnect_and_cooldown_end() {
        let mut det = MeetingDetector {
            phase: DetectorPhase::Idle,
            candidate_hold_secs: 3,
            cooldown_grace_secs: 30,
            declined_call: None,
            auto_end_armed: false,
            observed_meeting_app: false,
        };
        let t0 = Utc::now();
        let active_sig = AudioEnvironmentSignal {
            microphone_in_use: true,
            system_audio_active: true,
            detected_meeting_app: Some("Zoom".into()),
            detected_meeting_title: Some("Q4 Product Sync".into()),
            has_call_controls_ui: true,
        };

        let tr1 = det.evaluate_tick(t0, &active_sig, &[], true);
        assert!(matches!(tr1, DetectorTransition::CandidateDetected { .. }));

        let tr2 = det.evaluate_tick(t0 + Duration::seconds(4), &active_sig, &[], true);
        assert!(matches!(tr2, DetectorTransition::StartMeeting { .. }));
        det.mark_active("mtg_test".into(), t0 + Duration::seconds(4));

        let quiet_sig = AudioEnvironmentSignal {
            microphone_in_use: false,
            system_audio_active: false,
            detected_meeting_app: None,
            detected_meeting_title: None,
            has_call_controls_ui: false,
        };
        // Brief drop enters cooldown without ending immediately
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(20), &quiet_sig, &[], true),
            DetectorTransition::None
        );
        // Sustained quiet past 30s ends meeting automatically
        let tr_end = det.evaluate_tick(t0 + Duration::seconds(55), &quiet_sig, &[], true);
        assert_eq!(
            tr_end,
            DetectorTransition::EndMeeting {
                meeting_id: "mtg_test".into()
            }
        );
    }

    #[test]
    fn detector_ends_teams_call_even_if_unrelated_background_mic_stays_active() {
        let mut det = MeetingDetector {
            phase: DetectorPhase::Idle,
            candidate_hold_secs: 3,
            cooldown_grace_secs: 25,
            declined_call: None,
            auto_end_armed: false,
            observed_meeting_app: false,
        };
        let t0 = Utc::now();
        let teams_sig = AudioEnvironmentSignal {
            microphone_in_use: true,
            system_audio_active: true,
            detected_meeting_app: Some("Microsoft Teams".into()),
            detected_meeting_title: Some("Weekly Sync".into()),
            has_call_controls_ui: true,
        };
        assert!(matches!(
            det.evaluate_tick(t0, &teams_sig, &[], true),
            DetectorTransition::CandidateDetected { .. }
        ));
        assert!(matches!(
            det.evaluate_tick(t0 + Duration::seconds(4), &teams_sig, &[], true),
            DetectorTransition::StartMeeting { .. }
        ));
        det.mark_active("mtg_teams".into(), t0 + Duration::seconds(4));

        // Teams call closes (`detected_meeting_app: None`), while an unrelated audio tool still holds mic
        let unrelated_mic_sig = AudioEnvironmentSignal {
            microphone_in_use: true,
            system_audio_active: false,
            detected_meeting_app: None,
            detected_meeting_title: None,
            has_call_controls_ui: false,
        };
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(20), &unrelated_mic_sig, &[], true),
            DetectorTransition::None
        );
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(50), &unrelated_mic_sig, &[], true),
            DetectorTransition::EndMeeting {
                meeting_id: "mtg_teams".into()
            }
        );
    }

    #[test]
    fn strict_scheduled_matching_requires_matching_date_and_start_time_tolerance() {
        let now = Utc::now();
        let mk_event =
            |id: &str, title: &str, start_offset_min: i64, dur_min: i64| CalendarMeetingEvent {
                event_id: id.into(),
                title: title.into(),
                starts_at: now + Duration::minutes(start_offset_min),
                ends_at: now + Duration::minutes(start_offset_min + dur_min),
                conference_url: None,
                attendees: vec![],
                description: None,
                location: None,
            };

        // 1. Within [-10m, +15m] of start & still running -> MATCH
        assert!(scheduled_meeting_matches_time(
            now,
            now + Duration::minutes(8),
            Some(now + Duration::minutes(38))
        ));
        assert!(scheduled_meeting_matches_time(
            now,
            now - Duration::minutes(12),
            Some(now + Duration::minutes(48))
        ));

        // 2. Too early (> 10m before start) or too late (> 15m after start) -> REJECT
        assert!(!scheduled_meeting_matches_time(
            now,
            now + Duration::minutes(15),
            Some(now + Duration::minutes(45))
        ));
        assert!(!scheduled_meeting_matches_time(
            now,
            now - Duration::minutes(25),
            Some(now + Duration::minutes(35))
        ));

        // 3. Already ended (even 1 min ago) -> REJECT
        assert!(!scheduled_meeting_matches_time(
            now,
            now - Duration::minutes(14),
            Some(now - Duration::minutes(1))
        ));

        // 4. Another day (same time tomorrow) -> REJECT
        assert!(!scheduled_meeting_matches_time(
            now,
            now + Duration::hours(24),
            Some(now + Duration::hours(25))
        ));

        // 5. All-day / 8h focus blocker -> REJECT
        assert!(!scheduled_meeting_matches_time(
            now,
            now - Duration::minutes(5),
            Some(now + Duration::hours(8))
        ));

        // 6. Overlapping candidates -> picks closest start time (or title match)
        let events = vec![
            mk_event("evt_past", "Finished Call", -35, 30),
            mk_event("evt_allday", "Homeoffice", -5, 480),
            mk_event("evt_far", "Later Sync", 30, 30),
            mk_event("evt_close", "Sprint Review", -3, 45),
            mk_event("evt_other", "Quick Check", 8, 30),
        ];
        let best =
            select_best_matching_calendar_event(now, &events, Some("Microsoft Teams")).unwrap();
        assert_eq!(best.event_id, "evt_close");

        let best_by_title = select_best_matching_calendar_event(
            now,
            &events,
            Some("Quick Check | Microsoft Teams"),
        )
        .unwrap();
        assert_eq!(best_by_title.event_id, "evt_other");
    }

    #[test]
    fn periodic_screenshare_deduplicator_captures_changes_and_rejects_blanks() {
        let mut dedup = ScreenShareDeduplicator::default();
        assert!(!dedup.should_capture_periodic_frame(0, 8_000, 6_000));
        assert!(dedup.should_capture_periodic_frame(0xAAAA_BBBB_CCCC_DDDD, 8_000, 6_000));
        // Nearly identical hash rejected
        assert!(!dedup.should_capture_periodic_frame(0xAAAA_BBBB_CCCC_DDDC, 16_000, 6_000));
        // Big visual change too soon (< 6s) rejected
        assert!(!dedup.should_capture_periodic_frame(0x0000_FFFF_0000_FFFF, 10_000, 6_000));
        // Big visual change after interval accepted
        assert!(dedup.should_capture_periodic_frame(0x0000_FFFF_0000_FFFF, 16_000, 6_000));
    }

    #[test]
    fn detector_protects_manual_solo_notes_but_auto_ends_manually_started_calls() {
        let mut det = MeetingDetector {
            phase: DetectorPhase::Idle,
            candidate_hold_secs: 3,
            cooldown_grace_secs: 20,
            declined_call: None,
            auto_end_armed: false,
            observed_meeting_app: false,
        };
        let t0 = Utc::now();
        let quiet_sig = AudioEnvironmentSignal {
            microphone_in_use: false,
            system_audio_active: false,
            detected_meeting_app: None,
            detected_meeting_title: None,
            has_call_controls_ui: false,
        };
        let call_sig = AudioEnvironmentSignal {
            microphone_in_use: true,
            system_audio_active: true,
            detected_meeting_app: Some("Microsoft Teams".into()),
            detected_meeting_title: Some("Standup".into()),
            has_call_controls_ui: true,
        };

        // Manually started in-person meeting without any external call app stays active
        det.mark_active("mtg_solo".into(), t0);
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(5), &quiet_sig, &[], true),
            DetectorTransition::None
        );
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(60), &quiet_sig, &[], true),
            DetectorTransition::None
        );

        // Once Teams call is observed during manual meeting, hanging up arms & triggers auto-end
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(70), &call_sig, &[], true),
            DetectorTransition::None
        );
        assert!(det.auto_end_armed);
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(80), &quiet_sig, &[], true),
            DetectorTransition::None
        );
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(105), &quiet_sig, &[], true),
            DetectorTransition::EndMeeting {
                meeting_id: "mtg_solo".into()
            }
        );
    }

    #[test]
    fn four_stage_speaker_attribution_identifies_mic_voiceprint_and_visual_speaker() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mut session = SpeakerAttributionSession::new(
            "mtg_arch_sync",
            "Luka",
            vec![("Sophie Brandt".into(), "sophie@acme.io".into())],
        );

        // 1. Mic channel -> Self
        let (seg_self, part_self) = session
            .attribute_segment(
                &store,
                AudioChannel::Microphone,
                0,
                4000,
                "Willkommen im Call!",
                &vec![0.0; EMBEDDING_DIM],
                None,
            )
            .unwrap();
        assert!(part_self.is_self);
        assert_eq!(seg_self.speaker_name, "Luka");

        // 2. Known voiceprint -> Anna Weber
        let anna_vec = embed_text_local_256("voiceprint::anna_weber_warm_alto_de_pitch_195hz");
        let (seg_anna, part_anna) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                5000,
                9000,
                "Hi zusammen, ich zeige euch das neue Design.",
                &anna_vec,
                None,
            )
            .unwrap();
        assert_eq!(seg_anna.speaker_name, "Anna Weber");
        assert_eq!(
            part_anna.identification_source,
            IdentificationSource::Voiceprint
        );

        // 3. New unknown voice + Calendar-matched Visual Active-Speaker tile -> Sophie Brandt
        let sophie_vec = embed_text_local_256("voiceprint::sophie_brandt_new_voice_220hz");
        let (seg_sophie, part_sophie) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                10_000,
                15_000,
                "Super, auf unserer Seite steht das Release-Datum.",
                &sophie_vec,
                Some("Sophie Brandt"),
            )
            .unwrap();
        assert_eq!(seg_sophie.speaker_name, "Sophie Brandt");
        assert_eq!(
            part_sophie.identification_source,
            IdentificationSource::VisualActiveSpeaker
        );
    }

    #[test]
    fn anti_phantom_clustering_keeps_single_remote_speaker_stable_across_variations() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mut session = SpeakerAttributionSession::new("mtg_two_person", "Luka", vec![]);

        let mut base = vec![0.0_f32; EMBEDDING_DIM];
        base[0] = 0.80;
        base[1] = 0.60;
        l2_normalize(&mut base);

        // Same speaker with moderate pitch/intonation drift (~0.62 cosine sim — previously spawned SPK_2!)
        let mut drift = vec![0.0_f32; EMBEDDING_DIM];
        drift[0] = 0.55;
        drift[1] = 0.35;
        drift[2] = 0.75;
        l2_normalize(&mut drift);

        // Short noisy backchannel ("Ja, genau.") with very different embedding
        let mut short_noise = vec![0.0_f32; EMBEDDING_DIM];
        short_noise[10] = 1.0;

        let (s1, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                0,
                4000,
                "Wir schauen uns heute die neuen Quartalszahlen zusammen an.",
                &base,
                None,
            )
            .unwrap();
        let (s2, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                4500,
                8500,
                "Und danach gehen wir noch die offenen Punkte aus dem Sprint durch.",
                &drift,
                None,
            )
            .unwrap();
        let (s3, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                9000,
                10_200,
                "Ja, genau.",
                &short_noise,
                None,
            )
            .unwrap();

        assert_eq!(s1.speaker_label, "SPK_1");
        assert_eq!(
            s2.speaker_label, "SPK_1",
            "Moderate voice drift must not spawn phantom SPK_2"
        );
        assert_eq!(
            s3.speaker_label, "SPK_1",
            "Short backchannel must not spawn phantom speaker"
        );
    }

    #[test]
    fn separates_two_distinct_acoustic_speakers_without_phantom_third() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mut session = SpeakerAttributionSession::new("mtg_two_remote", "Luka", vec![]);

        let make_voice = |f0: f32, bright: f32| -> Vec<f32> {
            let sr = 16_000_u32;
            let n = (sr as f32 * 1.8) as usize;
            let samples: Vec<f32> = (0..n)
                .map(|i| {
                    let t = i as f32 / sr as f32;
                    let f0_mod = f0 * (1.0 + 0.03 * (2.0 * std::f32::consts::PI * 2.1 * t).sin());
                    0.50 * (2.0 * std::f32::consts::PI * f0_mod * t).sin()
                        + (0.30 * bright) * (2.0 * std::f32::consts::PI * f0_mod * 2.0 * t).sin()
                        + (0.22 * bright) * (2.0 * std::f32::consts::PI * f0_mod * 3.0 * t).sin()
                        + (0.14 * bright) * (2.0 * std::f32::consts::PI * f0_mod * 5.0 * t).sin()
                })
                .collect();
            extract_acoustic_voiceprint_256(&samples, sr)
        };

        // Two distinct male speakers (deep baritone 105Hz vs brighter tenor 152Hz)
        let male_a1 = make_voice(105.0, 0.45);
        let male_a2 = make_voice(108.0, 0.50);
        let male_b1 = make_voice(155.0, 1.35);
        let male_b2 = make_voice(150.0, 1.30);

        let (s1, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                0,
                4000,
                "Hier an diesem Ladepark stehen wir gerade.",
                &male_a1,
                None,
            )
            .unwrap();
        let (s2, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                4500,
                8500,
                "Ja genau, die Säule lädt aktuell mit hundertneunzig Kilowatt.",
                &male_b1,
                None,
            )
            .unwrap();
        let (s3, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                9000,
                13_000,
                "Und der Verbrauch liegt tatsächlich unter zwanzig Kilowattstunden.",
                &male_a2,
                None,
            )
            .unwrap();
        let (s4, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                13_500,
                17_500,
                "Das ist für die Geschwindigkeit wirklich ein starker Wert.",
                &male_b2,
                None,
            )
            .unwrap();

        let sim_aa = cosine_similarity(&male_a1, &male_a2);
        let sim_bb = cosine_similarity(&male_b1, &male_b2);
        let sim_ab = cosine_similarity(&male_a1, &male_b1);
        assert_eq!(s1.speaker_label, "SPK_1");
        assert_eq!(
            s2.speaker_label, "SPK_2",
            "Distinct 2nd speaker must separate cleanly (sim_aa={sim_aa:.3}, sim_bb={sim_bb:.3}, sim_ab={sim_ab:.3})"
        );
        assert_eq!(
            s3.speaker_label, "SPK_1",
            "Returning 1st speaker must match SPK_1"
        );
        assert_eq!(
            s4.speaker_label, "SPK_2",
            "Returning 2nd speaker must match SPK_2"
        );
    }

    #[test]
    fn deepgram_per_chunk_tag_reset_preserves_speaker_identities() {
        let store = StorageEngine::open_in_memory().unwrap();
        let mut session = SpeakerAttributionSession::new("mtg_dg_reset", "Luka", vec![]);

        let mut vp_a = vec![0.0_f32; EMBEDDING_DIM];
        vp_a[0] = 1.0;
        let mut vp_b = vec![0.0_f32; EMBEDDING_DIM];
        vp_b[1] = 1.0;

        // Chunk 1: A is DG_SPK_0, B is DG_SPK_1
        session.begin_audio_chunk();
        let (c1_a, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                0,
                3500,
                "Erster Beitrag von Sprecher A im Call.",
                &vp_a,
                Some("DG_SPK_0"),
            )
            .unwrap();
        let (c1_b, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                4000,
                7500,
                "Antwort von Sprecher B im selben Chunk.",
                &vp_b,
                Some("DG_SPK_1"),
            )
            .unwrap();

        // Chunk 2: B talks first so Deepgram resets labels -> B is now DG_SPK_0, A is DG_SPK_1!
        session.begin_audio_chunk();
        let (c2_b, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                12_000,
                15_500,
                "Sprecher B startet den zweiten Audio Chunk.",
                &vp_b,
                Some("DG_SPK_0"),
            )
            .unwrap();
        let (c2_a, _) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                16_000,
                19_500,
                "Sprecher A antwortet darauf im zweiten Chunk.",
                &vp_a,
                Some("DG_SPK_1"),
            )
            .unwrap();

        assert_eq!(c1_a.speaker_label, "SPK_1");
        assert_eq!(c1_b.speaker_label, "SPK_2");
        assert_eq!(
            c2_b.speaker_label, "SPK_2",
            "B must stay SPK_2 even when Deepgram resets tag to DG_SPK_0"
        );
        assert_eq!(
            c2_a.speaker_label, "SPK_1",
            "A must stay SPK_1 even when Deepgram resets tag to DG_SPK_1"
        );
    }

    #[test]
    fn screenshare_deduplicator_waits_for_settle_and_skips_identical_frames() {
        let mut dedup = ScreenShareDeduplicator::default();
        assert!(!dedup.should_capture_frame(0, 500));
        assert!(!dedup.should_capture_frame(0, 2_500));
        let slide_1 = 0xF0F0_F0F0_0000_1111_u64;
        assert!(!dedup.should_capture_frame(slide_1, 1000)); // starts settle timer
        assert!(dedup.should_capture_frame(slide_1, 2600)); // settled >= 1500ms -> capture!
        assert!(!dedup.should_capture_frame(slide_1 ^ 0b11, 5000)); // only 2 bits diff -> skip!
    }

    #[test]
    fn new_speaker_auto_matches_known_voice_profiles_and_promotes_cluster() {
        let store = StorageEngine::open_in_memory().unwrap();

        // Meeting 1: record an unidentified speaker, persist their acoustic centroid, then rename to "Thomas"
        let mut thomas_vp = vec![0.0_f32; EMBEDDING_DIM];
        thomas_vp[0] = 0.85;
        thomas_vp[1] = 0.45;
        thomas_vp[2] = 0.25;
        l2_normalize(&mut thomas_vp);

        let mtg1 = Meeting {
            id: "mtg_learn_1".into(),
            title: "Erstgespräch".into(),
            calendar_event_id: None,
            detected_app: "Zoom".into(),
            project_tag: None,
            started_at: Utc::now(),
            ended_at: None,
            status: MeetingStatus::Completed,
            template_id: "general".into(),
            prep_brief: None,
            calendar_description: None,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants: vec![MeetingParticipant {
                speaker_label: "SPK_1".into(),
                display_name: "Sprecher 1".into(),
                person_id: None,
                email: None,
                is_self: false,
                identification_source: IdentificationSource::UnidentifiedCluster,
                confidence: 0.78,
                talk_time_ms: 8000,
            }],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: None,
        };
        store.save_meeting(&mtg1).unwrap();
        store
            .save_meeting_participant_voiceprint("mtg_learn_1", "SPK_1", &thomas_vp)
            .unwrap();

        // Calling assign_speaker_identity with `None` must automatically load the saved meeting acoustic centroid!
        let learned = store
            .assign_speaker_identity(
                "mtg_learn_1",
                "SPK_1",
                "Thomas Berger",
                Some("thomas@acme.de"),
                None,
            )
            .unwrap();
        assert_eq!(learned.voiceprint_samples, 1);

        // Meeting 2: brand new meeting with NO calendar invitees and NO visual hints
        let mtg2_id = "mtg_auto_match_2";
        let mtg2 = Meeting {
            id: mtg2_id.into(),
            title: "Spontaner Call".into(),
            calendar_event_id: None,
            detected_app: "Google Meet".into(),
            project_tag: None,
            started_at: Utc::now(),
            ended_at: None,
            status: MeetingStatus::Live,
            template_id: "general".into(),
            prep_brief: None,
            calendar_description: None,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants: vec![],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: None,
        };
        store.save_meeting(&mtg2).unwrap();

        let mut session = SpeakerAttributionSession::new(mtg2_id, "Luka", vec![]);

        // Utterance 1 from Thomas (borderline noisy DSP snippet: sim ~ 0.77 < 0.78 -> spawns SPK_1 initially)
        let mut noisy_1 = thomas_vp.clone();
        noisy_1[5] = 0.58;
        noisy_1[6] = 0.58;
        l2_normalize(&mut noisy_1);
        let sim1 = cosine_similarity(&noisy_1, &thomas_vp);
        assert!(
            sim1 < 0.78 && sim1 > 0.72,
            "Expected borderline noisy DSP sim < 0.78, got {sim1:.3}"
        );

        let (seg1, part1) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                0,
                3500,
                "Hallo zusammen, hört ihr mich gut?",
                &noisy_1,
                None,
            )
            .unwrap();
        store.insert_transcript_segment(&seg1).unwrap();
        let mut m2_upd = mtg2.clone();
        m2_upd.participants.push(part1);
        store.save_meeting(&m2_upd).unwrap();
        assert_eq!(seg1.speaker_label, "SPK_1");

        // Utterance 2 from Thomas (individually sim ~ 0.77 < 0.80; averaging cancels independent
        // noise so centroid hits ~0.815 >= 0.76 -> Stage 4b promotes retroactively!)
        let mut noisy_2b = thomas_vp.clone();
        noisy_2b[5] = 0.58;
        noisy_2b[7] = 0.58;
        l2_normalize(&mut noisy_2b);
        let sim2 = cosine_similarity(&noisy_2b, &thomas_vp);
        assert!(
            sim2 < 0.80 && sim2 > 0.72,
            "Expected borderline sim2 < 0.80, got {sim2:.3}"
        );

        let (seg2, part2) = session
            .attribute_segment(
                &store,
                AudioChannel::System,
                4000,
                8000,
                "Ich teile jetzt direkt die aktuellen Kennzahlen für das Quartal.",
                &noisy_2b,
                None,
            )
            .unwrap();
        assert_eq!(part2.display_name, "Thomas Berger");
        assert_eq!(
            part2.identification_source,
            IdentificationSource::Voiceprint
        );
        assert_eq!(seg2.speaker_name, "Thomas Berger");

        // Verify earlier SPK_1 segment was ALSO retroactively promoted in storage!
        let detail = store.get_meeting_detail(mtg2_id).unwrap().unwrap();
        assert_eq!(detail.transcript[0].speaker_name, "Thomas Berger");
    }

    #[test]
    fn neural_wespeaker_attribution_matches_at_calibrated_thresholds_and_isolates_dsp() {
        let store = StorageEngine::open_in_memory().unwrap();

        // Create a neural WeSpeaker profile for Elena (single clip enrollment!)
        let mut elena_neural = vec![0.0f32; EMBEDDING_DIM];
        elena_neural[10] = 0.8;
        elena_neural[25] = 0.6;
        l2_normalize(&mut elena_neural);

        let elena = Person {
            id: "per_elena_neural".into(),
            full_name: "Elena Brandt".into(),
            email: Some("elena@studio.de".into()),
            company: Some("Studio Brandt".into()),
            role_notes: "Design Lead".into(),
            voiceprint_samples: 1,
            voiceprint_confidence: 0.91,
            voiceprint_model: VOICEPRINT_MODEL_NEURAL.to_string(),
            meeting_count: 1,
            open_commitments: vec![],
            last_seen_at: Some(Utc::now()),
        };
        store.upsert_person(&elena).unwrap();
        store
            .save_person_voiceprint_with_model(
                &elena.id,
                &elena_neural,
                VOICEPRINT_MODEL_NEURAL,
                1,
                0.91,
            )
            .unwrap();

        let mtg_id = "mtg_neural_live";
        let mtg = Meeting {
            id: mtg_id.into(),
            title: "Design Review".into(),
            calendar_event_id: None,
            detected_app: "Zoom".into(),
            project_tag: None,
            started_at: Utc::now(),
            ended_at: None,
            status: MeetingStatus::Live,
            template_id: "general".into(),
            prep_brief: None,
            calendar_description: None,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants: vec![],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: None,
        };
        store.save_meeting(&mtg).unwrap();

        // 1. Borderline weak neural probe (~0.62) must stay unidentified under conservative thresholds
        let mut session_weak = SpeakerAttributionSession::new(mtg_id, "Luka", vec![]);
        let mut weak_probe = elena_neural.clone();
        weak_probe[88] = 1.25;
        l2_normalize(&mut weak_probe);
        let weak_sim = cosine_similarity(&weak_probe, &elena_neural);
        assert!(
            weak_sim > 0.58 && weak_sim < 0.65,
            "Expected weak neural probe ~0.62, got {weak_sim:.3}"
        );
        let (_, weak_part) = session_weak
            .attribute_segment_with_model(
                &store,
                AudioChannel::System,
                0,
                3000,
                "Kurzer Satz mit schwacher Ähnlichkeit.",
                &weak_probe,
                VOICEPRINT_MODEL_NEURAL,
                None,
            )
            .unwrap();
        assert_eq!(weak_part.display_name, "Sprecher 1");

        // 2. High-confidence cross-mic neural probe scoring ~0.74 (below DSP's 0.80, solidly above neural 0.68)
        let mut session = SpeakerAttributionSession::new(mtg_id, "Luka", vec![]);
        let mut elena_cross_mic = elena_neural.clone();
        elena_cross_mic[88] = 0.90;
        l2_normalize(&mut elena_cross_mic);
        let sim = cosine_similarity(&elena_cross_mic, &elena_neural);
        assert!(
            sim > 0.70 && sim < 0.78,
            "Expected high-confidence cross-mic WeSpeaker sim ~0.74, got {sim:.3}"
        );

        let (seg, part) = session
            .attribute_segment_with_model(
                &store,
                AudioChannel::System,
                0,
                3500,
                "Lasst uns die neue Navigation direkt durchgehen.",
                &elena_cross_mic,
                VOICEPRINT_MODEL_NEURAL,
                None,
            )
            .unwrap();
        assert_eq!(part.display_name, "Elena Brandt");
        assert_eq!(part.identification_source, IdentificationSource::Voiceprint);
        assert_eq!(seg.speaker_label, "VP_per_elena_neural");

        // Verify centroid exposed to RPC carries `wespeaker_v2` model tag
        let (_, cent_model) = session
            .cluster_centroid_with_model_for_label(&part.speaker_label)
            .expect("Cluster centroid must be tracked");
        assert_eq!(cent_model, VOICEPRINT_MODEL_NEURAL);
    }
}

#[cfg(test)]
mod meeting_end_and_calendar_tests;
