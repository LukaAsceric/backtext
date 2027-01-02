use super::recording::{
    finalize_recording_wide_diarization, is_echo_duplicate_of_system,
    rebuild_raw_system_utterances_from_post_stt,
};
use super::*;
use backtext_ai::TranscribedUtterance;
use backtext_context::compute_task_fingerprint;
use backtext_platform::DictationCaptureSession;

pub(super) struct TempDirGuard(pub(super) std::path::PathBuf);

impl TempDirGuard {
    pub(super) fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn post_stt_echo_dedup_drops_speaker_bleed_but_keeps_distinct_self_speech() {
    let sys = vec![
        "Wir sollten das Release am Freitag ausliefern und die Tests abschließen.".to_string(),
    ];
    assert!(is_echo_duplicate_of_system(
        "Wir sollten das Release am Freitag ausliefern.",
        &sys
    ));
    assert!(!is_echo_duplicate_of_system(
        "Alles klar, ich übernehme das Deployment im Anschluss.",
        &sys
    ));
}

#[test]
fn semver_comparison_handles_upgrades_and_equal_versions() {
    assert!(is_newer_semver("0.5.0", "0.6.0"));
    assert!(is_newer_semver("0.6.0", "0.6.1"));
    assert!(!is_newer_semver("0.6.0", "0.6.0"));
    assert!(!is_newer_semver("0.6.0", "0.5.0"));
}

#[test]
fn recording_wide_diarization_splits_two_speaker_podcast_in_storage() {
    let storage = StorageEngine::open_in_memory().unwrap();
    let meeting_id = "mtg_podcast_test";
    let now = Utc::now();
    let meeting = Meeting {
        id: meeting_id.into(),
        title: "Podcast Test".into(),
        calendar_event_id: None,
        detected_app: "Manuelle Aufnahme".into(),
        project_tag: None,
        started_at: now,
        ended_at: None,
        status: MeetingStatus::Live,
        template_id: "general".into(),
        prep_brief: None,
        calendar_description: None,
        raw_user_notes: String::new(),
        executive_summary: String::new(),
        enhanced_markdown: String::new(),
        action_items: vec![],
        participants: vec![MeetingParticipant {
            speaker_label: "SELF".into(),
            display_name: "Luka (Ich)".into(),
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
        series_key: None,
    };
    storage.save_meeting(&meeting).unwrap();

    // Synthesize 2 distinct male podcast voices sharing studio EQ
    let sr = 16_000u32;
    let synth = |f0: f32, f1: f32, f2: f32, seed: f32| -> Vec<f32> {
        let n = sr as usize * 3;
        (0..n)
            .map(|i| {
                let t = i as f32 / sr as f32;
                let mut v = 0.0f32;
                for h in 1..=22 {
                    let freq = f0 * h as f32;
                    let g1 = (-((freq - f1) / 140.0).powi(2)).exp();
                    let g2 = 0.7 * (-((freq - f2) / 220.0).powi(2)).exp();
                    let eq = 0.8 * (-((freq - 300.0) / 180.0).powi(2)).exp();
                    v += ((0.1 + g1 + g2 + eq) / (h as f32).powf(0.45))
                        * (2.0 * std::f32::consts::PI * freq * t + seed * h as f32).sin();
                }
                (v * 0.09).clamp(-0.9, 0.9)
            })
            .collect()
    };

    let mut rt = LiveMeetingRuntime::new(meeting_id, "Luka", vec![], now);
    let turns = [
        ("Hallo, wie geht es dir, Holger?", 118.0, 520.0, 1320.0, 0.3),
        (
            "Einen wunderschönen guten Tag, lieber Thomas!",
            146.0,
            650.0,
            1810.0,
            1.4,
        ),
        (
            "Wir sprechen heute über die Märkte.",
            120.0,
            530.0,
            1350.0,
            2.5,
        ),
        (
            "Ja, da gab es eine spannende Entwicklung diese Woche.",
            144.0,
            635.0,
            1770.0,
            3.6,
        ),
    ];
    let mut cursor_ms = 0u64;
    for (txt, f0, f1, f2, seed) in turns {
        let pcm = synth(f0, f1, f2, seed);
        let dur_ms = (pcm.len() as u64 * 1000) / sr as u64;
        let vp = backtext_meeting::extract_acoustic_voiceprint_256(&pcm, sr);
        rt.sys_pcm_full.extend_from_slice(&pcm);
        rt.raw_system_utterances.push(RawSystemUtterance {
            audio_start_ms: cursor_ms,
            audio_end_ms: cursor_ms + dur_ms,
            wall_start_ms: cursor_ms,
            wall_end_ms: cursor_ms + dur_ms,
            text: txt.into(),
            confidence: 0.95,
            visual_hint: None,
            voiceprint: vp,
            voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
        });
        cursor_ms += dur_ms;
    }

    let tmp_dir =
        std::env::temp_dir().join(format!("bt_diar_test_{}", uuid::Uuid::new_v4().simple()));
    let speakers = finalize_recording_wide_diarization(
        &storage,
        &tmp_dir,
        meeting_id,
        rt,
        false,
        &Mutex::default(),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);

    assert_eq!(speakers, 2, "Expected 2 distinct podcast speakers");
    let detail = storage.get_meeting_detail(meeting_id).unwrap().unwrap();
    assert_eq!(detail.transcript.len(), 4);
    assert_eq!(detail.transcript[0].speaker_label, "SPK_1");
    assert_eq!(detail.transcript[1].speaker_label, "SPK_2");
    assert_eq!(detail.transcript[2].speaker_label, "SPK_1");
    assert_eq!(detail.transcript[3].speaker_label, "SPK_2");
    assert!(detail
        .meeting
        .participants
        .iter()
        .any(|p| p.speaker_label == "SPK_1"));
    assert!(detail
        .meeting
        .participants
        .iter()
        .any(|p| p.speaker_label == "SPK_2"));
}

#[test]
fn deleting_a_live_meeting_declines_the_running_call() {
    let tmp_dir = TempDirGuard::new("bt_delete_live_decline");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();

    // Deleting some other, already finished meeting says nothing about the running call.
    let live = ctrl
        .start_live_meeting(None, Some("Teams Call".into()), None)
        .unwrap();
    ctrl.delete_meeting("mtg_arch_sync").unwrap();
    let (status, declined) = ctrl.take_capture_status_and_decline();
    assert!(matches!(status, CaptureStatus::RecordingMeeting { .. }));
    assert!(!declined);

    // Discarding the live recording must keep the detector from starting it again.
    ctrl.delete_meeting(&live.meeting.id).unwrap();
    let (status, declined) = ctrl.take_capture_status_and_decline();
    assert!(matches!(status, CaptureStatus::Active));
    assert!(declined);
    assert!(!ctrl.take_capture_status_and_decline().1, "reported once");
}

#[test]
fn tasks_of_a_trashed_meeting_cannot_be_changed() {
    let tmp_dir = TempDirGuard::new("bt_trash_tasks");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let id = "mtg_arch_sync";
    let action = {
        let detail = ctrl.storage.get_meeting_detail(id).unwrap().unwrap();
        let open = detail.meeting.action_items.iter().find(|a| !a.completed);
        open.unwrap().id.clone()
    };
    let item = ctrl.delete_meeting(id).unwrap().unwrap();

    assert!(ctrl
        .edit_action_item(id, &action, "Neuer Text", None, None)
        .is_err());
    assert!(ctrl.toggle_action_item(id, &action).is_err());
    assert!(ctrl.delete_action_item(id, &action).is_err());
    // The daemon's automatic completion
    assert!(ctrl
        .auto_complete_meeting_action_item(id, &action, "erledigt", "Mail")
        .unwrap()
        .is_none());

    assert!(ctrl.storage.get_meeting_detail(id).unwrap().is_none());
    assert!(ctrl.storage.restore_trash_item(&item.id).unwrap());
    let detail = ctrl.storage.get_meeting_detail(id).unwrap().unwrap();
    let restored = detail.meeting.action_items.iter().find(|a| a.id == action);
    assert!(!restored.unwrap().completed);
}

#[tokio::test]
async fn trash_rpcs_restore_and_empty() {
    let tmp_dir = TempDirGuard::new("bt_trash_rpc");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let rpc = |cmd: &'static str, args: serde_json::Value| {
        let ctrl = ctrl.clone();
        async move { ctrl.dispatch_rpc(cmd, args).await.unwrap() }
    };
    let deleted = rpc(
        "delete_meeting",
        serde_json::json!({ "meetingId": "mtg_arch_sync" }),
    )
    .await;
    let id = deleted["trash_item"]["id"].as_str().unwrap();
    let restored = rpc("restore_trash_item", serde_json::json!({ "id": id })).await;
    assert_eq!(restored["restored"], true);
    assert!(restored["meetings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "mtg_arch_sync"));

    rpc(
        "delete_meeting",
        serde_json::json!({ "meetingId": "mtg_arch_sync" }),
    )
    .await;
    assert_eq!(
        rpc("empty_trash", serde_json::json!({})).await,
        serde_json::json!([])
    );
}

#[tokio::test]
async fn company_logos_switch_stops_every_request() {
    let tmp_dir = TempDirGuard::new("bt_logos_off");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    assert!(ctrl.storage.get_company_logos_enabled().unwrap());
    ctrl.storage.set_company_logos_enabled(false).unwrap();
    assert!(ctrl
        .get_company_favicons(vec!["example.com".into()])
        .await
        .is_empty());
}

/// Regression: the decline used to be reported while the stop was still draining audio and the
/// status still said `RecordingMeeting`. The daemon then re-activated its detector, which dropped
/// the decline, and restarted the recording a few seconds later.
#[tokio::test]
async fn manual_stop_reports_decline_only_once_recording_status_is_cleared() {
    let tmp_dir = TempDirGuard::new("bt_stop_decline");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let live = ctrl
        .start_live_meeting(None, Some("Teams Call".into()), None)
        .unwrap();

    let stopper = ctrl.clone();
    let id = live.meeting.id.clone();
    let stop = tokio::spawn(async move { stopper.stop_and_summarize_meeting(&id).await });

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let (status, declined) = ctrl.take_capture_status_and_decline();
        let recording = matches!(status, CaptureStatus::RecordingMeeting { .. });
        assert_ne!(
            recording, declined,
            "decline and cleared status belong together"
        );
        if declined {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "decline never reported"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    stop.abort();
}

#[test]
fn resuming_transcribed_meeting_appends_timestamps_and_preserves_prior_transcript() {
    let tmp_dir = TempDirGuard::new("bt_resume_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();

    let before = ctrl
        .storage
        .get_meeting_detail("mtg_arch_sync")
        .unwrap()
        .unwrap();
    let original_started_at = before.meeting.started_at;
    let original_count = before.transcript.len();
    let original_max_end = before.transcript.iter().map(|s| s.end_ms).max().unwrap();
    assert!(original_count >= 4 && original_max_end > 0);

    // Resume recording on the already-transcribed meeting
    let resumed = ctrl
        .start_live_meeting(Some("mtg_arch_sync".into()), None, None)
        .unwrap();
    assert_eq!(resumed.meeting.status, MeetingStatus::Live);
    assert_eq!(
        resumed.meeting.started_at, original_started_at,
        "Resuming must preserve original meeting start timestamp"
    );
    assert_eq!(resumed.transcript.len(), original_count);

    // Verify LiveMeetingRuntime anchored session_offset_ms strictly after prior transcript
    let offset_ms = {
        let sessions = ctrl.live_sessions.lock();
        let rt = sessions.get("mtg_arch_sync").unwrap();
        assert_eq!(rt.session_offset_ms, original_max_end + 1_500);
        assert_eq!(rt.elapsed_ms, original_max_end + 1_500);
        rt.session_offset_ms
    };

    // Simulate a newly recorded segment and post-recording diarization pass on ONLY the resumed part
    let sr = 16_000u32;
    let pcm = vec![0.15f32; sr as usize * 3];
    let vp = backtext_meeting::extract_acoustic_voiceprint_256(&pcm, sr);
    let mut rt = ctrl.live_sessions.lock().remove("mtg_arch_sync").unwrap();
    rt.sys_pcm_full.extend_from_slice(&pcm);
    rt.raw_system_utterances.push(RawSystemUtterance {
        audio_start_ms: 0,
        audio_end_ms: 3_000,
        wall_start_ms: offset_ms,
        wall_end_ms: offset_ms + 3_000,
        text: "Nachtrag nach kurzer Pause: wir verschieben den Rollout auf Montag.".into(),
        confidence: 0.96,
        visual_hint: None,
        voiceprint: vp.clone(),
        voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
    });
    rt.raw_system_utterances.push(RawSystemUtterance {
        audio_start_ms: 3_100,
        audio_end_ms: 6_100,
        wall_start_ms: offset_ms + 3_100,
        wall_end_ms: offset_ms + 6_100,
        text: "Einverstanden, das gibt uns noch einen Testtag Puffer.".into(),
        confidence: 0.96,
        visual_hint: None,
        voiceprint: vp,
        voiceprint_model: VOICEPRINT_MODEL_DSP.to_string(),
    });

    let tmp_rec =
        std::env::temp_dir().join(format!("bt_resume_rec_{}", uuid::Uuid::new_v4().simple()));
    finalize_recording_wide_diarization(
        &ctrl.storage,
        &tmp_rec,
        "mtg_arch_sync",
        rt,
        false,
        &Mutex::default(),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&tmp_rec);

    let after = ctrl
        .storage
        .get_meeting_detail("mtg_arch_sync")
        .unwrap()
        .unwrap();
    assert!(
            after.transcript.len() > original_count,
            "Resumed segments must be appended, not replace prior transcript (before={original_count}, after={})",
            after.transcript.len()
        );
    // First original segment must still be completely untouched
    assert_eq!(after.transcript[0].id, before.transcript[0].id);
    assert_eq!(after.transcript[0].text, before.transcript[0].text);
    // Appended segment must come chronologically after prior transcript
    let last = after.transcript.last().unwrap();
    assert!(last.start_ms >= offset_ms);
    assert!(last.text.contains("Nachtrag") || last.text.contains("Testtag Puffer"));
    // Verified speaker names from session 1 must NOT be downgraded to "Sprecher 1"
    let markus = after
        .meeting
        .participants
        .iter()
        .find(|p| p.speaker_label == "SPK_1")
        .unwrap();
    assert_eq!(markus.display_name, "Markus Klein");
}

#[test]
fn post_recording_nemotron_rebuild_preserves_visual_hints_and_commits_refined_text() {
    let storage = StorageEngine::open_in_memory().unwrap();
    let meeting_id = "mtg_nemotron_post_test";
    let now = Utc::now();
    storage
        .save_meeting(&Meeting {
            id: meeting_id.into(),
            title: "Nemotron Post Test".into(),
            calendar_event_id: None,
            detected_app: "Manuelle Aufnahme".into(),
            project_tag: None,
            started_at: now,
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
            duration_ms: None,
            folder_ids: vec![],
            series_key: None,
        })
        .unwrap();

    let sr = 16_000u32;
    let pcm: Vec<f32> = (0..(sr as usize * 3))
        .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 160.0 * i as f32 / sr as f32).sin())
        .collect();

    let prior_raw = vec![RawSystemUtterance {
        audio_start_ms: 0,
        audio_end_ms: 2_900,
        wall_start_ms: 10_000,
        wall_end_ms: 12_900,
        text: "Wir nutzen Wespeeker und Nemotron.".into(),
        confidence: 0.90,
        visual_hint: Some("Elena Vance".into()),
        voiceprint: vec![],
        voiceprint_model: VOICEPRINT_MODEL_DSP.into(),
    }];

    let refined = vec![TranscribedUtterance {
        start_ms: 100,
        end_ms: 2_800,
        text: "Wir nutzen WeSpeaker ResNet34 und NVIDIA Nemotron 3.5 Transcribe.".into(),
        speaker_hint: None,
        confidence: 0.98,
    }];

    let rebuilt =
        rebuild_raw_system_utterances_from_post_stt(&pcm, sr, 10_000, &prior_raw, refined);
    assert_eq!(rebuilt.len(), 1);
    assert_eq!(rebuilt[0].wall_start_ms, 10_100);
    assert_eq!(rebuilt[0].wall_end_ms, 12_800);
    assert_eq!(rebuilt[0].visual_hint.as_deref(), Some("Elena Vance"));
    assert!(!rebuilt[0].voiceprint.is_empty());

    let mut rt = LiveMeetingRuntime::new(meeting_id, "Luka", vec![], now);
    rt.session_offset_ms = 10_000;
    rt.sys_sample_rate = sr;
    rt.sys_pcm_full = pcm;
    rt.raw_system_utterances = rebuilt;

    let tmp_dir = std::env::temp_dir().join(format!(
        "bt_nemotron_post_{}",
        uuid::Uuid::new_v4().simple()
    ));
    let speakers = finalize_recording_wide_diarization(
        &storage,
        &tmp_dir,
        meeting_id,
        rt,
        true,
        &Mutex::default(),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);

    assert_eq!(speakers, 1);
    let detail = storage.get_meeting_detail(meeting_id).unwrap().unwrap();
    assert_eq!(detail.transcript.len(), 1);
    assert_eq!(
        detail.transcript[0].text,
        "Wir nutzen WeSpeaker ResNet34 und NVIDIA Nemotron 3.5 Transcribe."
    );

    // Also test mic segment replacement helper preserves system segment untouched
    let mic_seg = TranscriptSegment {
        id: "seg_mic_post_1".into(),
        meeting_id: meeting_id.into(),
        speaker_label: "SELF".into(),
        speaker_name: "Luka".into(),
        person_id: None,
        channel: AudioChannel::Microphone,
        start_ms: 13_000,
        end_ms: 15_000,
        text: "Perfekt, das übernehme ich direkt für Release 1.5.".into(),
        confidence: 0.98,
    };
    storage
        .replace_mic_transcript_segments_from(meeting_id, 10_000, &[mic_seg])
        .unwrap();
    let after = storage.get_meeting_detail(meeting_id).unwrap().unwrap();
    assert_eq!(after.transcript.len(), 2);
    assert_eq!(after.transcript[0].channel, AudioChannel::System);
    assert_eq!(after.transcript[1].channel, AudioChannel::Microphone);
}

#[test]
fn modifier_only_and_combo_shortcut_helpers_format_and_validate_cleanly() {
    assert!(is_modifier_only_shortcut("DoubleTap:Option"));
    assert!(is_modifier_only_shortcut("DoubleTap:Fn"));
    assert!(is_modifier_only_shortcut("Modifier:Fn"));
    assert!(!is_modifier_only_shortcut("Alt+Shift+D"));

    assert!(is_valid_modifier_only_shortcut("DoubleTap:Option"));
    assert!(is_valid_modifier_only_shortcut("DoubleTap:Command"));
    assert!(is_valid_modifier_only_shortcut("DoubleTap:Fn"));
    assert!(is_valid_modifier_only_shortcut("Modifier:Option"));
    assert!(is_valid_modifier_only_shortcut("Modifier:Fn"));
    assert!(!is_valid_modifier_only_shortcut("DoubleTap:Bogus"));

    assert_eq!(format_shortcut_display("DoubleTap:Option"), "2× ⌥ Option");
    assert_eq!(format_shortcut_display("DoubleTap:Fn"), "2× Fn");
    assert_eq!(format_shortcut_display("Modifier:Option"), "⌥ Option");
    assert_eq!(format_shortcut_display("Modifier:Fn"), "Fn");
    assert_eq!(format_shortcut_display("Alt+Space"), "⌥ Space");
    assert_eq!(format_shortcut_display("CommandOrControl+Alt+M"), "⌘⌥ M");

    assert_eq!(normalize_voice_typing_trigger_mode("hold"), "hold");
    assert_eq!(normalize_voice_typing_trigger_mode("HOLD"), "hold");
    assert_eq!(normalize_voice_typing_trigger_mode("toggle"), "toggle");
    assert_eq!(normalize_voice_typing_trigger_mode("anything"), "toggle");
}

#[test]
fn find_matching_scheduled_meeting_enforces_strict_date_and_time_tolerance() {
    let tmp_dir = TempDirGuard::new("bt_sched_match");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let now = Utc::now();

    // Scheduled meeting on ANOTHER day (tomorrow same time) -> MUST NOT match
    ctrl.storage
        .upsert_calendar_event_meeting(
            "evt_tomorrow",
            "Weekly Sync",
            now + Duration::hours(24),
            Some(now + Duration::hours(25)),
            "Microsoft Teams (Kalender)",
            &[],
        )
        .unwrap();

    // Scheduled meeting 2 hours later today -> MUST NOT match
    ctrl.storage
        .upsert_calendar_event_meeting(
            "evt_later_today",
            "Weekly Sync",
            now + Duration::hours(2),
            Some(now + Duration::hours(3)),
            "Microsoft Teams (Kalender)",
            &[],
        )
        .unwrap();

    // Scheduled meeting that already ended 5 minutes ago -> MUST NOT match
    ctrl.storage
        .upsert_calendar_event_meeting(
            "evt_ended",
            "Weekly Sync",
            now - Duration::minutes(35),
            Some(now - Duration::minutes(5)),
            "Microsoft Teams (Kalender)",
            &[],
        )
        .unwrap();

    // None of the out-of-window meetings may match even with identical title!
    assert!(
        ctrl.find_matching_scheduled_meeting(now, None, Some("Weekly Sync"))
            .is_none(),
        "Meetings outside date/time tolerance must NEVER be matched"
    );

    // Add a meeting starting in 6 minutes (inside [-10m, +15m] tolerance) -> MUST match!
    ctrl.storage
        .upsert_calendar_event_meeting(
            "evt_now",
            "Product Sync",
            now + Duration::minutes(6),
            Some(now + Duration::minutes(36)),
            "Microsoft Teams (Kalender)",
            &[],
        )
        .unwrap();

    let matched = ctrl
        .find_matching_scheduled_meeting(now, Some("evt_now"), Some("Microsoft Teams"))
        .expect("Scheduled meeting within 6 minutes of start must match");
    assert_eq!(matched.calendar_event_id.as_deref(), Some("evt_now"));
    assert_eq!(matched.title, "Product Sync");
}

#[tokio::test]
async fn set_voice_typing_polish_updates_style_and_reenables_when_off() {
    let tmp_dir = TempDirGuard::new("backtext_polish_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();

    // Turn polish off
    let res = ctrl
        .dispatch_rpc(
            "set_voice_typing_polish",
            serde_json::json!({ "mode": "off" }),
        )
        .await
        .unwrap();
    let s: AiProviderSettings = serde_json::from_value(res).unwrap();
    assert_eq!(s.voice_typing_polish_mode, "off");
    assert!(!s.voice_typing_ai_polish);

    // Selecting a style while off must re-enable polish with router mode and set style
    let res = ctrl
        .dispatch_rpc(
            "set_voice_typing_polish",
            serde_json::json!({ "style": "bullets" }),
        )
        .await
        .unwrap();
    let s: AiProviderSettings = serde_json::from_value(res).unwrap();
    assert_eq!(s.voice_typing_polish_mode, "router");
    assert!(s.voice_typing_ai_polish);
    assert_eq!(s.voice_typing_polish_style, "bullets");

    // Switching style directly while active preserves mode
    let res = ctrl
        .dispatch_rpc(
            "set_voice_typing_polish",
            serde_json::json!({ "style": "clean" }),
        )
        .await
        .unwrap();
    let s: AiProviderSettings = serde_json::from_value(res).unwrap();
    assert_eq!(s.voice_typing_polish_mode, "router");
    assert_eq!(s.voice_typing_polish_style, "clean");
}

#[tokio::test]
async fn voice_typing_restores_target_app_focus_on_polish_change_and_before_paste() {
    use backtext_platform::{
        ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent,
        DictationCaptureResult, DualAudioCaptureChunk, DualAudioStreamSession,
        SafeClipboardObservation, WindowScreenshotOcr,
    };

    struct RecordingSensors {
        inner: Arc<dyn PlatformSensors>,
        target_pid: i32,
        events: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl PlatformSensors for RecordingSensors {
        async fn check_permissions(&self) -> PermissionStatus {
            self.inner.check_permissions().await
        }
        async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
            self.inner.request_permission(kind).await
        }
        async fn open_permission_settings(&self, kind: &str) -> Result<()> {
            self.inner.open_permission_settings(kind).await
        }
        async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
            self.inner.observe_active_window().await
        }
        async fn capture_window_screenshot_ocr(
            &self,
            include_image: bool,
        ) -> Result<WindowScreenshotOcr> {
            self.inner
                .capture_window_screenshot_ocr(include_image)
                .await
        }
        async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
            self.inner.observe_audio_environment().await
        }
        async fn record_dual_audio_chunk(
            &self,
            out_dir: &str,
            duration_secs: u64,
        ) -> Result<DualAudioCaptureChunk> {
            self.inner
                .record_dual_audio_chunk(out_dir, duration_secs)
                .await
        }
        async fn start_dual_audio_stream(
            &self,
            out_dir: &str,
            chunk_secs: u64,
        ) -> Result<DualAudioStreamSession> {
            self.inner
                .start_dual_audio_stream(out_dir, chunk_secs)
                .await
        }
        async fn start_dictation_capture(
            &self,
            _out_wav_path: &str,
        ) -> Result<DictationCaptureSession> {
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let _ = stop_rx.await;
                let _ = done_tx.send(DictationCaptureResult {
                    wav_path: None,
                    duration_ms: 420,
                    simulated_text: Some("Hallo aus dem Diktat".into()),
                    error: None,
                });
            });
            Ok(DictationCaptureSession::new(stop_tx, done_rx)
                .with_target_app(Some("Cursor".into()))
                .with_target_pid(Some(self.target_pid)))
        }
        async fn restore_app_focus(&self, pid: i32) -> Result<bool> {
            self.events.lock().push(format!("restore:{pid}"));
            Ok(true)
        }
        async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
            self.events.lock().push(format!("paste:{text}"));
            Ok(true)
        }
        async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
            self.inner.record_mic_wav(out_path, duration_secs).await
        }
        async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
            self.inner.upcoming_calendar_events().await
        }
        async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
            self.inner.read_safe_clipboard().await
        }
        async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
            self.inner.run_vision_ocr_on_image_path(image_path).await
        }
        async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
            self.inner.send_native_notification(title, body).await
        }
    }

    let tmp_dir = TempDirGuard::new("backtext_vt_focus_test");
    let mut ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let fake_target_pid = (std::process::id() as i32).saturating_add(777);
    ctrl.sensors = Arc::new(RecordingSensors {
        inner: ctrl.sensors.clone(),
        target_pid: fake_target_pid,
        events: events.clone(),
    });

    // Start system dictation -> target_pid recorded
    ctrl.start_dictation("system").await.unwrap();

    // Changing polish style while dictating must trigger focus restore to target_pid
    ctrl.dispatch_rpc(
        "set_voice_typing_polish",
        serde_json::json!({ "mode": "off" }),
    )
    .await
    .unwrap();

    // Stopping dictation must restore focus to target_pid BEFORE pasting
    let entry = ctrl.stop_dictation().await.unwrap();
    assert!(entry.pasted);
    assert_eq!(entry.target_app, "Cursor");

    let log = events.lock().clone();
    assert_eq!(
        log,
        vec![
            format!("restore:{fake_target_pid}"),
            format!("restore:{fake_target_pid}"),
            "paste:Hallo aus dem Diktat".to_string(),
        ]
    );
}

#[test]
fn radial_slice_geometry_matches_clockwise_top_anchored_donut() {
    use super::dictation::radial_slice_index_for_delta;

    // Inside or on the inner hub radius always resolves to Center (None = raw transcription)
    assert_eq!(radial_slice_index_for_delta(0.0, 0.0, 48.0, 4), None);
    assert_eq!(radial_slice_index_for_delta(48.0, 0.0, 48.0, 4), None);
    assert_eq!(radial_slice_index_for_delta(0.0, -100.0, 48.0, 0), None);

    // Single template covers entire outer ring
    assert_eq!(radial_slice_index_for_delta(0.0, -80.0, 48.0, 1), Some(0));
    assert_eq!(radial_slice_index_for_delta(0.0, 80.0, 48.0, 1), Some(0));

    // 4 slices: 0 = 12 o'clock (top), 1 = 3 o'clock (right), 2 = 6 o'clock (bottom), 3 = 9 o'clock (left)
    assert_eq!(radial_slice_index_for_delta(0.0, -90.0, 48.0, 4), Some(0));
    assert_eq!(radial_slice_index_for_delta(90.0, 0.0, 48.0, 4), Some(1));
    assert_eq!(radial_slice_index_for_delta(0.0, 90.0, 48.0, 4), Some(2));
    assert_eq!(radial_slice_index_for_delta(-90.0, 0.0, 48.0, 4), Some(3));

    // 3 slices: 0 = top (0°), 1 = bottom-right (120°), 2 = bottom-left (240°)
    assert_eq!(radial_slice_index_for_delta(0.0, -90.0, 48.0, 3), Some(0));
    assert_eq!(radial_slice_index_for_delta(78.0, 45.0, 48.0, 3), Some(1));
    assert_eq!(radial_slice_index_for_delta(-78.0, 45.0, 48.0, 3), Some(2));
}

#[tokio::test]
async fn radial_session_templates_context_shortcut_and_privacy_shield_screen_dictation_work() {
    use backtext_ai::DictationPolishOverride;
    use backtext_platform::{
        ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent,
        DictationCaptureResult, DualAudioCaptureChunk, DualAudioStreamSession,
        SafeClipboardObservation, WindowScreenshotOcr,
    };

    struct ScreenContextMockSensors {
        inner: Arc<dyn PlatformSensors>,
        shot: Mutex<WindowScreenshotOcr>,
    }

    #[async_trait::async_trait]
    impl PlatformSensors for ScreenContextMockSensors {
        async fn check_permissions(&self) -> PermissionStatus {
            self.inner.check_permissions().await
        }
        async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
            self.inner.request_permission(kind).await
        }
        async fn open_permission_settings(&self, kind: &str) -> Result<()> {
            self.inner.open_permission_settings(kind).await
        }
        async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
            self.inner.observe_active_window().await
        }
        async fn capture_window_screenshot_ocr(
            &self,
            include_image: bool,
        ) -> Result<WindowScreenshotOcr> {
            let mut s = self.shot.lock().clone();
            if !include_image {
                s.image_data_url = None;
            }
            Ok(s)
        }
        async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
            self.inner.observe_audio_environment().await
        }
        async fn record_dual_audio_chunk(
            &self,
            out_dir: &str,
            duration_secs: u64,
        ) -> Result<DualAudioCaptureChunk> {
            self.inner
                .record_dual_audio_chunk(out_dir, duration_secs)
                .await
        }
        async fn start_dual_audio_stream(
            &self,
            out_dir: &str,
            chunk_secs: u64,
        ) -> Result<DualAudioStreamSession> {
            self.inner
                .start_dual_audio_stream(out_dir, chunk_secs)
                .await
        }
        async fn start_dictation_capture(
            &self,
            _out_wav_path: &str,
        ) -> Result<DictationCaptureSession> {
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let _ = stop_rx.await;
                let _ = done_tx.send(DictationCaptureResult {
                    wav_path: None,
                    duration_ms: 300,
                    simulated_text: Some("Bitte antworte kurz auf das Ticket".into()),
                    error: None,
                });
            });
            Ok(
                DictationCaptureSession::new(stop_tx, done_rx)
                    .with_target_app(Some("Slack".into())),
            )
        }
        async fn restore_app_focus(&self, _pid: i32) -> Result<bool> {
            Ok(false)
        }
        async fn paste_text_at_cursor(&self, _text: &str) -> Result<bool> {
            Ok(true)
        }
        async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
            self.inner.record_mic_wav(out_path, duration_secs).await
        }
        async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
            self.inner.upcoming_calendar_events().await
        }
        async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
            self.inner.read_safe_clipboard().await
        }
        async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
            self.inner.run_vision_ocr_on_image_path(image_path).await
        }
        async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
            self.inner.send_native_notification(title, body).await
        }
    }

    let tmp_dir = TempDirGuard::new("backtext_radial_ctx_test");
    let mut ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let mock_sensors = Arc::new(ScreenContextMockSensors {
        inner: ctrl.sensors.clone(),
        shot: Mutex::new(WindowScreenshotOcr {
            ok: true,
            app_name: Some("Linear".into()),
            window_title: Some("ENG-412 Radial HUD".into()),
            ocr_text: "Ticket ENG-412 assigned to Clara Novak".into(),
            dhash_hex: "0123456789abcdef".into(),
            dhash_u64: 0x0123456789abcdef,
            image_data_url: Some("data:image/jpeg;base64,ZmFrZQ==".into()),
            share_mode: None,
            presenter_hint: None,
        }),
    });
    ctrl.sensors = mock_sensors.clone();

    // 1. Configure Radial HUD + custom polish template & verify set_voice_typing_polish accepts it
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.voice_typing_hud_detail = "radial".into();
    ai.voice_typing_templates.push(DictationPolishTemplate {
        id: "tpl_slack".into(),
        name: "Slack".into(),
        prompt: "Formuliere als lockere, kurze Slack-Nachricht.".into(),
    });
    ctrl.storage.save_ai_settings(&ai).unwrap();

    let polish_res = ctrl
        .dispatch_rpc(
            "set_voice_typing_polish",
            serde_json::json!({ "style": "tpl_slack" }),
        )
        .await
        .unwrap();
    let updated_ai: AiProviderSettings = serde_json::from_value(polish_res).unwrap();
    assert_eq!(updated_ai.voice_typing_polish_style, "tpl_slack");

    // 2. Context-dictation shortcut RPC persists & formats cleanly (including disabling with "")
    let sc_res = ctrl
        .dispatch_rpc(
            "set_voice_typing_context_shortcut",
            serde_json::json!({ "shortcut": "DoubleTap:Command" }),
        )
        .await
        .unwrap();
    assert_eq!(sc_res["shortcut"], "DoubleTap:Command");
    assert_eq!(sc_res["display"], "2× ⌘ Command");
    assert_eq!(
        ctrl.get_telemetry().voice_typing_context_shortcut,
        "2× ⌘ Command"
    );

    let sc_clear = ctrl
        .dispatch_rpc(
            "set_voice_typing_context_shortcut",
            serde_json::json!({ "shortcut": "" }),
        )
        .await
        .unwrap();
    assert_eq!(sc_clear["shortcut"], "");
    assert_eq!(sc_clear["display"], "");

    // 3. Starting Radial dictation defaults to RawOnly, supports session override & cursor math, and captures safe screen context
    let mut rx = ctrl.events.subscribe();
    let started = ctrl
        .dispatch_rpc(
            "toggle_voice_typing",
            serde_json::json!({ "mode": "system", "withScreenContext": true }),
        )
        .await
        .unwrap();
    assert_eq!(started["active"], true);
    assert_eq!(started["with_screen_context"], true);

    let ev = rx.recv().await.unwrap();
    match ev {
        BacktextEvent::VoiceTypingStateChanged {
            active,
            with_screen_context,
            ..
        } => {
            assert!(active);
            assert!(with_screen_context);
        }
        other => panic!("Expected VoiceTypingStateChanged, got {other:?}"),
    }

    // Default radial session starts at Center (RawOnly)
    assert_eq!(
        ctrl.active_dictation
            .lock()
            .as_ref()
            .unwrap()
            .session_polish_override,
        Some(DictationPolishOverride::RawOnly)
    );

    // Session template override RPC selects tpl_slack without mutating saved settings
    let set_tpl = ctrl
        .dispatch_rpc(
            "set_dictation_session_template",
            serde_json::json!({ "templateId": "tpl_slack" }),
        )
        .await
        .unwrap();
    assert_eq!(set_tpl["ok"], true);
    assert_eq!(
        ctrl.active_dictation
            .lock()
            .as_ref()
            .unwrap()
            .session_polish_override,
        Some(DictationPolishOverride::TemplateId("tpl_slack".into()))
    );

    // Native Hold-release cursor resolution: top slice (0) = "clean", center = RawOnly
    ctrl.apply_radial_cursor_selection_if_active(0.0, -90.0, 48.0);
    assert_eq!(
        ctrl.active_dictation
            .lock()
            .as_ref()
            .unwrap()
            .session_polish_override,
        Some(DictationPolishOverride::TemplateId("clean".into()))
    );
    ctrl.apply_radial_cursor_selection_if_active(5.0, 5.0, 48.0);
    assert_eq!(
        ctrl.active_dictation
            .lock()
            .as_ref()
            .unwrap()
            .session_polish_override,
        Some(DictationPolishOverride::RawOnly)
    );

    // Inspect captured screen context handle before cancelling: clean app keeps OCR + image
    let clean_handle = ctrl
        .active_dictation
        .lock()
        .as_mut()
        .unwrap()
        .screen_context_handle
        .take()
        .unwrap();
    let clean_ctx = clean_handle
        .await
        .unwrap()
        .expect("Expected safe screen context");
    assert_eq!(clean_ctx.app_name, "Linear");
    assert!(clean_ctx.ocr_text.contains("ENG-412"));
    assert_eq!(
        clean_ctx.image_data_url.as_deref(),
        Some("data:image/jpeg;base64,ZmFrZQ==")
    );
    ctrl.cancel_dictation().await.unwrap();

    // 4. Privacy Shield secret detection drops raw screenshot image while preserving scrubbed OCR
    *mock_sensors.shot.lock() = WindowScreenshotOcr {
        ok: true,
        app_name: Some("Cursor".into()),
        window_title: Some(".env".into()),
        ocr_text: "ANTHROPIC_API_KEY=sk-ant-api03-abcdefghijklmnopqrstuvwxyz123456".into(),
        dhash_hex: "fedcba9876543210".into(),
        dhash_u64: 0xfedcba9876543210,
        image_data_url: Some("data:image/jpeg;base64,c2VjcmV0".into()),
        share_mode: None,
        presenter_hint: None,
    };
    ctrl.start_dictation_with_options("system", true)
        .await
        .unwrap();
    let secret_handle = ctrl
        .active_dictation
        .lock()
        .as_mut()
        .unwrap()
        .screen_context_handle
        .take()
        .unwrap();
    let secret_ctx = secret_handle
        .await
        .unwrap()
        .expect("Expected scrubbed OCR context when secret is redacted");
    assert!(
        secret_ctx.image_data_url.is_none(),
        "Raw screenshot image MUST be dropped when Privacy Shield detects secrets"
    );
    assert!(!secret_ctx.ocr_text.contains("sk-ant-api03-"));
    ctrl.cancel_dictation().await.unwrap();

    // 5. Privacy Shield blocked app (1Password) completely skips screen context capture
    *mock_sensors.shot.lock() = WindowScreenshotOcr {
        ok: true,
        app_name: Some("1Password".into()),
        window_title: Some("Personal Vault".into()),
        ocr_text: "Master vault secrets".into(),
        dhash_hex: "1111222233334444".into(),
        dhash_u64: 0x1111222233334444,
        image_data_url: Some("data:image/jpeg;base64,dmF1bHQ=".into()),
        share_mode: None,
        presenter_hint: None,
    };
    ctrl.start_dictation_with_options("system", true)
        .await
        .unwrap();
    let blocked_handle = ctrl
        .active_dictation
        .lock()
        .as_mut()
        .unwrap()
        .screen_context_handle
        .take()
        .unwrap();
    let blocked_ctx = blocked_handle.await.unwrap();
    assert!(
        blocked_ctx.is_none(),
        "Blocked Privacy Shield app must return None screen context"
    );
    ctrl.cancel_dictation().await.unwrap();

    // 6. Live meeting screen capture saves frames (even with uniform-background dhash_u64 == 0)
    // and serializes BacktextEvent::ScreenShareCaptured as `screen_share_captured`.
    *mock_sensors.shot.lock() = WindowScreenshotOcr {
        ok: true,
        app_name: Some("Microsoft Teams".into()),
        window_title: Some("Q4 Roadmap Review".into()),
        ocr_text: "Q4 Architecture Milestones\nSlide 1".into(),
        dhash_hex: "0000000000000000".into(),
        dhash_u64: 0,
        image_data_url: Some("data:image/jpeg;base64,c2xpZGUx".into()),
        share_mode: None,
        presenter_hint: None,
    };
    let live = ctrl
        .start_live_meeting(
            None,
            Some("Screen Capture Test".into()),
            Some("Microsoft Teams".into()),
        )
        .unwrap();
    let mut ev_rx = ctrl.events.subscribe();
    let captured = ctrl
        .capture_live_screenshare_if_changed(&live.meeting.id, Some("Microsoft Teams"), false)
        .await
        .unwrap();
    assert!(
        captured,
        "Expected live meeting screen capture to persist slide"
    );
    let detail = ctrl
        .storage
        .get_meeting_detail(&live.meeting.id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.screenshares.len(), 1);
    assert_eq!(
        detail.screenshares[0].slide_title,
        "Q4 Architecture Milestones"
    );
    assert_ne!(detail.screenshares[0].dhash_hex, "0000000000000000");

    let sc_ev = ev_rx.recv().await.unwrap();
    let serialized = serde_json::to_value(&sc_ev).unwrap();
    assert_eq!(serialized["event"], "screen_share_captured");
}

#[tokio::test]
async fn radial_hud_pagination_cap_6_and_wheel_selection_preservation() {
    use super::dictation::{radial_page_slice, MAX_RADIAL_SLICES};
    use backtext_ai::DictationPolishOverride;

    assert_eq!(MAX_RADIAL_SLICES, 6);

    let tmp_dir = TempDirGuard::new("backtext_radial_page");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let templates: Vec<DictationPolishTemplate> = (1..=8)
        .map(|i| DictationPolishTemplate {
            id: format!("tpl_{i}"),
            name: format!("Template {i}"),
            prompt: format!("Prompt {i}"),
        })
        .collect();

    assert_eq!(radial_page_slice(&templates, 0).len(), 6);
    assert_eq!(radial_page_slice(&templates, 0)[0].id, "tpl_1");
    assert_eq!(radial_page_slice(&templates, 1).len(), 2);
    assert_eq!(radial_page_slice(&templates, 1)[0].id, "tpl_7");
    assert_eq!(radial_page_slice(&templates, 1)[1].id, "tpl_8");
    // Wraps safely modulo total pages
    assert_eq!(radial_page_slice(&templates, 2)[0].id, "tpl_1");

    let mut ai_cfg = ctrl.storage.get_ai_settings().unwrap();
    ai_cfg.voice_typing_hud_detail = "radial".into();
    ai_cfg.voice_typing_templates = templates;
    ctrl.storage.save_ai_settings(&ai_cfg).unwrap();

    ctrl.start_dictation_with_options("system", false)
        .await
        .unwrap();

    // Scroll to Page 2 (page = 1) via pageOnly RPC without overwriting selection
    let page_res = ctrl
        .dispatch_rpc(
            "set_dictation_session_template",
            serde_json::json!({ "templateId": null, "page": 1, "pageOnly": true }),
        )
        .await
        .unwrap();
    assert_eq!(page_res["ok"], true);

    // Hold release at 12 o'clock on Page 2 must select tpl_7 (index 0 of Page 2), not tpl_1!
    ctrl.apply_radial_cursor_selection_if_active(0.0, -90.0, 52.0);
    assert_eq!(
        ctrl.active_dictation
            .lock()
            .as_ref()
            .unwrap()
            .session_polish_override,
        Some(DictationPolishOverride::TemplateId("tpl_7".into()))
    );

    // Single-page wheel selection (source="wheel") must be preserved when Hold releases near Center
    let wheel_res = ctrl
        .dispatch_rpc(
            "set_dictation_session_template",
            serde_json::json!({ "templateId": "tpl_3", "page": 0, "source": "wheel" }),
        )
        .await
        .unwrap();
    assert_eq!(wheel_res["ok"], true);
    ctrl.apply_radial_cursor_selection_if_active(4.0, 4.0, 52.0);
    assert_eq!(
        ctrl.active_dictation
            .lock()
            .as_ref()
            .unwrap()
            .session_polish_override,
        Some(DictationPolishOverride::TemplateId("tpl_3".into()))
    );

    // Moving cursor out onto a slice after wheel selection overrides cleanly
    ctrl.apply_radial_cursor_selection_if_active(0.0, -95.0, 52.0);
    assert_eq!(
        ctrl.active_dictation
            .lock()
            .as_ref()
            .unwrap()
            .session_polish_override,
        Some(DictationPolishOverride::TemplateId("tpl_1".into()))
    );

    ctrl.cancel_dictation().await.unwrap();
}

#[test]
fn power_shortcuts_validation_and_display_support_all_combinations() {
    use super::{
        format_shortcut_display, is_modifier_only_shortcut, is_valid_modifier_only_shortcut,
    };

    // Single side-specific modifiers, multi-modifier chords, double-taps, Fn/Right combos, and F13..F20
    for (spec, expected_display) in [
        ("Modifier:Fn", "Fn"),
        ("Modifier:RightOption", "Rechte ⌥"),
        ("Modifier:LeftOption", "Linke ⌥"),
        ("Modifier:Fn+Option", "Fn + ⌥ Option"),
        ("Modifier:Fn+RightOption", "Fn + Rechte ⌥"),
        ("Modifier:LeftControl+LeftOption", "Linke ⌃ + Linke ⌥"),
        ("DoubleTap:Fn", "2× Fn"),
        ("DoubleTap:RightOption", "2× Rechte ⌥"),
        ("Fn+Space", "Fn + Space"),
        ("RightOption+D", "Rechte ⌥ + D"),
        ("Fn+Command+V", "Fn + ⌘ Command + V"),
        ("F13", "F13"),
        ("F20", "F20"),
    ] {
        assert!(
            is_modifier_only_shortcut(spec),
            "expected native watcher routing for {spec}"
        );
        assert!(
            is_valid_modifier_only_shortcut(spec),
            "expected valid power shortcut for {spec}"
        );
        assert_eq!(format_shortcut_display(spec), expected_display);
    }

    // Standard Carbon global shortcuts stay routed to tauri-plugin-global-shortcut
    for standard in ["Alt+Space", "Alt+Shift+D", "CommandOrControl+Shift+K", "F5"] {
        assert!(
            !is_modifier_only_shortcut(standard),
            "standard shortcut {standard} should use Carbon global shortcut"
        );
    }

    // Invalid specs are rejected cleanly
    for invalid in [
        "Modifier:",
        "Modifier:Fn+Fn",
        "Modifier:Bogus",
        "DoubleTap:Fn+Option",
        "DoubleTap:InvalidKey",
        "Fn+NotAKey",
        "F21",
        "Space",
    ] {
        assert!(
            !is_valid_modifier_only_shortcut(invalid),
            "expected invalid rejection for {invalid}"
        );
    }
}

#[tokio::test]
async fn dictation_audio_ducking_and_meeting_auto_mute_lifecycle_is_safe() {
    use backtext_platform::{
        ActiveWindowObservation, AudioDuckSnapshot, AudioEnvironmentSignal, CalendarMeetingEvent,
        DictationCaptureResult, DualAudioCaptureChunk, DualAudioStreamSession, MeetingMuteSnapshot,
        SafeClipboardObservation, WindowScreenshotOcr,
    };

    struct AudioAndMeetingMockSensors {
        inner: Arc<dyn PlatformSensors>,
        already_muted_in_meeting: Mutex<bool>,
        log: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl PlatformSensors for AudioAndMeetingMockSensors {
        async fn check_permissions(&self) -> PermissionStatus {
            self.inner.check_permissions().await
        }
        async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
            self.inner.request_permission(kind).await
        }
        async fn open_permission_settings(&self, kind: &str) -> Result<()> {
            self.inner.open_permission_settings(kind).await
        }
        async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
            self.inner.observe_active_window().await
        }
        async fn capture_window_screenshot_ocr(
            &self,
            include_image: bool,
        ) -> Result<WindowScreenshotOcr> {
            self.inner
                .capture_window_screenshot_ocr(include_image)
                .await
        }
        async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
            self.inner.observe_audio_environment().await
        }
        async fn record_dual_audio_chunk(
            &self,
            out_dir: &str,
            duration_secs: u64,
        ) -> Result<DualAudioCaptureChunk> {
            self.inner
                .record_dual_audio_chunk(out_dir, duration_secs)
                .await
        }
        async fn start_dual_audio_stream(
            &self,
            out_dir: &str,
            chunk_secs: u64,
        ) -> Result<DualAudioStreamSession> {
            self.inner
                .start_dual_audio_stream(out_dir, chunk_secs)
                .await
        }
        async fn start_dictation_capture(
            &self,
            _out_wav_path: &str,
        ) -> Result<DictationCaptureSession> {
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let _ = stop_rx.await;
                let _ = done_tx.send(DictationCaptureResult {
                    wav_path: None,
                    duration_ms: 250,
                    simulated_text: Some("Test Diktat".into()),
                    error: None,
                });
            });
            Ok(
                DictationCaptureSession::new(stop_tx, done_rx)
                    .with_target_app(Some("Notes".into())),
            )
        }
        async fn restore_app_focus(&self, _pid: i32) -> Result<bool> {
            Ok(false)
        }
        async fn paste_text_at_cursor(&self, _text: &str) -> Result<bool> {
            Ok(true)
        }
        async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
            self.inner.record_mic_wav(out_path, duration_secs).await
        }
        async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
            self.inner.upcoming_calendar_events().await
        }
        async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
            self.inner.read_safe_clipboard().await
        }
        async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
            self.inner.run_vision_ocr_on_image_path(image_path).await
        }
        async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
            self.inner.send_native_notification(title, body).await
        }
        async fn duck_system_audio(&self, mode: &str) -> Result<AudioDuckSnapshot> {
            self.log.lock().push(format!("audio_duck:{mode}"));
            Ok(AudioDuckSnapshot {
                changed: true,
                device_id: 42,
                prev_volume: 0.75,
                prev_muted: false,
                applied_mode: mode.to_string(),
            })
        }
        async fn restore_system_audio(&self, snapshot: &AudioDuckSnapshot) -> Result<bool> {
            self.log.lock().push(format!(
                "audio_restore:{}:{:.2}",
                snapshot.applied_mode, snapshot.prev_volume
            ));
            Ok(true)
        }
        async fn mute_active_meeting(&self) -> Result<MeetingMuteSnapshot> {
            let already = *self.already_muted_in_meeting.lock();
            self.log
                .lock()
                .push(format!("meeting_mute:already={already}"));
            if already {
                Ok(MeetingMuteSnapshot {
                    changed: false,
                    already_muted: true,
                    pid: 9001,
                    app_name: "zoom.us".into(),
                    method: "ax_menubar".into(),
                })
            } else {
                Ok(MeetingMuteSnapshot {
                    changed: true,
                    already_muted: false,
                    pid: 9001,
                    app_name: "zoom.us".into(),
                    method: "ax_menubar".into(),
                })
            }
        }
        async fn unmute_active_meeting(&self, snapshot: &MeetingMuteSnapshot) -> Result<bool> {
            self.log.lock().push(format!(
                "meeting_unmute:{}:{}",
                snapshot.app_name, snapshot.pid
            ));
            Ok(true)
        }
    }

    let tmp_dir = TempDirGuard::new("backtext_audio_meeting_test");
    let mut ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let sensors = Arc::new(AudioAndMeetingMockSensors {
        inner: ctrl.sensors.clone(),
        already_muted_in_meeting: Mutex::new(false),
        log: log.clone(),
    });
    ctrl.sensors = sensors.clone();

    // 1. Default modes (`duck` + `during_dictation`): ducks + mutes on start, restores BOTH on stop
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.voice_typing_polish_mode = "off".into();
    ctrl.storage.save_ai_settings(&ai).unwrap();

    ctrl.start_dictation("system").await.unwrap();
    ctrl.stop_dictation().await.unwrap();
    {
        let entries = log.lock().clone();
        assert!(entries.contains(&"audio_duck:duck".to_string()));
        assert!(entries.contains(&"meeting_mute:already=false".to_string()));
        assert!(entries.contains(&"audio_restore:duck:0.75".to_string()));
        assert!(entries.contains(&"meeting_unmute:zoom.us:9001".to_string()));
    }
    log.lock().clear();

    // 2. If user was ALREADY muted in the meeting, backtext must NEVER unmute them on stop!
    *sensors.already_muted_in_meeting.lock() = true;
    ctrl.start_dictation("system").await.unwrap();
    ctrl.cancel_dictation().await.unwrap();
    {
        let entries = log.lock().clone();
        assert!(entries.contains(&"audio_duck:duck".to_string()));
        assert!(entries.contains(&"audio_restore:duck:0.75".to_string()));
        assert!(entries.contains(&"meeting_mute:already=true".to_string()));
        assert!(
            !entries.iter().any(|e| e.starts_with("meeting_unmute:")),
            "must never unmute a user who was already muted: {entries:?}"
        );
    }
    log.lock().clear();

    // 3. `stay_muted` + `mute` mode: mutes audio + mutes meeting, restores audio ONLY, leaves meeting muted
    *sensors.already_muted_in_meeting.lock() = false;
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.voice_typing_media_behavior = "mute".into();
    ai.voice_typing_meeting_mute = "stay_muted".into();
    ctrl.storage.save_ai_settings(&ai).unwrap();

    ctrl.start_dictation("system").await.unwrap();
    ctrl.stop_dictation().await.unwrap();
    {
        let entries = log.lock().clone();
        assert!(entries.contains(&"audio_duck:mute".to_string()));
        assert!(entries.contains(&"audio_restore:mute:0.75".to_string()));
        assert!(entries.contains(&"meeting_mute:already=false".to_string()));
        assert!(
            !entries.iter().any(|e| e.starts_with("meeting_unmute:")),
            "stay_muted mode must not unmute after dictation: {entries:?}"
        );
    }
    log.lock().clear();

    // 4. Both `off`: neither audio ducking nor meeting mute is invoked
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.voice_typing_media_behavior = "off".into();
    ai.voice_typing_meeting_mute = "off".into();
    ctrl.storage.save_ai_settings(&ai).unwrap();

    ctrl.start_dictation("system").await.unwrap();
    ctrl.cancel_dictation().await.unwrap();
    assert!(
        log.lock().is_empty(),
        "off modes must not call audio/meeting sensors"
    );
}

#[tokio::test]
async fn ambient_tick_enforces_privacy_gate_before_ocr_and_logs_sanitized_diagnostics() {
    use crate::daemon_loop::{
        process_ambient_clipboard_tick, process_ambient_window_tick, AmbientTickState,
    };
    use backtext_platform::{
        ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent,
        DualAudioCaptureChunk, DualAudioStreamSession, SafeClipboardObservation,
        WindowScreenshotOcr,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ContextDiagMockSensors {
        inner: Arc<dyn PlatformSensors>,
        obs: Mutex<ActiveWindowObservation>,
        shot: Mutex<WindowScreenshotOcr>,
        clip: Mutex<Option<SafeClipboardObservation>>,
        ocr_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl PlatformSensors for ContextDiagMockSensors {
        async fn check_permissions(&self) -> PermissionStatus {
            self.inner.check_permissions().await
        }
        async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
            self.inner.request_permission(kind).await
        }
        async fn open_permission_settings(&self, kind: &str) -> Result<()> {
            self.inner.open_permission_settings(kind).await
        }
        async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
            Ok(self.obs.lock().clone())
        }
        async fn capture_window_screenshot_ocr(
            &self,
            _include_image: bool,
        ) -> Result<WindowScreenshotOcr> {
            self.ocr_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.shot.lock().clone())
        }
        async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
            self.inner.observe_audio_environment().await
        }
        async fn record_dual_audio_chunk(
            &self,
            out_dir: &str,
            duration_secs: u64,
        ) -> Result<DualAudioCaptureChunk> {
            self.inner
                .record_dual_audio_chunk(out_dir, duration_secs)
                .await
        }
        async fn start_dual_audio_stream(
            &self,
            out_dir: &str,
            chunk_secs: u64,
        ) -> Result<DualAudioStreamSession> {
            self.inner
                .start_dual_audio_stream(out_dir, chunk_secs)
                .await
        }
        async fn start_dictation_capture(
            &self,
            out_wav_path: &str,
        ) -> Result<DictationCaptureSession> {
            self.inner.start_dictation_capture(out_wav_path).await
        }
        async fn restore_app_focus(&self, pid: i32) -> Result<bool> {
            self.inner.restore_app_focus(pid).await
        }
        async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
            self.inner.paste_text_at_cursor(text).await
        }
        async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
            self.inner.record_mic_wav(out_path, duration_secs).await
        }
        async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
            self.inner.upcoming_calendar_events().await
        }
        async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
            Ok(self.clip.lock().clone())
        }
        async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
            self.inner.run_vision_ocr_on_image_path(image_path).await
        }
        async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
            self.inner.send_native_notification(title, body).await
        }
    }

    let tmp_dir = TempDirGuard::new("backtext_context_diag_test");
    let mut ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let ocr_calls = Arc::new(AtomicUsize::new(0));
    let sensors = Arc::new(ContextDiagMockSensors {
        inner: ctrl.sensors.clone(),
        obs: Mutex::new(ActiveWindowObservation {
            window_id: 1001,
            app_bundle_id: "com.1password.1password".into(),
            app_name: "1Password".into(),
            window_title: "Vault — Production Master Key".into(),
            browser_url: None,
            visible_text: "MasterPassword123".into(),
            dhash_u64: 0,
            extraction_method: ExtractionMethod::Accessibility,
            is_private_browsing: false,
            is_secure_field_focused: false,
            detected_screen_share_presenter: None,
            detected_active_speaker_tile: None,
        }),
        shot: Mutex::new(WindowScreenshotOcr {
            ok: true,
            app_name: Some("Google Chrome".into()),
            window_title: Some("Architecture RFC — GitHub".into()),
            ocr_text: "Detailed architecture review discussing backtext ambient context validation and Vision OCR quality.".into(),
            dhash_hex: "fedcba9876543210".into(),
            dhash_u64: 0xfedcba9876543210,
            image_data_url: None,
            share_mode: None,
            presenter_hint: None,
        }),
        clip: Mutex::new(None),
        ocr_calls: ocr_calls.clone(),
    });
    ctrl.sensors = sensors.clone();

    let perms = PermissionStatus {
        platform: "macos".into(),
        accessibility_granted: true,
        screen_capture_granted: true,
        microphone_granted: true,
        calendar_granted: true,
        idle_seconds: 0,
        screen_locked: false,
    };
    let mut state = AmbientTickState::default();

    // 1. Blocked app (1Password) at 4s AND 8s dwell must NEVER invoke Vision OCR or leak title
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    assert_eq!(
        ocr_calls.load(Ordering::SeqCst),
        0,
        "Privacy-blocked app must NEVER trigger Vision OCR"
    );
    let diags = ctrl.list_context_diagnostics();
    assert_eq!(diags.len(), 2);
    assert_eq!(diags[0].decision, "blocked_by_privacy");
    assert!(!diags[0].ocr_triggered);
    assert_eq!(
        diags[0].ocr_reason.as_deref(),
        Some("skipped_privacy_blocked")
    );
    assert!(diags[0].window_title.is_none());
    assert!(diags[0].browser_url.is_none());
    assert_eq!(diags[0].url_status, "redacted");

    // 2. Blocked banking domain also blocks BEFORE OCR and never leaks sensitive URL/query token
    *sensors.obs.lock() = ActiveWindowObservation {
        window_id: 1002,
        app_bundle_id: "com.google.Chrome".into(),
        app_name: "Google Chrome".into(),
        window_title: "Online Banking — ING".into(),
        browser_url: Some("https://banking.ing.de/konto?token=supersecret999".into()),
        visible_text: "Kontostand".into(),
        dhash_u64: 0,
        extraction_method: ExtractionMethod::Accessibility,
        is_private_browsing: false,
        is_secure_field_focused: false,
        detected_screen_share_presenter: None,
        detected_active_speaker_tile: None,
    };
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    assert_eq!(
        ocr_calls.load(Ordering::SeqCst),
        0,
        "Privacy-blocked domain must NEVER trigger Vision OCR"
    );
    let bank_diag = &ctrl.list_context_diagnostics()[0];
    assert_eq!(bank_diag.decision, "blocked_by_privacy");
    assert!(bank_diag.browser_url.is_none());
    assert!(!bank_diag.reason.contains("supersecret999"));

    // 3. Allowed sparse-AX browser without URL -> flags missing_automation_or_unavailable & triggers OCR IMMEDIATELY at 4s, then 8s sparse-AX merges as duplicate
    *sensors.obs.lock() = ActiveWindowObservation {
        window_id: 1003,
        app_bundle_id: "com.google.Chrome".into(),
        app_name: "Google Chrome".into(),
        window_title: "Architecture RFC — GitHub".into(),
        browser_url: None,
        visible_text: "Short AX text".into(),
        dhash_u64: 0,
        extraction_method: ExtractionMethod::Accessibility,
        is_private_browsing: false,
        is_secure_field_focused: false,
        detected_screen_share_presenter: None,
        detected_active_speaker_tile: None,
    };
    // Tick 1 (4s): runs Vision OCR immediately and accepts rich OCR text
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 1);
    let tick4 = &ctrl.list_context_diagnostics()[0];
    assert_eq!(tick4.decision, "accepted");
    assert!(tick4.ocr_triggered);
    assert_eq!(tick4.ocr_reason.as_deref(), Some("ran_4s_sparse_ax"));
    assert_eq!(tick4.extraction_method, "vision_ocr");
    assert_eq!(tick4.ax_char_count, "Short AX text".chars().count());
    assert!(tick4.final_char_count > 60);
    assert_eq!(tick4.url_status, "missing_automation_or_unavailable");

    // Tick 2 (8s): sparse AX merges into the existing Vision OCR snapshot instead of inserting a stub
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 1);
    let tick8 = &ctrl.list_context_diagnostics()[0];
    assert_eq!(tick8.decision, "merged_duplicate");
    assert!(!tick8.ocr_triggered);
    assert_eq!(
        tick8.ocr_reason.as_deref(),
        Some("waiting_next_24s_interval")
    );

    // 4. Apple Notes ("Notizen" containing "zen") must report url_status="not_browser", and Firefox without URL reports "unavailable_ax_browser"
    *sensors.obs.lock() = ActiveWindowObservation {
        window_id: 1004,
        app_bundle_id: "com.apple.Notes".into(),
        app_name: "Notizen".into(),
        window_title: "Reiseplanung".into(),
        browser_url: None,
        visible_text: "Dies ist eine ausführliche Notiz über die geplante Reise nach Edinburgh und die Flugzeiten für unseren nächsten Urlaub im Frühling 2026.".into(),
        dhash_u64: 0,
        extraction_method: ExtractionMethod::Accessibility,
        is_private_browsing: false,
        is_secure_field_focused: false,
        detected_screen_share_presenter: None,
        detected_active_speaker_tile: None,
    };
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    let notes_diag = &ctrl.list_context_diagnostics()[0];
    assert_eq!(notes_diag.decision, "accepted");
    assert_eq!(notes_diag.url_status, "not_browser");

    *sensors.obs.lock() = ActiveWindowObservation {
        window_id: 1005,
        app_bundle_id: "org.mozilla.firefox".into(),
        app_name: "Firefox".into(),
        window_title: "PR #29 — GitHub".into(),
        browser_url: None,
        visible_text: "Short".into(),
        dhash_u64: 0,
        extraction_method: ExtractionMethod::Accessibility,
        is_private_browsing: false,
        is_secure_field_focused: false,
        detected_screen_share_presenter: None,
        detected_active_speaker_tile: None,
    };
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    let ff_diag = &ctrl.list_context_diagnostics()[0];
    assert_eq!(ff_diag.url_status, "unavailable_ax_browser");

    // 5. Concealed clipboard logs once as privacy-blocked without leaking secret text; identical change_count skips duplicates across app switch
    let clip_items_before = ctrl.storage.list_clipboard_items(50).unwrap().len();
    *sensors.clip.lock() = Some(SafeClipboardObservation {
        source_app: "1Password".into(),
        source_bundle_id: "com.1password.1password".into(),
        text: "TopSecretVaultPass!42".into(),
        is_concealed: true,
        change_count: Some(10),
    });
    let count_before = ctrl.list_context_diagnostics().len();
    process_ambient_clipboard_tick(&ctrl, &mut state).await;
    // App focus changed while change_count stayed 10 -> MUST NOT spam another entry
    sensors.clip.lock().as_mut().unwrap().source_app = "Firefox".into();
    process_ambient_clipboard_tick(&ctrl, &mut state).await;
    let after_clip = ctrl.list_context_diagnostics();
    assert_eq!(after_clip.len(), count_before + 1);
    assert_eq!(after_clip[0].source, "clipboard");
    assert_eq!(after_clip[0].decision, "blocked_by_privacy");
    assert!(!after_clip[0].reason.contains("TopSecretVaultPass"));

    // 6. Copying normal text while active window is privacy-blocked (1Password / excluded Safari) MUST be blocked!
    *sensors.obs.lock() = ActiveWindowObservation {
        window_id: 1001,
        app_bundle_id: "com.1password.1password".into(),
        app_name: "1Password".into(),
        window_title: "Private Vault".into(),
        browser_url: None,
        visible_text: "".into(),
        dhash_u64: 0,
        extraction_method: ExtractionMethod::Accessibility,
        is_private_browsing: false,
        is_secure_field_focused: false,
        detected_screen_share_presenter: None,
        detected_active_speaker_tile: None,
    };
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    *sensors.clip.lock() = Some(SafeClipboardObservation {
        source_app: "Safari".into(),
        source_bundle_id: "com.apple.Safari".into(),
        text: "Geheime Seite kopiert".into(),
        is_concealed: false,
        change_count: Some(11),
    });
    process_ambient_clipboard_tick(&ctrl, &mut state).await;
    let active_blocked_clip = &ctrl.list_context_diagnostics()[0];
    assert_eq!(active_blocked_clip.source, "clipboard");
    assert_eq!(active_blocked_clip.decision, "blocked_by_privacy");
    let clip_items_after_step6 = ctrl.storage.list_clipboard_items(50).unwrap();
    assert_eq!(clip_items_after_step6.len(), clip_items_before);
    assert!(!clip_items_after_step6
        .iter()
        .any(|c| c.text_preview.contains("Geheime Seite kopiert")));

    // 7. Switching to allowed Notes clears active window lock, while clipboard from excluded Safari rule is STILL blocked
    ctrl.dispatch_rpc(
        "set_privacy_app_included",
        serde_json::json!({
            "name": "Safari",
            "bundleId": "com.apple.Safari",
            "included": false
        }),
    )
    .await
    .unwrap();
    *sensors.obs.lock() = ActiveWindowObservation {
        window_id: 1004,
        app_bundle_id: "com.apple.Notes".into(),
        app_name: "Notizen".into(),
        window_title: "Reiseplanung".into(),
        browser_url: None,
        visible_text: "Dies ist eine ausführliche Notiz über die geplante Reise nach Edinburgh und die Flugzeiten für unseren nächsten Urlaub im Frühling 2026.".into(),
        dhash_u64: 0,
        extraction_method: ExtractionMethod::Accessibility,
        is_private_browsing: false,
        is_secure_field_focused: false,
        detected_screen_share_presenter: None,
        detected_active_speaker_tile: None,
    };
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    *sensors.clip.lock() = Some(SafeClipboardObservation {
        source_app: "Safari".into(),
        source_bundle_id: "com.apple.Safari".into(),
        text: "Noch etwas aus Safari kopiert".into(),
        is_concealed: false,
        change_count: Some(12),
    });
    process_ambient_clipboard_tick(&ctrl, &mut state).await;
    let safari_clip_diag = &ctrl.list_context_diagnostics()[0];
    assert_eq!(safari_clip_diag.decision, "blocked_by_privacy");
    let clip_items_after_step7 = ctrl.storage.list_clipboard_items(50).unwrap();
    assert_eq!(clip_items_after_step7.len(), clip_items_before);
    assert!(!clip_items_after_step7
        .iter()
        .any(|c| c.text_preview.contains("Noch etwas aus Safari kopiert")));

    // 8. RPC list/clear & purge_recent_context wipe in-memory diagnostics cleanly
    let listed = ctrl
        .dispatch_rpc("list_context_diagnostics", serde_json::json!({}))
        .await
        .unwrap();
    assert!(listed.as_array().unwrap().len() >= 8);

    ctrl.dispatch_rpc("purge_recent_context", serde_json::json!({ "minutes": 15 }))
        .await
        .unwrap();
    assert!(ctrl.list_context_diagnostics().is_empty());
}

#[tokio::test]
async fn pending_hold_release_and_context_task_scan_with_meeting_deferral_work() {
    let tmp_dir = TempDirGuard::new("backtext_ctx_task_ctrl_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();

    // 1. Key release arriving while dictation_starting is true records pending_hold_release
    ctrl.dictation_starting
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(ctrl.is_dictation_active_or_starting());
    ctrl.finish_voice_typing_hold().await.unwrap();
    assert!(ctrl
        .pending_hold_release
        .load(std::sync::atomic::Ordering::SeqCst));
    ctrl.dictation_starting
        .store(false, std::sync::atomic::Ordering::SeqCst);
    ctrl.pending_hold_release
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(!ctrl.is_dictation_active_or_starting());

    // 2. High-confidence snapshot scan persists a context task and defers notification during active meetings
    let mut profile = ctrl.storage.get_user_profile().unwrap();
    profile.display_name = "Luka Asceric".into();
    profile.email = Some("luka@example.com".into());
    ctrl.storage.save_user_profile(&profile).unwrap();

    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.context_tasks_enabled = true;
    ai.context_tasks_mode = "offline_only".into();
    ai.context_tasks_strictness = "very_strict".into();
    ai.context_tasks_notify = true;
    ctrl.storage.save_ai_settings(&ai).unwrap();

    *ctrl.capture_status.lock() = CaptureStatus::RecordingMeeting {
        meeting_id: "mtg_live_defer".into(),
        meeting_title: "Live Call".into(),
        started_at: Utc::now(),
    };

    ctrl.storage
        .insert_context_snapshot(&ContextSnapshot {
            id: "snap_task_ctrl_1".into(),
            episode_id: None,
            app_bundle_id: "com.apple.mail".into(),
            app_name: "Mail".into(),
            window_title: "Re: Vertrag".into(),
            browser_url: None,
            extraction_method: ExtractionMethod::Accessibility,
            captured_at: Utc::now(),
            dwell_ms: 14_000,
            relevance_score: 0.9,
            project_tag: Some("Legal".into()),
            extracted_text:
                "Hallo Luka, kannst du mir bis morgen den Vertrag unterschrieben schicken?".into(),
            dhash_hex: "0011223344556677".into(),
            redacted_secrets_count: 0,
        })
        .unwrap();

    let mut rx = ctrl.events.subscribe();
    let (created, _completed) = ctrl.scan_recent_context_for_tasks_now().await.unwrap();
    assert!(!created.is_empty());
    assert!(created.iter().all(|t| t.notified_at.is_none()));

    // No NativeNotificationRequested emitted while meeting recording is active
    let mut emitted_notify_while_busy = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, BacktextEvent::NativeNotificationRequested { .. }) {
            emitted_notify_while_busy = true;
        }
    }
    assert!(!emitted_notify_while_busy);

    // Returning to Active status flushes deferred task notification with open_route = today:context-tasks
    *ctrl.capture_status.lock() = CaptureStatus::Active;
    ctrl.maybe_dispatch_context_task_notifications(false);

    let mut routes = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let BacktextEvent::NativeNotificationRequested { open_route, .. } = ev {
            routes.push(open_route);
        }
    }
    assert!(routes
        .iter()
        .any(|r| r.as_deref() == Some("tasks:suggestions")));
}

#[tokio::test]
async fn hold_and_toggle_dictation_triggers_handle_fast_slow_and_escape_cycles() {
    use backtext_platform::{
        ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent,
        DualAudioCaptureChunk, DualAudioStreamSession, SafeClipboardObservation,
        WindowScreenshotOcr,
    };

    struct DictationHoldMockSensors {
        inner: Arc<dyn PlatformSensors>,
        startup_delay_ms: Mutex<u64>,
        pasted_texts: Arc<Mutex<Vec<String>>>,
        simulated_text: Mutex<String>,
    }

    #[async_trait::async_trait]
    impl PlatformSensors for DictationHoldMockSensors {
        async fn check_permissions(&self) -> PermissionStatus {
            self.inner.check_permissions().await
        }
        async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
            self.inner.request_permission(kind).await
        }
        async fn open_permission_settings(&self, kind: &str) -> Result<()> {
            self.inner.open_permission_settings(kind).await
        }
        async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
            self.inner.observe_active_window().await
        }
        async fn capture_window_screenshot_ocr(
            &self,
            include_image: bool,
        ) -> Result<WindowScreenshotOcr> {
            self.inner
                .capture_window_screenshot_ocr(include_image)
                .await
        }
        async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
            self.inner.observe_audio_environment().await
        }
        async fn record_dual_audio_chunk(
            &self,
            out_dir: &str,
            duration_secs: u64,
        ) -> Result<DualAudioCaptureChunk> {
            self.inner
                .record_dual_audio_chunk(out_dir, duration_secs)
                .await
        }
        async fn start_dual_audio_stream(
            &self,
            out_dir: &str,
            chunk_secs: u64,
        ) -> Result<DualAudioStreamSession> {
            self.inner
                .start_dual_audio_stream(out_dir, chunk_secs)
                .await
        }
        async fn start_dictation_capture(
            &self,
            _out_wav_path: &str,
        ) -> Result<DictationCaptureSession> {
            let delay = *self.startup_delay_ms.lock();
            if delay > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            let text = self.simulated_text.lock().clone();
            tokio::spawn(async move {
                let _ = stop_rx.await;
                let _ = done_tx.send(backtext_platform::DictationCaptureResult {
                    wav_path: None,
                    duration_ms: 450,
                    simulated_text: Some(text),
                    error: None,
                });
            });
            Ok(DictationCaptureSession::new(stop_tx, done_rx)
                .with_target_app(Some("Mail".to_string())))
        }
        async fn restore_app_focus(&self, _pid: i32) -> Result<bool> {
            Ok(true)
        }
        async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
            self.pasted_texts.lock().push(text.to_string());
            Ok(true)
        }
        async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
            self.inner.record_mic_wav(out_path, duration_secs).await
        }
        async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
            self.inner.upcoming_calendar_events().await
        }
        async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
            self.inner.read_safe_clipboard().await
        }
        async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
            self.inner.run_vision_ocr_on_image_path(image_path).await
        }
        async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
            self.inner.send_native_notification(title, body).await
        }
    }

    let tmp_dir = TempDirGuard::new("backtext_hold_toggle_ctrl_test");
    let mut ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.voice_typing_ai_polish = false;
    ctrl.storage.save_ai_settings(&ai).unwrap();

    let pasted_texts = Arc::new(Mutex::new(Vec::new()));
    let sensors = Arc::new(DictationHoldMockSensors {
        inner: ctrl.sensors.clone(),
        startup_delay_ms: Mutex::new(0),
        pasted_texts: pasted_texts.clone(),
        simulated_text: Mutex::new("Hallo aus dem Test".into()),
    });
    ctrl.sensors = sensors.clone();

    // 1. Accidental micro-tap (< 80ms) in Hold mode cancels silently and pastes nothing
    assert!(ctrl.start_voice_typing_hold("system").await.unwrap());
    assert!(ctrl.is_dictation_active());
    ctrl.finish_voice_typing_hold().await.unwrap();
    assert!(!ctrl.is_dictation_active());
    assert!(pasted_texts.lock().is_empty());

    // 2. Slow mic startup (120ms) where user releases after 95ms (>= 80ms) while still starting:
    // MUST still transcribe & paste rather than silently cancelling!
    *sensors.startup_delay_ms.lock() = 130;
    *sensors.simulated_text.lock() = "Kurzes Hold Diktat".into();
    let ctrl_start = ctrl.clone();
    let start_task =
        tokio::spawn(async move { ctrl_start.start_voice_typing_hold("system").await });
    tokio::time::sleep(std::time::Duration::from_millis(95)).await;
    ctrl.finish_voice_typing_hold().await.unwrap();
    let _ = start_task.await.unwrap().unwrap();
    assert!(!ctrl.is_dictation_active());
    assert_eq!(pasted_texts.lock().len(), 1);
    assert_eq!(pasted_texts.lock()[0], "Kurzes Hold Diktat");

    // 3. Toggle start + Escape cancel -> next Hold press immediately works and clears stale flags
    *sensors.startup_delay_ms.lock() = 0;
    *sensors.simulated_text.lock() = "Nach Abbruch wieder bereit".into();
    let started = ctrl.toggle_voice_typing("system").await.unwrap();
    assert_eq!(started["active"].as_bool(), Some(true));
    assert!(ctrl.is_dictation_active());
    assert!(ctrl.cancel_dictation().await.unwrap());
    assert!(!ctrl.is_dictation_active());

    assert!(ctrl.start_voice_typing_hold("system").await.unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(95)).await;
    ctrl.finish_voice_typing_hold().await.unwrap();
    assert!(!ctrl.is_dictation_active());
    assert_eq!(pasted_texts.lock().len(), 2);
    assert_eq!(pasted_texts.lock()[1], "Nach Abbruch wieder bereit");
}

#[tokio::test]
async fn outlook_pwa_chrome_only_ax_triggers_ocr_and_extracts_task_on_merged_dwell() {
    use crate::daemon_loop::{process_ambient_window_tick, AmbientTickState};
    use backtext_platform::{
        ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent,
        DualAudioCaptureChunk, DualAudioStreamSession, SafeClipboardObservation,
        WindowScreenshotOcr,
    };

    struct OutlookPwaSensors {
        inner: Arc<dyn PlatformSensors>,
        obs: ActiveWindowObservation,
        shot: WindowScreenshotOcr,
    }

    #[async_trait::async_trait]
    impl PlatformSensors for OutlookPwaSensors {
        async fn check_permissions(&self) -> PermissionStatus {
            self.inner.check_permissions().await
        }
        async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
            self.inner.request_permission(kind).await
        }
        async fn open_permission_settings(&self, kind: &str) -> Result<()> {
            self.inner.open_permission_settings(kind).await
        }
        async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
            Ok(self.obs.clone())
        }
        async fn capture_window_screenshot_ocr(
            &self,
            _include_image: bool,
        ) -> Result<WindowScreenshotOcr> {
            Ok(self.shot.clone())
        }
        async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
            self.inner.observe_audio_environment().await
        }
        async fn record_dual_audio_chunk(
            &self,
            out_dir: &str,
            duration_secs: u64,
        ) -> Result<DualAudioCaptureChunk> {
            self.inner
                .record_dual_audio_chunk(out_dir, duration_secs)
                .await
        }
        async fn start_dual_audio_stream(
            &self,
            out_dir: &str,
            chunk_secs: u64,
        ) -> Result<DualAudioStreamSession> {
            self.inner
                .start_dual_audio_stream(out_dir, chunk_secs)
                .await
        }
        async fn start_dictation_capture(
            &self,
            out_wav_path: &str,
        ) -> Result<DictationCaptureSession> {
            self.inner.start_dictation_capture(out_wav_path).await
        }
        async fn restore_app_focus(&self, pid: i32) -> Result<bool> {
            self.inner.restore_app_focus(pid).await
        }
        async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
            self.inner.paste_text_at_cursor(text).await
        }
        async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
            self.inner.record_mic_wav(out_path, duration_secs).await
        }
        async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
            self.inner.upcoming_calendar_events().await
        }
        async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
            Ok(None)
        }
        async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
            self.inner.run_vision_ocr_on_image_path(image_path).await
        }
        async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
            self.inner.send_native_notification(title, body).await
        }
    }

    let tmp_dir = TempDirGuard::new("backtext_outlook_pwa_test");
    let mut ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();

    let mut profile = ctrl.storage.get_user_profile().unwrap();
    profile.display_name = "Luka Asceric".into();
    profile.email = Some("luka@example.com".into());
    ctrl.storage.save_user_profile(&profile).unwrap();

    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.context_tasks_enabled = true;
    ai.context_tasks_mode = "offline_only".into();
    ai.context_tasks_strictness = "very_strict".into();
    ctrl.storage.save_ai_settings(&ai).unwrap();

    let ax_chrome = "Posteingang · Entwürfe · Gesendete Elemente · Gelöschte Elemente · Archiv · Junk · Neue E-Mail · Antworten · Allen antworten · Weiterleiten · Kategorisieren · Favoriten · Ordner · Einstellungen · Kalender";
    ctrl.sensors = Arc::new(OutlookPwaSensors {
        inner: ctrl.sensors.clone(),
        obs: ActiveWindowObservation {
            window_id: 2026,
            app_bundle_id: "com.microsoft.edgemac.app.eoficlgicibekocmfdomjbfnjmehnhcd".into(),
            app_name: "Outlook (PWA)".into(),
            window_title: "Outlook (PWA)".into(),
            browser_url: None,
            visible_text: ax_chrome.into(),
            dhash_u64: 0x1122334455667788,
            extraction_method: ExtractionMethod::Accessibility,
            is_private_browsing: false,
            is_secure_field_focused: false,
            detected_screen_share_presenter: None,
            detected_active_speaker_tile: None,
        },
        shot: WindowScreenshotOcr {
            ok: true,
            app_name: Some("Outlook (PWA)".into()),
            window_title: Some("Outlook (PWA)".into()),
            ocr_text: "Sehr geehrter Herr Asceric,\nkönnten Sie uns bitte bis Freitag ein Angebot für die Enterprise-Lizenzen zusenden?\nMit freundlichen Grüßen\nMax".into(),
            dhash_hex: "1122334455667788".into(),
            dhash_u64: 0x1122334455667788,
            image_data_url: None,
            share_mode: None,
            presenter_hint: None,
        },
    });

    let perms = PermissionStatus {
        platform: "macos".into(),
        accessibility_granted: true,
        screen_capture_granted: true,
        microphone_granted: true,
        calendar_granted: true,
        idle_seconds: 0,
        screen_locked: false,
    };
    let mut state = AmbientTickState::default();

    // Tick 1 (4s): chrome-only 204-char AX triggers Vision OCR; dwell is 4s so not yet queued for tasks
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    assert_eq!(state.focus_dwell_ms, 4_000);
    assert!(state.pending_task_snapshots.is_empty());
    let d1 = &ctrl.list_context_diagnostics()[0];
    assert!(d1.ocr_triggered);
    assert_eq!(d1.extraction_method, "vision_ocr");

    // Tick 2 (8s): MergedDuplicate updates dwell to 8s and MUST enqueue the Vision OCR snapshot!
    process_ambient_window_tick(&ctrl, &mut state, &perms, false).await;
    assert_eq!(state.focus_dwell_ms, 8_000);
    assert_eq!(state.pending_task_snapshots.len(), 1);

    let batch: Vec<backtext_context::TaskSourceInput> = state
        .pending_task_snapshots
        .drain(..)
        .map(|snap| backtext_context::TaskSourceInput {
            id: snap.id,
            source_kind_hint: None,
            app_bundle_id: snap.app_bundle_id,
            app_name: snap.app_name,
            window_title: snap.window_title,
            browser_url: snap.browser_url,
            text: snap.extracted_text,
            dwell_ms: snap.dwell_ms,
            captured_at: snap.captured_at,
            project_tag: snap.project_tag,
        })
        .collect();
    let saved = ctrl
        .process_context_task_inputs(batch, false)
        .await
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].task.contains("Angebot"));
    assert!(saved[0].confidence >= 0.88);
}

#[tokio::test]
async fn action_item_and_context_auto_completion_track_provenance_and_respect_opt_in() {
    let tmp_dir = TempDirGuard::new("backtext_auto_complete_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();

    // Seed a meeting with one open action item and save it
    let mut meeting = ctrl
        .start_live_meeting(None, Some("Enterprise Sync".into()), Some("Teams".into()))
        .unwrap()
        .meeting;
    meeting.action_items.push(ActionItem {
        id: "ai_offer_1".into(),
        owner: "Ich".into(),
        task: "Angebot für die Enterprise-Lizenzen an Max senden".into(),
        due_hint: Some("Freitag".into()),
        completed: false,
        completed_at: None,
        completion_source: None,
        completion_evidence: None,
        completion_app: None,
    });
    ctrl.storage.save_meeting(&meeting).unwrap();

    // 1. Opt-in disabled by default: completion-only email must NOT mark task complete
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.context_tasks_enabled = true;
    ai.context_tasks_mode = "offline_only".into();
    ai.context_tasks_auto_complete = false;
    ctrl.storage.save_ai_settings(&ai).unwrap();

    let sent_input = backtext_context::TaskSourceInput {
        id: "snap_sent_offer".into(),
        source_kind_hint: Some("email".into()),
        app_bundle_id: "com.microsoft.outlook".into(),
        app_name: "Outlook".into(),
        window_title: "Gesendete Elemente".into(),
        browser_url: None,
        text: "Hallo Max, ich habe das Angebot für die Enterprise-Lizenzen gerade verschickt."
            .into(),
        dwell_ms: 6_000,
        captured_at: Utc::now(),
        project_tag: None,
    };
    let (_, completed_off) = ctrl
        .process_context_task_inputs_full(vec![sent_input.clone()], false)
        .await
        .unwrap();
    assert_eq!(completed_off, 0);

    // 2. Opt-in enabled: auto-completes the meeting action item with full provenance
    ai.context_tasks_auto_complete = true;
    ctrl.storage.save_ai_settings(&ai).unwrap();

    let mut ev_rx = ctrl.events.subscribe();
    let (_, completed_on) = ctrl
        .process_context_task_inputs_full(vec![sent_input], false)
        .await
        .unwrap();
    assert_eq!(completed_on, 1);

    let after_auto = ctrl
        .storage
        .get_meeting_detail(&meeting.id)
        .unwrap()
        .unwrap();
    let item = after_auto
        .meeting
        .action_items
        .iter()
        .find(|a| a.id == "ai_offer_1")
        .unwrap();
    assert!(item.completed);
    assert_eq!(item.completion_source.as_deref(), Some("context_auto"));
    assert_eq!(item.completion_app.as_deref(), Some("Outlook"));
    assert!(item
        .completion_evidence
        .as_deref()
        .unwrap_or("")
        .contains("verschickt"));
    assert!(item.completed_at.is_some());

    // Event emitted
    let mut saw_update_event = false;
    while let Ok(ev) = ev_rx.try_recv() {
        if matches!(ev, BacktextEvent::MeetingActionItemUpdated { .. }) {
            saw_update_event = true;
        }
    }
    assert!(saw_update_event);

    // 3. Reopening manually clears all completion provenance; re-completing sets manual source
    let reopened = ctrl.toggle_action_item(&meeting.id, "ai_offer_1").unwrap();
    let r_item = reopened
        .meeting
        .action_items
        .iter()
        .find(|a| a.id == "ai_offer_1")
        .unwrap();
    assert!(!r_item.completed);
    assert!(r_item.completed_at.is_none());
    assert!(r_item.completion_source.is_none());
    assert!(r_item.completion_evidence.is_none());
    assert!(r_item.completion_app.is_none());

    let manual_done = ctrl.toggle_action_item(&meeting.id, "ai_offer_1").unwrap();
    let m_item = manual_done
        .meeting
        .action_items
        .iter()
        .find(|a| a.id == "ai_offer_1")
        .unwrap();
    assert!(m_item.completed);
    assert_eq!(m_item.completion_source.as_deref(), Some("manual"));
    assert!(m_item.completion_evidence.is_none());
}

#[tokio::test]
async fn ambient_vision_ocr_skips_when_user_idle_and_backs_off_static_screens_to_48s() {
    use crate::daemon_loop::{process_ambient_window_tick, AmbientTickState};
    use backtext_platform::{
        ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent,
        DictationCaptureSession, DualAudioCaptureChunk, DualAudioStreamSession, PermissionStatus,
        PlatformSensors, SafeClipboardObservation, WindowScreenshotOcr,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StaticScreenMockSensors {
        inner: Arc<dyn PlatformSensors>,
        ocr_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl PlatformSensors for StaticScreenMockSensors {
        async fn check_permissions(&self) -> PermissionStatus {
            self.inner.check_permissions().await
        }
        async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
            self.inner.request_permission(kind).await
        }
        async fn open_permission_settings(&self, kind: &str) -> Result<()> {
            self.inner.open_permission_settings(kind).await
        }
        async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
            Ok(ActiveWindowObservation {
                window_id: 2001,
                app_bundle_id: "com.google.Chrome".into(),
                app_name: "Google Chrome".into(),
                window_title: "Static Dashboard — Analytics".into(),
                browser_url: Some("https://analytics.example.com/overview".into()),
                visible_text: "Short AX".into(),
                dhash_u64: 0,
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
                detected_screen_share_presenter: None,
                detected_active_speaker_tile: None,
            })
        }
        async fn capture_window_screenshot_ocr(
            &self,
            _include_image: bool,
        ) -> Result<WindowScreenshotOcr> {
            self.ocr_calls.fetch_add(1, Ordering::SeqCst);
            Ok(WindowScreenshotOcr {
                ok: true,
                app_name: Some("Google Chrome".into()),
                window_title: Some("Static Dashboard — Analytics".into()),
                ocr_text: "Quarterly revenue metrics dashboard showing stable conversion rates and retention trends across all regions.".into(),
                dhash_hex: "1234567890abcdef".into(),
                dhash_u64: 0x1234567890abcdef,
                image_data_url: None,
                share_mode: None,
                presenter_hint: None,
            })
        }
        async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
            self.inner.observe_audio_environment().await
        }
        async fn record_dual_audio_chunk(
            &self,
            out_dir: &str,
            duration_secs: u64,
        ) -> Result<DualAudioCaptureChunk> {
            self.inner
                .record_dual_audio_chunk(out_dir, duration_secs)
                .await
        }
        async fn start_dual_audio_stream(
            &self,
            out_dir: &str,
            chunk_secs: u64,
        ) -> Result<DualAudioStreamSession> {
            self.inner
                .start_dual_audio_stream(out_dir, chunk_secs)
                .await
        }
        async fn start_dictation_capture(
            &self,
            out_wav_path: &str,
        ) -> Result<DictationCaptureSession> {
            self.inner.start_dictation_capture(out_wav_path).await
        }
        async fn restore_app_focus(&self, pid: i32) -> Result<bool> {
            self.inner.restore_app_focus(pid).await
        }
        async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
            self.inner.paste_text_at_cursor(text).await
        }
        async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
            self.inner.record_mic_wav(out_path, duration_secs).await
        }
        async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
            self.inner.upcoming_calendar_events().await
        }
        async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
            Ok(None)
        }
        async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
            self.inner.run_vision_ocr_on_image_path(image_path).await
        }
        async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
            self.inner.send_native_notification(title, body).await
        }
    }

    let tmp_dir = TempDirGuard::new("backtext_ocr_backoff_test");
    let mut ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let ocr_calls = Arc::new(AtomicUsize::new(0));
    ctrl.sensors = Arc::new(StaticScreenMockSensors {
        inner: ctrl.sensors.clone(),
        ocr_calls: ocr_calls.clone(),
    });

    let active_perms = PermissionStatus {
        platform: "macos".into(),
        accessibility_granted: true,
        screen_capture_granted: true,
        microphone_granted: true,
        calendar_granted: true,
        idle_seconds: 0,
        screen_locked: false,
    };
    let idle_perms = PermissionStatus {
        idle_seconds: 20,
        ..active_perms.clone()
    };

    let mut state = AmbientTickState::default();

    // Tick 1 (4s): initial OCR runs and accepts snapshot
    process_ambient_window_tick(&ctrl, &mut state, &active_perms, false).await;
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 1);

    // Advance to 20s dwell (ticks 2..=5: 8s, 12s, 16s, 20s)
    for _ in 0..4 {
        process_ambient_window_tick(&ctrl, &mut state, &active_perms, false).await;
    }
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 1);

    // Tick 6 (24s) while user is idle (>= 12s) -> periodic Vision OCR is skipped!
    process_ambient_window_tick(&ctrl, &mut state, &idle_perms, false).await;
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        ctrl.list_context_diagnostics()[0].ocr_reason.as_deref(),
        Some("skipped_user_idle")
    );

    // Advance to 48s while active -> periodic OCR runs once and sees identical frame (MergedDuplicate)
    for _ in 0..5 {
        process_ambient_window_tick(&ctrl, &mut state, &active_perms, false).await;
    }
    process_ambient_window_tick(&ctrl, &mut state, &active_perms, false).await;
    assert_eq!(state.focus_dwell_ms, 48_000);
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 2);
    assert_eq!(state.consecutive_ocr_duplicates, 1);

    // Advance to 72s (normally a 24s OCR tick) -> backed off to 48s interval because screen was static!
    for _ in 0..6 {
        process_ambient_window_tick(&ctrl, &mut state, &active_perms, false).await;
    }
    assert_eq!(state.focus_dwell_ms, 72_000);
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        ctrl.list_context_diagnostics()[0].ocr_reason.as_deref(),
        Some("waiting_backed_off_48s_interval")
    );

    // Advance to 96s (multiple of 48s) -> backed-off OCR refresh runs again
    for _ in 0..6 {
        process_ambient_window_tick(&ctrl, &mut state, &active_perms, false).await;
    }
    assert_eq!(state.focus_dwell_ms, 96_000);
    assert_eq!(ocr_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn delete_action_item_and_cancel_ai_run_rpc_work_end_to_end() {
    let tmp = TempDirGuard::new("bt_test_v1915_ctrl");
    let ctrl = AppController::open_at(tmp.0.join("test.db")).unwrap();

    let mid = "mtg_del_action_1";
    let mtg = Meeting {
        id: mid.into(),
        title: "Action Delete Test".into(),
        calendar_event_id: None,
        detected_app: "Zoom".into(),
        project_tag: None,
        started_at: Utc::now(),
        ended_at: Some(Utc::now()),
        status: MeetingStatus::Completed,
        template_id: "general".into(),
        prep_brief: None,
        calendar_description: None,
        raw_user_notes: String::new(),
        executive_summary: String::new(),
        enhanced_markdown: String::new(),
        action_items: vec![
            ActionItem {
                id: "act_keep".into(),
                owner: "Ich".into(),
                task: "Keep me".into(),
                due_hint: None,
                completed: false,
                completed_at: None,
                completion_source: None,
                completion_evidence: None,
                completion_app: None,
            },
            ActionItem {
                id: "act_drop".into(),
                owner: "Elena".into(),
                task: "Delete me".into(),
                due_hint: None,
                completed: false,
                completed_at: None,
                completion_source: None,
                completion_evidence: None,
                completion_app: None,
            },
        ],
        participants: vec![],
        transcript_count: 0,
        screenshare_count: 0,
        folder_ids: vec![],
        series_key: None,
        duration_ms: None,
    };
    ctrl.storage.save_meeting(&mtg).unwrap();

    // Delete single meeting action item via RPC
    let resp = ctrl
        .dispatch_rpc(
            "delete_action_item",
            serde_json::json!({ "meetingId": mid, "actionId": "act_drop" }),
        )
        .await
        .unwrap();
    let detail: MeetingDetail = serde_json::from_value(resp).unwrap();
    assert_eq!(detail.meeting.action_items.len(), 1);
    assert_eq!(detail.meeting.action_items[0].id, "act_keep");

    // Register two independent AI runs (chat vs meeting) and cancel only the chat run via RPC
    let (_chat_guard, chat_rx) = ctrl.register_ai_run("chat:thread_a");
    let (_mtg_guard, mtg_rx) = ctrl.register_ai_run("meeting:mtg_1");

    let cancel_chat = ctrl
        .dispatch_rpc(
            "cancel_ai_run",
            serde_json::json!({ "scope": "chat", "targetId": "thread_a" }),
        )
        .await
        .unwrap();
    assert_eq!(cancel_chat["cancelled"], serde_json::json!(true));
    assert!(*chat_rx.borrow());
    assert!(
        !*mtg_rx.borrow(),
        "Cancelling chat run must not cancel active meeting AI run"
    );

    let cancel_mtg = ctrl
        .dispatch_rpc(
            "cancel_ai_run",
            serde_json::json!({ "scope": "meeting", "targetId": "mtg_1" }),
        )
        .await
        .unwrap();
    assert_eq!(cancel_mtg["cancelled"], serde_json::json!(true));
    assert!(*mtg_rx.borrow());
}

async fn create_task_rpc(ctrl: &AppController, args: serde_json::Value) -> Result<ContextTask> {
    let value = ctrl.dispatch_rpc("create_manual_task", args).await?;
    Ok(serde_json::from_value(value)?)
}

#[tokio::test]
async fn manual_task_is_stored_as_accepted_own_commitment_without_notification() {
    let tmp_dir = TempDirGuard::new("backtext_manual_task_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let mut profile = ctrl.storage.get_user_profile().unwrap();
    profile.display_name = "Jörg Müller".into();
    ctrl.storage.save_user_profile(&profile).unwrap();

    let mut rx = ctrl.events.subscribe();
    let task = create_task_rpc(
        &ctrl,
        serde_json::json!({ "task": "  Angebot prüfen  ", "projectTag": " Vertrieb " }),
    )
    .await
    .unwrap();

    assert_eq!(task.task, "Angebot prüfen");
    assert_eq!(task.owner, "Jörg Müller");
    assert_eq!(task.project_tag.as_deref(), Some("Vertrieb"));
    assert_eq!(task.due_hint, None);
    assert_eq!(task.status, "accepted");
    assert_eq!(task.source_kind, "manual");
    assert_eq!(task.extraction_mode, "manual");
    assert_eq!(task.direction, "self_commitment");
    assert_eq!(task.confidence, 1.0);
    assert_eq!(task.source_app, "backtext");
    assert_eq!(task.evidence_quote, "");
    assert!(task.notified_at.is_some());
    assert_eq!(task.expires_at, None);
    assert_eq!(
        task.fingerprint_hash,
        compute_task_fingerprint("manual", "backtext", None, "", "Angebot prüfen")
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(BacktextEvent::ContextTaskUpdated(t)) if t.id == task.id
    ));

    let accepted = ctrl
        .storage
        .list_context_tasks(Some("accepted"), 50)
        .unwrap();
    let stored = accepted.iter().find(|t| t.id == task.id).unwrap();
    assert!(stored.notified_at.is_some());
    let unnotified = ctrl.storage.list_unnotified_context_tasks(0.0, 50).unwrap();
    assert!(unnotified.iter().all(|t| t.id != task.id));

    let delegated = create_task_rpc(
        &ctrl,
        serde_json::json!({ "task": "Folien bauen", "owner": " Max ", "projectTag": "  " }),
    )
    .await
    .unwrap();
    assert_eq!(delegated.owner, "Max");
    assert_eq!(delegated.project_tag, None);

    ctrl.storage.purge_recent_context(15).unwrap();
    let after_purge = ctrl
        .storage
        .list_context_tasks(Some("accepted"), 50)
        .unwrap();
    assert!(after_purge.iter().any(|t| t.id == task.id));
}

#[tokio::test]
async fn every_open_task_stays_in_the_list() {
    let tmp_dir = TempDirGuard::new("backtext_open_tasks_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let mut old = create_task_rpc(&ctrl, serde_json::json!({ "task": "Alte Aufgabe" }))
        .await
        .unwrap();
    old.created_at = Utc::now() - chrono::Duration::days(90);
    ctrl.storage.upsert_context_task(&old, &[]).unwrap();
    for status in ["suggested", "accepted"] {
        for i in 0..60 {
            let task = ContextTask {
                id: format!("{status}_{i}"),
                status: status.into(),
                fingerprint_hash: format!("fp_{status}_{i}"),
                created_at: Utc::now(),
                ..old.clone()
            };
            ctrl.storage.upsert_context_task(&task, &[]).unwrap();
        }
    }

    let missing = serde_json::json!({ "id": "missing" });
    let same = serde_json::json!({ "id": "accepted_0", "status": "accepted" });
    let mut lists = vec![
        serde_json::to_value(ctrl.bootstrap().await.unwrap()).unwrap()["context_tasks"].clone(),
    ];
    for (cmd, args) in [
        ("update_context_task_status", same),
        ("delete_context_task", missing),
        ("purge_expired_context_tasks", Value::Null),
        ("scan_context_tasks_now", Value::Null),
    ] {
        let res = ctrl.dispatch_rpc(cmd, args).await.unwrap();
        lists.push(res.get("tasks").unwrap_or(&res).clone());
    }
    for list in lists {
        let list = list.as_array().unwrap();
        let accepted = list.iter().filter(|t| t["status"] == "accepted").count();
        assert_eq!(accepted, 61);
        assert!(list.iter().any(|t| t["id"] == old.id.as_str()));
    }
}

#[tokio::test]
async fn editing_a_task_of_a_deleted_meeting_fails_in_german() {
    let tmp_dir = TempDirGuard::new("backtext_edit_deleted_meeting_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let err = ctrl
        .edit_action_item("missing", "a1", "Text", None, None)
        .unwrap_err();
    assert_eq!(err.to_string(), "Meeting nicht gefunden");
}

#[tokio::test]
async fn manual_task_rejects_bad_text_and_dates() {
    let tmp_dir = TempDirGuard::new("backtext_manual_task_validation_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let before = ctrl.storage.list_context_tasks(None, 200).unwrap().len();

    for args in [
        serde_json::json!({ "task": "   " }),
        serde_json::json!({ "task": "ä".repeat(501) }),
        serde_json::json!({ "task": "x", "dueDate": "2027-02-30" }),
        serde_json::json!({ "task": "x", "dueDate": "Mittwoch" }),
        serde_json::json!({ "task": "x", "dueDate": "2027-2-3" }),
    ] {
        assert!(
            create_task_rpc(&ctrl, args.clone()).await.is_err(),
            "{args}"
        );
    }
    assert_eq!(
        ctrl.storage.list_context_tasks(None, 200).unwrap().len(),
        before
    );

    let long = create_task_rpc(&ctrl, serde_json::json!({ "task": "ü".repeat(500) }))
        .await
        .unwrap();
    assert_eq!(long.task.chars().count(), 500);
    let dated = create_task_rpc(
        &ctrl,
        serde_json::json!({ "task": "x", "dueDate": "2027-02-28" }),
    )
    .await
    .unwrap();
    assert_eq!(dated.due_hint.as_deref(), Some("2027-02-28"));
}

#[tokio::test]
async fn editing_context_task_keeps_provenance_and_reindexes_the_text() {
    let tmp_dir = TempDirGuard::new("backtext_edit_context_task_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let created = create_task_rpc(
        &ctrl,
        serde_json::json!({ "task": "Zebrastreifen streichen", "dueDate": "2027-03-01" }),
    )
    .await
    .unwrap();
    assert!(ctrl
        .storage
        .set_context_task_screenshot(&created.id, "data:image/png;base64,AAAA")
        .unwrap());
    let doc_id = format!("context_task:{}", created.id);

    let mut rx = ctrl.events.subscribe();
    let value = ctrl
        .dispatch_rpc(
            "edit_context_task",
            serde_json::json!({
                "id": created.id,
                "task": " Giraffengehege planen ",
                "dueHint": "Nächster Sync",
                "owner": "Max",
                "projectTag": "Zoo",
            }),
        )
        .await
        .unwrap();
    let edited: ContextTask = serde_json::from_value(value).unwrap();
    assert_eq!(edited.task, "Giraffengehege planen");
    assert_eq!(edited.due_hint.as_deref(), Some("Nächster Sync"));
    assert_eq!(edited.owner, "Max");
    assert_eq!(edited.project_tag.as_deref(), Some("Zoo"));
    assert_eq!(edited.status, "accepted");
    assert_eq!(edited.created_at, created.created_at);
    assert!(edited.has_screenshot);
    assert_eq!(edited.fingerprint_hash, created.fingerprint_hash);
    assert!(matches!(
        rx.try_recv(),
        Ok(BacktextEvent::ContextTaskUpdated(t)) if t.task == "Giraffengehege planen"
    ));
    let body = ctrl.storage.get_memory_body(&doc_id).unwrap().unwrap();
    assert!(body.contains("Giraffengehege"));
    assert!(!body.contains("Zebrastreifen"));

    // A completed task keeps its completion data and stays out of the index.
    let mut done = ctrl
        .storage
        .auto_complete_context_task(&created.id, "erledigt", "Mail")
        .unwrap()
        .unwrap();
    done.evidence_quote = "Beleg".into();
    ctrl.storage.upsert_context_task(&done, &[]).unwrap();
    let value = ctrl
        .dispatch_rpc(
            "edit_context_task",
            serde_json::json!({
                "id": created.id,
                "task": "Flamingoteich planen",
                "dueHint": "  ",
                "owner": "Max",
                "projectTag": null,
            }),
        )
        .await
        .unwrap();
    let edited: ContextTask = serde_json::from_value(value).unwrap();
    assert_eq!(edited.due_hint, None);
    assert_eq!(edited.project_tag, None);
    assert_eq!(edited.status, "completed");
    assert_eq!(edited.completed_at, done.completed_at);
    assert_eq!(edited.completion_source.as_deref(), Some("context_auto"));
    assert_eq!(edited.completion_evidence.as_deref(), Some("erledigt"));
    assert_eq!(edited.completion_app.as_deref(), Some("Mail"));
    assert_eq!(edited.evidence_quote, "Beleg");
    assert_eq!(ctrl.storage.get_memory_body(&doc_id).unwrap(), None);

    for args in [
        serde_json::json!({ "id": "ctx_task_missing", "task": "x", "dueHint": null, "owner": "Max", "projectTag": null }),
        serde_json::json!({ "id": created.id, "task": " ", "dueHint": null, "owner": "Max", "projectTag": null }),
        serde_json::json!({ "id": created.id, "task": "x", "dueHint": "ä".repeat(121), "owner": "Max", "projectTag": null }),
    ] {
        assert!(
            ctrl.dispatch_rpc("edit_context_task", args.clone())
                .await
                .is_err(),
            "{args}"
        );
    }
}

#[tokio::test]
async fn editing_action_item_changes_only_that_item_and_keeps_completion() {
    let tmp_dir = TempDirGuard::new("backtext_edit_action_item_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let mut meeting = ctrl
        .start_live_meeting(None, Some("Sync".into()), Some("Teams".into()))
        .unwrap()
        .meeting;
    let done_at = Utc::now();
    let item = |id: &str| ActionItem {
        id: id.into(),
        owner: "Ich".into(),
        task: "Alt".into(),
        due_hint: Some("Freitag".into()),
        completed: true,
        completed_at: Some(done_at),
        completion_source: Some("context_auto".into()),
        completion_evidence: Some("verschickt".into()),
        completion_app: Some("Outlook".into()),
    };
    meeting.action_items = vec![item("ai_1"), item("ai_2")];
    ctrl.storage.save_meeting(&meeting).unwrap();

    let mut rx = ctrl.events.subscribe();
    let value = ctrl
        .dispatch_rpc(
            "edit_action_item",
            serde_json::json!({
                "meetingId": meeting.id,
                "actionId": "ai_1",
                "task": "Neu",
                "dueHint": "2027-02-28",
                "owner": "Max",
            }),
        )
        .await
        .unwrap();
    let detail: MeetingDetail = serde_json::from_value(value).unwrap();
    let edited = &detail.meeting.action_items[0];
    assert_eq!(edited.task, "Neu");
    assert_eq!(edited.owner, "Max");
    assert_eq!(edited.due_hint.as_deref(), Some("2027-02-28"));
    assert!(edited.completed);
    assert_eq!(edited.completed_at, Some(done_at));
    assert_eq!(edited.completion_source.as_deref(), Some("context_auto"));
    assert_eq!(edited.completion_evidence.as_deref(), Some("verschickt"));
    assert_eq!(edited.completion_app.as_deref(), Some("Outlook"));
    let other = &detail.meeting.action_items[1];
    assert_eq!(other.task, "Alt");
    assert_eq!(other.owner, "Ich");
    assert_eq!(other.due_hint.as_deref(), Some("Freitag"));
    let mut published = false;
    while let Ok(ev) = rx.try_recv() {
        if let BacktextEvent::MeetingActionItemUpdated {
            meeting_id,
            action_item,
        } = ev
        {
            published = meeting_id == meeting.id && action_item.task == "Neu";
        }
    }
    assert!(published);

    for (meeting_id, action_id, task) in [
        (meeting.id.as_str(), "ai_missing", "x"),
        ("mtg_missing", "ai_1", "x"),
        (meeting.id.as_str(), "ai_1", "  "),
    ] {
        let res = ctrl
            .dispatch_rpc(
                "edit_action_item",
                serde_json::json!({
                    "meetingId": meeting_id,
                    "actionId": action_id,
                    "task": task,
                    "dueHint": null,
                    "owner": "Max",
                }),
            )
            .await;
        assert!(res.is_err(), "{meeting_id}/{action_id}");
    }
}

#[tokio::test]
async fn editing_extracted_task_keeps_origin_and_dedup_fingerprint() {
    let tmp_dir = TempDirGuard::new("backtext_edit_extracted_task_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let mut task = create_task_rpc(
        &ctrl,
        serde_json::json!({ "task": "Angebot an Max senden" }),
    )
    .await
    .unwrap();
    task.id = "ctx_task_extracted".into();
    task.source_kind = "email".into();
    task.extraction_mode = "offline_rule".into();
    task.source_app = "Mail".into();
    task.source_url = Some("https://mail.example.com/inbox".into());
    task.rationale = "Direkte Bitte".into();
    task.fingerprint_hash =
        compute_task_fingerprint("email", "Mail", task.source_url.as_deref(), "", &task.task);
    ctrl.storage.upsert_context_task(&task, &[]).unwrap();

    let value = ctrl
        .dispatch_rpc(
            "edit_context_task",
            serde_json::json!({
                "id": task.id,
                "task": "Quartalszahlen für den Beirat aufbereiten",
                "dueHint": null,
                "owner": "Max",
                "projectTag": null,
            }),
        )
        .await
        .unwrap();
    let edited: ContextTask = serde_json::from_value(value).unwrap();
    assert_eq!(edited.source_kind, "email");
    assert_eq!(edited.source_url, task.source_url);
    assert_eq!(edited.rationale, "Direkte Bitte");

    // Thresholds above 1.0 rule out similarity, so only the exact fingerprint can hit.
    let hit = ctrl
        .storage
        .find_duplicate_or_dismissed_context_task(
            &task.fingerprint_hash,
            &embed_text_local_256("Angebot an Max senden"),
            1.1,
            1.1,
        )
        .unwrap();
    assert_eq!(hit.map(|h| h.0), Some(task.id));
}

#[tokio::test]
async fn editing_with_blank_owner_or_untouched_long_hint_keeps_the_stored_values() {
    let tmp_dir = TempDirGuard::new("backtext_edit_keeps_stored_values_test");
    let ctrl = AppController::open_at(tmp_dir.0.join("backtext.db")).unwrap();
    let long_hint = "ä".repeat(150);
    let other_long_hint = "ö".repeat(150);

    let mut task = create_task_rpc(&ctrl, serde_json::json!({ "task": "Alt", "owner": "Max" }))
        .await
        .unwrap();
    task.due_hint = Some(long_hint.clone());
    ctrl.storage.upsert_context_task(&task, &[]).unwrap();
    let context_args = |due_hint: &str| {
        serde_json::json!({
            "id": task.id,
            "task": "Neu",
            "dueHint": due_hint,
            "owner": "  ",
            "projectTag": null,
        })
    };
    let value = ctrl
        .dispatch_rpc("edit_context_task", context_args(&long_hint))
        .await
        .unwrap();
    let edited: ContextTask = serde_json::from_value(value).unwrap();
    assert_eq!(edited.owner, "Max");
    assert_eq!(edited.due_hint.as_deref(), Some(long_hint.as_str()));
    assert!(ctrl
        .dispatch_rpc("edit_context_task", context_args(&other_long_hint))
        .await
        .is_err());

    let mut meeting = ctrl
        .start_live_meeting(None, Some("Sync".into()), Some("Teams".into()))
        .unwrap()
        .meeting;
    meeting.action_items = vec![ActionItem {
        id: "ai_1".into(),
        owner: "Max".into(),
        task: "Alt".into(),
        due_hint: Some(long_hint.clone()),
        completed: false,
        completed_at: None,
        completion_source: None,
        completion_evidence: None,
        completion_app: None,
    }];
    ctrl.storage.save_meeting(&meeting).unwrap();
    let action_args = |due_hint: &str| {
        serde_json::json!({
            "meetingId": meeting.id,
            "actionId": "ai_1",
            "task": "Neu",
            "dueHint": due_hint,
            "owner": "",
        })
    };
    let value = ctrl
        .dispatch_rpc("edit_action_item", action_args(&long_hint))
        .await
        .unwrap();
    let detail: MeetingDetail = serde_json::from_value(value).unwrap();
    assert_eq!(detail.meeting.action_items[0].owner, "Max");
    assert_eq!(
        detail.meeting.action_items[0].due_hint.as_deref(),
        Some(long_hint.as_str())
    );
    assert!(ctrl
        .dispatch_rpc("edit_action_item", action_args(&other_long_hint))
        .await
        .is_err());
}
