use super::*;
use crate::search::sanitize_fts_query;
use rusqlite::params;

#[test]
fn hybrid_search_finds_seeded_meeting_and_screenshare() {
    let store = StorageEngine::open_in_memory().unwrap();
    let hits = store
        .search_hybrid("ScreenCaptureKit dHash Vision OCR", 10, None, None, None)
        .unwrap();
    assert!(!hits.is_empty());
    assert!(hits
        .iter()
        .any(|h| h.source_kind == "screenshare" || h.source_kind == "meeting"));
}

#[test]
fn voiceprint_matching_and_manual_learning_work() {
    let store = StorageEngine::open_in_memory().unwrap();
    let probe = embed_text_local_256("voiceprint::markus_klein_baritone_de_pitch_122hz");
    let matched = store
        .match_voiceprint(&probe, &["markus@kernwerk.dev".to_string()], 0.75)
        .unwrap();
    assert!(matched.is_some());
    let (person, conf) = matched.unwrap();
    assert_eq!(person.full_name, "Markus Klein");
    assert!(conf > 0.90);
}

#[test]
fn purge_recent_context_clears_recent_items_only() {
    let store = StorageEngine::open_in_memory().unwrap();
    let purged = store.purge_recent_context(25).unwrap();
    assert!(purged >= 1);
    let meetings = store.list_meetings().unwrap();
    assert!(
        meetings.len() >= 2,
        "Meetings should remain intact when purging ambient snapshots"
    );
}

#[test]
fn sqlcipher_encrypts_database_at_rest_and_clears_demo_data() {
    let dir = std::env::temp_dir().join(format!(
        "backtext_sqlcipher_{}",
        uuid::Uuid::new_v4().simple()
    ));
    let db_path = dir.join("backtext.db");
    {
        let store = StorageEngine::open(&db_path).unwrap();
        assert!(
            store.is_encrypted(),
            "Expected SQLCipher AES-256 encryption to be active"
        );
        assert!(store.has_demo_data().unwrap());
        let removed = store.clear_demo_data().unwrap();
        assert!(removed > 0);
        assert!(!store.has_demo_data().unwrap());
    }
    // Raw file bytes on disk MUST NOT start with plaintext SQLite header
    assert!(
        !file_is_plaintext_sqlite(&db_path),
        "Encrypted SQLCipher DB should never expose plaintext SQLite header"
    );
    // Reopening with persisted vault key succeeds transparently
    let reopened = StorageEngine::open(&db_path).unwrap();
    assert!(reopened.is_encrypted());
    assert!(!reopened.has_demo_data().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rename_delete_meeting_and_provider_keys_work() {
    let store = StorageEngine::open_in_memory().unwrap();
    let meetings = store.list_meetings().unwrap();
    let first_id = meetings[0].id.clone();

    store
        .update_meeting_title(&first_id, "Q4 Launch Sync")
        .unwrap();
    let renamed = store.get_meeting_detail(&first_id).unwrap().unwrap();
    assert_eq!(renamed.meeting.title, "Q4 Launch Sync");

    store
        .secrets()
        .set_secret(secrets::KEY_OPENROUTER, "sk-or-test")
        .unwrap();
    store
        .secrets()
        .set_secret(secrets::KEY_PRIMALABS, "pl-test-key")
        .unwrap();
    let mut cfg = store.get_ai_settings().unwrap();
    assert!(cfg.openrouter_api_key_set);
    assert!(cfg.primalabs_api_key_set);
    cfg.hover_shortcut = "CommandOrControl+Shift+Space".into();
    store.save_ai_settings(&cfg).unwrap();
    assert_eq!(
        store.get_ai_settings().unwrap().hover_shortcut,
        "CommandOrControl+Shift+Space"
    );

    assert!(store.delete_meeting(&first_id).unwrap());
    assert!(store.get_meeting_detail(&first_id).unwrap().is_none());
}

#[test]
fn templates_folders_auto_series_and_dictation_history_work() {
    let store = StorageEngine::open_in_memory().unwrap();

    // 7 built-in templates seeded automatically
    let tpls = store.list_meeting_templates().unwrap();
    assert!(tpls.len() >= 7);
    assert!(tpls.iter().any(|t| t.id == "architecture"));

    // Custom template CRUD
    let custom = MeetingTemplate {
        id: "tpl_custom_qbr".into(),
        name_de: "Kunden-QBR".into(),
        name_en: "Customer QBR".into(),
        description_de: "Quartalsreview".into(),
        description_en: "Quarterly review".into(),
        icon_key: "sparkles".into(),
        sections_prompt: "### KPIs\n### Risiken\n### Action Items".into(),
        is_builtin: false,
        created_at: Utc::now(),
    };
    store.upsert_meeting_template(&custom).unwrap();
    assert!(store
        .get_meeting_template("tpl_custom_qbr")
        .unwrap()
        .is_some());
    store
        .update_meeting_template_id("mtg_arch_sync", "tpl_custom_qbr")
        .unwrap();
    let detail = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
    assert_eq!(detail.meeting.template_id, "tpl_custom_qbr");

    // Recurring series detection + auto-series folder linking
    let expected_series_key = detail
        .meeting
        .series_key
        .clone()
        .expect("series_key should be computed");
    let meetings = store.list_meetings().unwrap();
    let arch_series = meetings
        .iter()
        .filter(|m| m.series_key.as_deref() == Some(expected_series_key.as_str()))
        .count();
    assert!(
        arch_series >= 2,
        "Expected current + previous seeded meeting in recurring series"
    );

    let custom_folder = MeetingFolder {
        id: "fld_series_test".into(),
        name: "Architektur Serie".into(),
        color: "#2F6B53".into(),
        description: "Automatisch verknüpft".into(),
        auto_series_keys: vec![],
        created_at: Utc::now(),
        meeting_count: 0,
    };
    store.upsert_meeting_folder(&custom_folder).unwrap();
    let folders = store
        .add_series_auto_folder("fld_series_test", &expected_series_key)
        .unwrap();
    let linked = folders.iter().find(|f| f.id == "fld_series_test").unwrap();
    assert!(linked.meeting_count >= 2);

    // Dictation history persistence
    let entry = DictationEntry {
        id: "dict_test_1".into(),
        raw_text: "ähm test mit backtext".into(),
        cleaned_text: "Test mit backtext.".into(),
        target_app: "Slack".into(),
        duration_ms: 2100,
        pasted: true,
        created_at: Utc::now(),
        context: Some(DictationContextInfo {
            status: DictationContextStatus::Applied,
            app_category: DictationAppCategory::WorkChat,
            style: DictationStyle::Casual,
            ..Default::default()
        }),
    };
    store.insert_dictation_entry(&entry).unwrap();
    store
        .set_dictation_auto_learn_status(&entry.id, DictationAutoLearnStatus::Learned)
        .unwrap();
    let hist = store.list_dictation_history(10).unwrap();
    let context = hist[0].context.as_ref().unwrap();
    assert_eq!(context.app_category, DictationAppCategory::WorkChat);
    assert_eq!(context.style, DictationStyle::Casual);
    assert_eq!(context.auto_learn, Some(DictationAutoLearnStatus::Learned));
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].cleaned_text, "Test mit backtext.");
}

#[test]
fn expired_unrecorded_calendar_meetings_are_pruned_while_noted_and_future_stay() {
    let store = StorageEngine::open_in_memory().unwrap();
    let now = Utc::now();

    // 1. Past calendar event with NO recording and NO notes -> MUST be pruned
    store
        .upsert_calendar_event_meeting(
            "evt_past_empty",
            "Past Unrecorded Sync",
            now - chrono::Duration::hours(3),
            Some(now - chrono::Duration::hours(2)),
            "Zoom (Kalender)",
            &[],
        )
        .unwrap();

    // 2. Past calendar event WITH user notes -> MUST be preserved
    store
        .upsert_calendar_event_meeting(
            "evt_past_noted",
            "Past Noted Sync",
            now - chrono::Duration::hours(3),
            Some(now - chrono::Duration::hours(2)),
            "Google Meet (Kalender)",
            &[],
        )
        .unwrap();
    let noted_id = store
        .list_meetings()
        .unwrap()
        .into_iter()
        .find(|m| m.calendar_event_id.as_deref() == Some("evt_past_noted"))
        .unwrap()
        .id;
    store
        .update_meeting_user_notes(&noted_id, "- Wichtige eigene Notiz")
        .unwrap();

    // 3. Future calendar event -> MUST be preserved
    store
        .upsert_calendar_event_meeting(
            "evt_future",
            "Upcoming Sync",
            now + chrono::Duration::hours(2),
            Some(now + chrono::Duration::hours(3)),
            "Microsoft Teams (Kalender)",
            &[],
        )
        .unwrap();

    let pruned = store
        .prune_expired_unrecorded_calendar_meetings(15)
        .unwrap();
    assert_eq!(
        pruned.len(),
        1,
        "Only the empty past calendar meeting should be pruned"
    );

    let remaining = store.list_meetings().unwrap();
    assert!(!remaining
        .iter()
        .any(|m| m.calendar_event_id.as_deref() == Some("evt_past_empty")));
    assert!(remaining
        .iter()
        .any(|m| m.calendar_event_id.as_deref() == Some("evt_past_noted")));
    assert!(remaining
        .iter()
        .any(|m| m.calendar_event_id.as_deref() == Some("evt_future")));

    // Verify learned preference deletion & demo cleanup
    let pref = LearnedPreference {
        id: "lp_custom_1".into(),
        category: "Stil".into(),
        fact_text: "Immer konkrete Next Steps am Ende nennen.".into(),
        confidence: 1.0,
        source_ref: Some("Manuell".into()),
        is_active: true,
        created_at: now,
    };
    store.upsert_learned_preference(&pref).unwrap();
    assert!(store
        .list_learned_preferences()
        .unwrap()
        .iter()
        .any(|p| p.id == "lp_custom_1"));
    assert!(store.delete_learned_preference("lp_custom_1").unwrap());
    assert!(!store
        .list_learned_preferences()
        .unwrap()
        .iter()
        .any(|p| p.id == "lp_custom_1"));
}

#[test]
fn meeting_note_revisions_record_restore_and_cascade_cleanly() {
    let store = StorageEngine::open_in_memory().unwrap();
    let detail = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
    assert!(
        detail.note_revisions.len() >= 2,
        "Demo meeting should start with seeded v1 & v2 revisions"
    );
    assert_eq!(detail.note_revisions[0].version_number, 2);
    assert_eq!(detail.note_revisions[1].version_number, 1);
    assert_eq!(
        detail.note_revisions[0].provider_model,
        "anthropic:claude-sonnet-4-20250514"
    );
    assert_eq!(
        detail.note_revisions[1].provider_model,
        "local_hybrid_synthesizer"
    );

    // Recording a new AI rewrite creates v3
    let rev3 = store
        .record_meeting_note_revision(
            "mtg_arch_sync",
            "### Kompakte Fassung\n- Fokus auf MCP < 10ms [01:44]",
            "Kompakte Fassung",
            "architecture",
            "antigravity_cli:gemini-3.8-flash-high",
            "rewrite",
            Some("Kürze auf die 3 wichtigsten Fakten"),
        )
        .unwrap()
        .expect("v3 should be created");
    assert_eq!(rev3.version_number, 3);
    assert_eq!(rev3.provider_model, "antigravity_cli:gemini-3.8-flash-high");

    // Restoring v1 updates active enhanced_markdown AND creates non-destructive v4 restore revision
    let v1_id = detail.note_revisions[1].id.clone();
    let v1_md = detail.note_revisions[1].enhanced_markdown.clone();
    let restored = store
        .restore_meeting_note_revision("mtg_arch_sync", &v1_id)
        .unwrap()
        .expect("restore should return updated detail");
    assert_eq!(restored.meeting.enhanced_markdown, v1_md);
    assert_eq!(restored.note_revisions.len(), 4);
    assert_eq!(restored.note_revisions[0].version_number, 4);
    assert_eq!(restored.note_revisions[0].trigger_kind, "restore");
    assert_eq!(
        restored.note_revisions[0].trigger_note.as_deref(),
        Some("Wiederhergestellt aus v1")
    );

    // Replacing system transcript segments preserves Mic (SELF) segments & updates system speakers
    let new_sys_segs = vec![
        TranscriptSegment {
            id: "seg_diar_1".into(),
            meeting_id: "mtg_arch_sync".into(),
            speaker_label: "SPK_1".into(),
            speaker_name: "Sprecher 1".into(),
            person_id: None,
            channel: AudioChannel::System,
            start_ms: 1000,
            end_ms: 5000,
            text: "Hallo Holger, wie geht es dir?".into(),
            confidence: 0.96,
        },
        TranscriptSegment {
            id: "seg_diar_2".into(),
            meeting_id: "mtg_arch_sync".into(),
            speaker_label: "SPK_2".into(),
            speaker_name: "Sprecher 2".into(),
            person_id: None,
            channel: AudioChannel::System,
            start_ms: 5200,
            end_ms: 9500,
            text: "Wunderschönen guten Tag lieber Thomas!".into(),
            confidence: 0.96,
        },
    ];
    let new_remote_parts = vec![
        MeetingParticipant {
            speaker_label: "SPK_1".into(),
            display_name: "Sprecher 1".into(),
            person_id: None,
            email: None,
            is_self: false,
            identification_source: IdentificationSource::UnidentifiedCluster,
            confidence: 0.92,
            talk_time_ms: 4000,
        },
        MeetingParticipant {
            speaker_label: "SPK_2".into(),
            display_name: "Sprecher 2".into(),
            person_id: None,
            email: None,
            is_self: false,
            identification_source: IdentificationSource::UnidentifiedCluster,
            confidence: 0.92,
            talk_time_ms: 4300,
        },
    ];
    store
        .replace_system_transcript_segments("mtg_arch_sync", &new_sys_segs, &new_remote_parts)
        .unwrap();
    let after_diar = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
    let sys_segs: Vec<_> = after_diar
        .transcript
        .iter()
        .filter(|s| s.channel == AudioChannel::System)
        .collect();
    let mic_segs: Vec<_> = after_diar
        .transcript
        .iter()
        .filter(|s| s.channel == AudioChannel::Microphone)
        .collect();
    assert_eq!(sys_segs.len(), 2);
    assert!(!mic_segs.is_empty(), "SELF mic segments must be preserved");
    assert!(after_diar
        .meeting
        .participants
        .iter()
        .any(|p| p.speaker_label == "SPK_2"));

    // Deleting meeting cascades note revisions cleanly
    assert!(store.delete_meeting("mtg_arch_sync").unwrap());
    assert!(store
        .list_meeting_note_revisions("mtg_arch_sync")
        .unwrap()
        .is_empty());
}

#[test]
fn neural_and_dsp_voiceprint_spaces_stay_isolated_and_upgrade_cleanly() {
    let store = StorageEngine::open_in_memory().unwrap();

    // Seeded Anna Weber starts with legacy `dsp_v1` voiceprint
    let anna = store
        .list_persons()
        .unwrap()
        .into_iter()
        .find(|p| p.id == "per_anna")
        .unwrap();
    assert_eq!(anna.voiceprint_model, VOICEPRINT_MODEL_DSP);
    assert!(anna.voiceprint_samples > 1);

    let anna_dsp_vec = store
        .list_person_voiceprints()
        .unwrap()
        .into_iter()
        .find(|(p, _)| p.id == "per_anna")
        .unwrap()
        .1;

    // 1. Strict isolation: querying with `wespeaker_v2` MUST NOT match Anna's legacy `dsp_v1` vector
    //    even when passing the EXACT SAME raw vector!
    let cross_hit = store
        .match_voiceprint_for_model(&anna_dsp_vec, VOICEPRINT_MODEL_NEURAL, &[], &[], 0.50)
        .unwrap();
    assert!(
        cross_hit.is_none(),
        "Neural probe must NEVER match a legacy dsp_v1 voiceprint"
    );

    // 2. Self voiceprint isolation & preservation across profile text edits
    let mut self_neural = vec![0.0f32; EMBEDDING_DIM];
    self_neural[3] = 0.8;
    self_neural[11] = 0.6;
    l2_normalize(&mut self_neural);
    let prof_after = store
        .save_self_voiceprint_embedding_with_model(&self_neural, VOICEPRINT_MODEL_NEURAL)
        .unwrap();
    assert_eq!(prof_after.self_voiceprint_model, VOICEPRINT_MODEL_NEURAL);
    assert!(
        store
            .match_self_voiceprint_for_model(&self_neural, VOICEPRINT_MODEL_DSP, 0.50)
            .unwrap()
            .is_none(),
        "DSP probe must NEVER match a neural self voiceprint"
    );
    assert!(store
        .match_self_voiceprint_for_model(&self_neural, VOICEPRINT_MODEL_NEURAL, 0.60)
        .unwrap()
        .is_some());

    // Simulate frontend `save_user_profile` edit where `self_voiceprint` is omitted (None)
    let mut edited_prof = store.get_user_profile().unwrap();
    edited_prof.self_voiceprint = None;
    edited_prof.self_voiceprint_model = VOICEPRINT_MODEL_DSP.to_string(); // stale default from old client
    edited_prof.role = "Principal Engineer".to_string();
    store.save_user_profile(&edited_prof).unwrap();
    let reloaded_prof = store.get_user_profile().unwrap();
    assert_eq!(
        reloaded_prof.self_voiceprint_model, VOICEPRINT_MODEL_NEURAL,
        "Regular profile edits without new audio must preserve self_voiceprint_model"
    );

    // 3. Clean DSP -> Neural upgrade via persisted meeting participant neural centroid
    let mut anna_neural = vec![0.0f32; EMBEDDING_DIM];
    anna_neural[20] = 0.7;
    anna_neural[42] = 0.7;
    l2_normalize(&mut anna_neural);
    store
        .save_meeting_participant_voiceprint_with_model(
            "mtg_arch_sync",
            "SPK_2",
            &anna_neural,
            VOICEPRINT_MODEL_NEURAL,
        )
        .unwrap();

    let upgraded = store
        .assign_speaker_identity_with_model(
            "mtg_arch_sync",
            "SPK_2",
            "Anna Weber",
            Some("anna.weber@nordlicht.io"),
            None,
        )
        .unwrap();
    assert_eq!(upgraded.voiceprint_model, VOICEPRINT_MODEL_NEURAL);
    assert_eq!(
        upgraded.voiceprint_samples, 1,
        "Upgrading DSP -> Neural must replace rather than average incompatible vector spaces"
    );
    assert!(upgraded.voiceprint_confidence >= 0.90);

    // 4. Existing Neural profile MUST NOT be downgraded if a fallback DSP vector arrives later
    let after_dsp_fallback = store
        .assign_speaker_identity_with_model(
            "mtg_arch_sync",
            "SPK_2",
            "Anna Weber",
            Some("anna.weber@nordlicht.io"),
            Some((&anna_dsp_vec, VOICEPRINT_MODEL_DSP)),
        )
        .unwrap();
    assert_eq!(
        after_dsp_fallback.voiceprint_model, VOICEPRINT_MODEL_NEURAL,
        "Fallback DSP vector must never downgrade an enrolled neural voiceprint"
    );
    assert_eq!(after_dsp_fallback.voiceprint_samples, 1);

    // 5. Neural matching works at calibrated 0.58 threshold & enforces 0.06 runner-up margin guard
    let mut probe_anna = anna_neural.clone();
    probe_anna[99] = 1.15; // pushes cosine similarity to ~0.65 (typical cross-mic WeSpeaker score)
    l2_normalize(&mut probe_anna);
    let sim_check = cosine_similarity(&probe_anna, &anna_neural);
    assert!(sim_check > 0.58 && sim_check < 0.72, "sim={sim_check:.3}");

    let matched = store
        .match_voiceprint_for_model(&probe_anna, VOICEPRINT_MODEL_NEURAL, &[], &[], 0.58)
        .unwrap()
        .expect("Neural WeSpeaker probe at ~0.65 must match Anna");
    assert_eq!(matched.0.id, "per_anna");
}

#[test]
fn duplicate_speakers_auto_merge_on_same_person_and_explicit_merge() {
    let store = StorageEngine::open_in_memory().unwrap();
    let now = Utc::now();
    let mid = "mtg_merge_speakers";
    let meeting = Meeting {
        id: mid.into(),
        title: "Speaker Merge Test".into(),
        calendar_event_id: None,
        detected_app: "Microsoft Teams".into(),
        project_tag: None,
        started_at: now,
        ended_at: Some(now + chrono::Duration::minutes(15)),
        status: MeetingStatus::Completed,
        template_id: "general".into(),
        prep_brief: None,
        calendar_description: None,
        raw_user_notes: String::new(),
        executive_summary: String::new(),
        enhanced_markdown: String::new(),
        action_items: vec![],
        participants: vec![
            MeetingParticipant {
                speaker_label: "SELF".into(),
                display_name: "Luka (Ich)".into(),
                person_id: None,
                email: None,
                is_self: true,
                identification_source: IdentificationSource::MicSelf,
                confidence: 1.0,
                talk_time_ms: 10_000,
            },
            MeetingParticipant {
                speaker_label: "SPK_1".into(),
                display_name: "Sprecher 1".into(),
                person_id: None,
                email: None,
                is_self: false,
                identification_source: IdentificationSource::UnidentifiedCluster,
                confidence: 0.72,
                talk_time_ms: 25_000,
            },
            MeetingParticipant {
                speaker_label: "SPK_2".into(),
                display_name: "Sprecher 2".into(),
                person_id: None,
                email: None,
                is_self: false,
                identification_source: IdentificationSource::UnidentifiedCluster,
                confidence: 0.70,
                talk_time_ms: 15_000,
            },
            MeetingParticipant {
                speaker_label: "SPK_3".into(),
                display_name: "Sprecher 3".into(),
                person_id: None,
                email: None,
                is_self: false,
                identification_source: IdentificationSource::UnidentifiedCluster,
                confidence: 0.68,
                talk_time_ms: 5_000,
            },
        ],
        transcript_count: 0,
        screenshare_count: 0,
        duration_ms: Some(900_000),
        folder_ids: vec![],
        series_key: None,
    };
    store.save_meeting(&meeting).unwrap();

    let mut vp1 = vec![0.0f32; EMBEDDING_DIM];
    vp1[5] = 0.8;
    vp1[12] = 0.6;
    l2_normalize(&mut vp1);
    let mut vp2 = vec![0.0f32; EMBEDDING_DIM];
    vp2[5] = 0.6;
    vp2[12] = 0.8;
    l2_normalize(&mut vp2);
    store
        .save_meeting_participant_voiceprint_with_model(mid, "SPK_1", &vp1, VOICEPRINT_MODEL_NEURAL)
        .unwrap();
    store
        .save_meeting_participant_voiceprint_with_model(mid, "SPK_2", &vp2, VOICEPRINT_MODEL_NEURAL)
        .unwrap();

    for (id, lbl, name, start, end) in [
        ("s1", "SPK_1", "Sprecher 1", 0, 10_000),
        ("s2", "SPK_2", "Sprecher 2", 11_000, 20_000),
        ("s3", "SPK_3", "Sprecher 3", 21_000, 26_000),
    ] {
        store
            .insert_transcript_segment(&TranscriptSegment {
                id: id.into(),
                meeting_id: mid.into(),
                speaker_label: lbl.into(),
                speaker_name: name.into(),
                person_id: None,
                channel: AudioChannel::System,
                start_ms: start,
                end_ms: end,
                text: format!("Beitrag von {lbl}"),
                confidence: 0.9,
            })
            .unwrap();
    }

    // 1. Assign SPK_1 and SPK_2 to the same person -> must auto-merge into ONE participant + combined talk_time + 2 voiceprint samples!
    let p1 = store
        .assign_speaker_identity_with_model(
            mid,
            "SPK_1",
            "Max Mustermann",
            Some("max@firma.de"),
            None,
        )
        .unwrap();
    let p2 = store
        .assign_speaker_identity_with_model(
            mid,
            "SPK_2",
            "Max Mustermann",
            Some("max@firma.de"),
            None,
        )
        .unwrap();
    assert_eq!(p1.id, p2.id);
    assert_eq!(p2.voiceprint_samples, 2);

    let detail = store.get_meeting_detail(mid).unwrap().unwrap();
    let max_parts: Vec<_> = detail
        .meeting
        .participants
        .iter()
        .filter(|p| p.person_id.as_deref() == Some(p1.id.as_str()))
        .collect();
    assert_eq!(
        max_parts.len(),
        1,
        "Duplicate clusters for the same person must merge into 1 participant"
    );
    assert_eq!(max_parts[0].talk_time_ms, 40_000);
    let max_segs: Vec<_> = detail
        .transcript
        .iter()
        .filter(|s| s.speaker_label == max_parts[0].speaker_label)
        .collect();
    assert_eq!(max_segs.len(), 2);
    assert!(max_segs.iter().all(|s| s.speaker_name == "Max Mustermann"));

    // 2. Explicitly merge SPK_3 into SELF -> updates segment to SELF and sums talk_time into SELF
    let merged = store
        .merge_meeting_speakers(mid, "SPK_3", "SELF")
        .unwrap()
        .unwrap();
    assert!(!merged
        .meeting
        .participants
        .iter()
        .any(|p| p.speaker_label == "SPK_3"));
    let self_part = merged
        .meeting
        .participants
        .iter()
        .find(|p| p.speaker_label == "SELF")
        .unwrap();
    assert_eq!(self_part.talk_time_ms, 15_000);
    let s3 = merged.transcript.iter().find(|s| s.id == "s3").unwrap();
    assert_eq!(s3.speaker_label, "SELF");
}

#[test]
fn legacy_local_whisper_settings_auto_migrate_to_local_nemotron() {
    let store = StorageEngine::open_in_memory().unwrap();
    let mut settings = AiProviderSettings::default();
    assert_eq!(settings.stt_provider, "local_nemotron");

    settings.stt_provider = "local_whisper".into();
    store.save_ai_settings(&settings).unwrap();

    let loaded = store.get_ai_settings().unwrap();
    assert_eq!(
        loaded.stt_provider, "local_nemotron",
        "Legacy local_whisper provider must transparently migrate to local_nemotron"
    );
}

#[test]
fn speaker_merge_undo_restores_segments_participants_and_person_voiceprint() {
    let store = StorageEngine::open_in_memory().unwrap();
    let mid = "mtg_undo_merge_test";
    let now = Utc::now();
    store
        .save_meeting(&Meeting {
            id: mid.into(),
            title: "Undo Merge Test".into(),
            calendar_event_id: None,
            detected_app: "Microsoft Teams".into(),
            project_tag: None,
            started_at: now,
            ended_at: None,
            status: MeetingStatus::Completed,
            template_id: "general".into(),
            prep_brief: None,
            calendar_description: None,
            raw_user_notes: String::new(),
            executive_summary: String::new(),
            enhanced_markdown: String::new(),
            action_items: vec![],
            participants: vec![
                MeetingParticipant {
                    speaker_label: "SPK_1".into(),
                    display_name: "Sprecher 1".into(),
                    person_id: None,
                    email: None,
                    is_self: false,
                    identification_source: IdentificationSource::UnidentifiedCluster,
                    confidence: 0.72,
                    talk_time_ms: 15_000,
                },
                MeetingParticipant {
                    speaker_label: "SPK_2".into(),
                    display_name: "Sprecher 2".into(),
                    person_id: None,
                    email: None,
                    is_self: false,
                    identification_source: IdentificationSource::UnidentifiedCluster,
                    confidence: 0.70,
                    talk_time_ms: 12_000,
                },
            ],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: None,
        })
        .unwrap();

    let mut vp1 = vec![0.0f32; EMBEDDING_DIM];
    vp1[3] = 1.0;
    let mut vp2 = vec![0.0f32; EMBEDDING_DIM];
    vp2[44] = 1.0;
    store
        .save_meeting_participant_voiceprint_with_model(mid, "SPK_1", &vp1, VOICEPRINT_MODEL_NEURAL)
        .unwrap();
    store
        .save_meeting_participant_voiceprint_with_model(mid, "SPK_2", &vp2, VOICEPRINT_MODEL_NEURAL)
        .unwrap();

    for (id, lbl, name, start, end) in [
        ("u1", "SPK_1", "Sprecher 1", 0, 15_000),
        ("u2", "SPK_2", "Sprecher 2", 16_000, 28_000),
    ] {
        store
            .insert_transcript_segment(&TranscriptSegment {
                id: id.into(),
                meeting_id: mid.into(),
                speaker_label: lbl.into(),
                speaker_name: name.into(),
                person_id: None,
                channel: AudioChannel::System,
                start_ms: start,
                end_ms: end,
                text: format!("Text von {lbl}"),
                confidence: 0.92,
            })
            .unwrap();
    }

    // Assign SPK_1 to Clara -> Clara gets pure vp1 (1 sample)
    let clara = store
        .assign_speaker_identity_with_model(mid, "SPK_1", "Clara Test", Some("clara@test.de"), None)
        .unwrap();
    assert_eq!(clara.voiceprint_samples, 1);

    // Accidentally merge SPK_2 (different voice vp2!) into SPK_1 (Clara)
    let merged = store
        .merge_meeting_speakers(mid, "SPK_2", "SPK_1")
        .unwrap()
        .unwrap();
    assert_eq!(merged.meeting.participants.len(), 1);
    assert_eq!(merged.speaker_merges.len(), 1);
    assert_eq!(merged.speaker_merges[0].source_label, "SPK_2");
    assert_eq!(merged.speaker_merges[0].segment_count, 1);
    let clara_contaminated = store
        .list_persons()
        .unwrap()
        .into_iter()
        .find(|p| p.id == clara.id)
        .unwrap();
    assert_eq!(clara_contaminated.voiceprint_samples, 2);

    // Undo merge -> restores SPK_2, segment u2, talk_time_ms, AND Clara's clean 1-sample voiceprint!
    let merge_id = merged.speaker_merges[0].id.clone();
    let restored = store.undo_speaker_merge(mid, &merge_id).unwrap().unwrap();
    assert!(restored.speaker_merges.is_empty());
    assert_eq!(restored.meeting.participants.len(), 2);
    let p2 = restored
        .meeting
        .participants
        .iter()
        .find(|p| p.speaker_label == "SPK_2")
        .expect("SPK_2 must be restored");
    assert_eq!(p2.talk_time_ms, 12_000);
    let seg_u2 = restored.transcript.iter().find(|s| s.id == "u2").unwrap();
    assert_eq!(seg_u2.speaker_label, "SPK_2");
    assert_eq!(seg_u2.speaker_name, "Sprecher 2");

    let clara_restored = store
        .list_persons()
        .unwrap()
        .into_iter()
        .find(|p| p.id == clara.id)
        .unwrap();
    assert_eq!(
        clara_restored.voiceprint_samples, 1,
        "Person voiceprint samples must be restored to pre-merge state"
    );
    let (clara_vp_after, _) = store
        .list_person_voiceprints()
        .unwrap()
        .into_iter()
        .find(|(p, _)| p.id == clara.id)
        .map(|(p, v)| (v, p))
        .unwrap();
    assert!(
        cosine_similarity(&clara_vp_after, &vp1) > 0.99,
        "Restored voiceprint must match pure pre-merge vp1"
    );

    // Reset person voiceprint -> clears only voiceprint, keeps contact & meeting link!
    let after_reset = store.reset_person_voiceprint(&clara.id).unwrap().unwrap();
    assert_eq!(after_reset.full_name, "Clara Test");
    assert_eq!(after_reset.email.as_deref(), Some("clara@test.de"));
    assert_eq!(after_reset.voiceprint_samples, 0);
    assert_eq!(after_reset.voiceprint_confidence, 0.0);
    assert!(
        !store
            .list_person_voiceprints()
            .unwrap()
            .iter()
            .any(|(p, _)| p.id == clara.id),
        "Reset person must no longer appear in active voiceprints"
    );
}

#[test]
fn reassign_single_transcript_segment_preserves_other_segments_and_voiceprints() {
    let store = StorageEngine::open_in_memory().unwrap();
    let mid = "mtg_reassign_seg_test";
    let now = Utc::now();
    store
        .save_meeting(&Meeting {
            id: mid.into(),
            title: "Segment Reassign Test".into(),
            calendar_event_id: None,
            detected_app: "Zoom".into(),
            project_tag: None,
            started_at: now,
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
                confidence: 0.75,
                talk_time_ms: 20_000,
            }],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: None,
        })
        .unwrap();

    for (id, start, end) in [("seg_a", 0, 10_000), ("seg_b", 11_000, 21_000)] {
        store
            .insert_transcript_segment(&TranscriptSegment {
                id: id.into(),
                meeting_id: mid.into(),
                speaker_label: "SPK_1".into(),
                speaker_name: "Sprecher 1".into(),
                person_id: None,
                channel: AudioChannel::System,
                start_ms: start,
                end_ms: end,
                text: format!("Abschnitt {id}"),
                confidence: 0.9,
            })
            .unwrap();
    }

    // Move ONLY seg_b to "Jonas Berg" -> seg_a stays SPK_1, Jonas gets 0 voiceprint samples & 10s talk time!
    let updated = store
        .reassign_transcript_segments_speaker(
            mid,
            &["seg_b".to_string()],
            Some("Jonas Berg"),
            Some("jonas@firma.de"),
            None,
            None,
        )
        .unwrap()
        .unwrap();

    let seg_a = updated.transcript.iter().find(|s| s.id == "seg_a").unwrap();
    let seg_b = updated.transcript.iter().find(|s| s.id == "seg_b").unwrap();
    assert_eq!(seg_a.speaker_label, "SPK_1");
    assert_eq!(seg_b.speaker_name, "Jonas Berg");
    assert_ne!(seg_b.speaker_label, "SPK_1");

    let spk1 = updated
        .meeting
        .participants
        .iter()
        .find(|p| p.speaker_label == "SPK_1")
        .unwrap();
    let jonas_part = updated
        .meeting
        .participants
        .iter()
        .find(|p| p.display_name == "Jonas Berg")
        .unwrap();
    assert_eq!(spk1.talk_time_ms, 10_000);
    assert_eq!(jonas_part.talk_time_ms, 10_000);

    let jonas_person = store
        .list_persons()
        .unwrap()
        .into_iter()
        .find(|p| p.full_name == "Jonas Berg")
        .unwrap();
    assert_eq!(
        jonas_person.voiceprint_samples, 0,
        "Single-segment reassignment must not contaminate voiceprints"
    );
}

#[test]
fn search_hybrid_finds_older_fts_match_past_500_newer_docs() {
    let store = StorageEngine::open_in_memory().unwrap();
    let old_ts = Utc::now() - Duration::days(30);
    store
        .index_memory_document(
            "episode:old_needle",
            "episode",
            "Quantum Zebra Architecture Note",
            "Unique phrase quantumzebra9942 lives in an older episode.",
            "Unique phrase quantumzebra9942",
            old_ts,
            Some("backtext"),
            &serde_json::json!({}),
        )
        .unwrap();

    let now = Utc::now();
    for i in 0..520 {
        store
            .index_memory_document(
                &format!("snapshot:filler_{i}"),
                "screen_context",
                &format!("Routine status window {i}"),
                "Routine status update without target keyword.",
                "Routine status",
                now + Duration::seconds(i),
                None,
                &serde_json::json!({}),
            )
            .unwrap();
    }

    let hits = store
        .search_hybrid("quantumzebra9942", 10, None, None, None)
        .unwrap();
    assert!(
        hits.iter().any(|h| h.id == "episode:old_needle"),
        "FTS join must surface older matching doc even when >500 newer docs exist"
    );
}

#[test]
fn purge_older_than_days_removes_expired_data_and_search_docs() {
    let store = StorageEngine::open_in_memory().unwrap();
    let old_ts = Utc::now() - Duration::days(45);
    let fresh_ts = Utc::now() - Duration::days(2);

    store
        .insert_context_snapshot(&ContextSnapshot {
            id: "snap_old".into(),
            captured_at: old_ts,
            app_bundle_id: "com.apple.Safari".into(),
            app_name: "Safari".into(),
            window_title: "Old window".into(),
            browser_url: None,
            dwell_ms: 4000,
            dhash_hex: "1111111111111111".into(),
            extracted_text: "ExpiredSnapshotNeedle991".into(),
            extraction_method: ExtractionMethod::Accessibility,
            relevance_score: 0.7,
            project_tag: None,
            redacted_secrets_count: 0,
            episode_id: None,
        })
        .unwrap();
    store
        .insert_context_snapshot(&ContextSnapshot {
            id: "snap_fresh".into(),
            captured_at: fresh_ts,
            app_bundle_id: "com.apple.Safari".into(),
            app_name: "Safari".into(),
            window_title: "Fresh window".into(),
            browser_url: None,
            dwell_ms: 4000,
            dhash_hex: "2222222222222222".into(),
            extracted_text: "FreshSnapshotNeedle992".into(),
            extraction_method: ExtractionMethod::Accessibility,
            relevance_score: 0.7,
            project_tag: None,
            redacted_secrets_count: 0,
            episode_id: None,
        })
        .unwrap();
    store
        .insert_dictation_entry(&DictationEntry {
            id: "dict_old".into(),
            raw_text: "old dictation".into(),
            cleaned_text: "old dictation".into(),
            target_app: "Notes".into(),
            duration_ms: 1000,
            pasted: true,
            created_at: old_ts,
            context: None,
        })
        .unwrap();
    store
        .record_mcp_audit(&McpAuditEntry {
            id: "aud_old".into(),
            client_name: "test".into(),
            transport: "stdio".into(),
            tool_name: "get_live_context".into(),
            query_summary: "old".into(),
            items_returned: 1,
            duration_ms: 1,
            allowed: true,
            created_at: old_ts,
        })
        .unwrap();

    let deleted = store.purge_older_than_days(30).unwrap();
    assert!(
        deleted >= 3,
        "Expected old snapshot, dictation, and audit rows deleted"
    );
    assert!(store.purge_older_than_days(0).unwrap() == 0);

    let old_hits = store
        .search_hybrid("ExpiredSnapshotNeedle991", 5, None, None, None)
        .unwrap();
    assert!(old_hits.iter().all(|h| h.id != "snapshot:snap_old"));
    let fresh_hits = store
        .search_hybrid("FreshSnapshotNeedle992", 5, None, None, None)
        .unwrap();
    assert!(fresh_hits.iter().any(|h| h.id == "snapshot:snap_fresh"));
    assert!(store
        .list_mcp_audit_logs(10)
        .unwrap()
        .iter()
        .all(|a| a.id != "aud_old"));
    assert!(store
        .list_dictation_history(10)
        .unwrap()
        .iter()
        .all(|d| d.id != "dict_old"));
}

#[test]
fn corrupt_mcp_policy_fails_closed() {
    let store = StorageEngine::open_in_memory().unwrap();
    {
        let conn = store.conn.lock();
        conn.execute(
                "INSERT INTO kv_settings (key, value_json, updated_at) VALUES ('mcp_policy', '{corrupt json', ?1)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
                params![Utc::now().to_rfc3339()],
            )
            .unwrap();
    }
    let policy = store.get_mcp_policy().unwrap();
    assert!(!policy.enabled);
    assert!(!policy.allow_live_context);
    assert!(!policy.allow_raw_transcripts);
    assert!(!policy.allow_agent_writeback);
}

#[test]
fn sanitize_fts_query_handles_operators_and_punctuation_safely() {
    let sanitized = sanitize_fts_query("-- foo \"bar\" OR baz");
    assert!(sanitized.contains("\"foo\""));
    assert!(sanitized.contains("\"bar\""));
    assert!(sanitized.contains("\"baz\""));
    assert!(!sanitized.contains("--"));

    let store = StorageEngine::open_in_memory().unwrap();
    // Must execute without raising an FTS5 syntax error
    let _ = store
        .search_hybrid("-- foo \"bar\" OR baz ) ( * :", 10, None, None, None)
        .unwrap();
}

#[test]
fn radial_hud_detail_context_shortcut_and_legacy_prompt_migration_persist() {
    let store = StorageEngine::open_in_memory().unwrap();
    let defaults = store.get_ai_settings().unwrap();
    assert_eq!(defaults.voice_typing_hud_detail, "minimal");
    assert_eq!(defaults.voice_typing_context_shortcut, "Alt+Shift+C");
    assert_eq!(defaults.voice_typing_polish_style, "clean");
    assert_eq!(defaults.voice_typing_templates.len(), 4);
    assert_eq!(
        defaults
            .voice_typing_templates
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["clean", "professional", "bullets", "english"]
    );

    // Persisting "radial" and custom context shortcut + legacy custom prompt
    let mut updated = defaults.clone();
    updated.voice_typing_hud_detail = "radial".into();
    updated.voice_typing_context_shortcut = "DoubleTap:Command".into();
    updated.voice_typing_custom_prompt = "Formuliere als prägnante Jira-Beschreibung.".into();
    store.save_ai_settings(&updated).unwrap();

    let loaded = store.get_ai_settings().unwrap();
    assert_eq!(loaded.voice_typing_hud_detail, "radial");
    assert_eq!(loaded.voice_typing_context_shortcut, "DoubleTap:Command");
    assert!(
        loaded.voice_typing_templates.iter().any(|t| {
            t.id == "custom" && t.prompt == "Formuliere als prägnante Jira-Beschreibung."
        }),
        "Legacy voice_typing_custom_prompt must auto-migrate into voice_typing_templates"
    );

    // Re-saving loaded settings must not duplicate the migrated template
    let count_after_first = loaded.voice_typing_templates.len();
    store.save_ai_settings(&loaded).unwrap();
    let reloaded = store.get_ai_settings().unwrap();
    assert_eq!(reloaded.voice_typing_templates.len(), count_after_first);

    // Unknown HUD detail values safely normalize back to "minimal"
    let mut invalid = reloaded;
    invalid.voice_typing_hud_detail = "unknown_mode".into();
    store.save_ai_settings(&invalid).unwrap();
    assert_eq!(
        store.get_ai_settings().unwrap().voice_typing_hud_detail,
        "minimal"
    );
}

#[test]
fn untouched_legacy_v1_polish_templates_auto_upgrade_while_custom_templates_stay_intact() {
    let store = StorageEngine::open_in_memory().unwrap();

    // 1. Untouched legacy v1.9.0–v1.9.2 defaults auto-upgrade to Option A (4 templates) + "clean"
    let legacy = AiProviderSettings {
        voice_typing_templates: legacy_v1_default_dictation_polish_templates(),
        voice_typing_polish_style: "minimal".into(),
        ..Default::default()
    };
    store.save_ai_settings(&legacy).unwrap();

    let upgraded = store.get_ai_settings().unwrap();
    assert_eq!(
        upgraded.voice_typing_templates,
        default_dictation_polish_templates()
    );
    assert_eq!(upgraded.voice_typing_polish_style, "clean");

    // 2. Customized template lists (even based on legacy defaults) must NEVER be overwritten
    let mut customized = legacy;
    customized
        .voice_typing_templates
        .push(DictationPolishTemplate {
            id: "tpl_jira".into(),
            name: "Jira".into(),
            prompt: "Formuliere als Jira-Ticket.".into(),
        });
    store.save_ai_settings(&customized).unwrap();

    let loaded_custom = store.get_ai_settings().unwrap();
    assert_eq!(loaded_custom.voice_typing_templates.len(), 4);
    assert!(loaded_custom
        .voice_typing_templates
        .iter()
        .any(|t| t.id == "minimal"));
    assert!(loaded_custom
        .voice_typing_templates
        .iter()
        .any(|t| t.id == "tpl_jira"));
    assert_eq!(loaded_custom.voice_typing_polish_style, "minimal");
}

#[test]
fn cli_reasoning_effort_settings_default_persist_and_normalize_safely() {
    let store = StorageEngine::open_in_memory().unwrap();
    let defaults = store.get_ai_settings().unwrap();
    assert_eq!(defaults.llm_reasoning_effort, "default");
    assert_eq!(defaults.voice_typing_reasoning_effort, "low");

    let mut updated = defaults;
    updated.llm_reasoning_effort = "high".into();
    updated.voice_typing_reasoning_effort = "medium".into();
    store.save_ai_settings(&updated).unwrap();

    let loaded = store.get_ai_settings().unwrap();
    assert_eq!(loaded.llm_reasoning_effort, "high");
    assert_eq!(loaded.voice_typing_reasoning_effort, "medium");

    // Unknown effort values safely fall back to their respective defaults
    let mut invalid = loaded;
    invalid.llm_reasoning_effort = "turbo_max".into();
    invalid.voice_typing_reasoning_effort = "invalid".into();
    store.save_ai_settings(&invalid).unwrap();

    let normalized = store.get_ai_settings().unwrap();
    assert_eq!(normalized.llm_reasoning_effort, "default");
    assert_eq!(normalized.voice_typing_reasoning_effort, "low");
}

#[test]
fn independent_models_media_ducking_and_meeting_mute_settings_persist_and_normalize() {
    let store = StorageEngine::open_in_memory().unwrap();
    let defaults = store.get_ai_settings().unwrap();
    assert_eq!(defaults.chat_llm_provider, "");
    assert_eq!(defaults.chat_llm_model, "");
    assert_eq!(defaults.voice_typing_llm_provider, "");
    assert_eq!(defaults.voice_typing_llm_model, "");
    assert_eq!(defaults.voice_typing_media_behavior, "duck");
    assert_eq!(defaults.voice_typing_meeting_mute, "during_dictation");

    let mut updated = defaults;
    updated.chat_llm_provider = "claude_cli".into();
    updated.chat_llm_model = "opus".into();
    updated.voice_typing_llm_provider = "codex_cli".into();
    updated.voice_typing_llm_model = "gpt-6.2-astra".into();
    updated.voice_typing_media_behavior = "mute".into();
    updated.voice_typing_meeting_mute = "stay_muted".into();
    store.save_ai_settings(&updated).unwrap();

    let loaded = store.get_ai_settings().unwrap();
    assert_eq!(loaded.chat_llm_provider, "claude_cli");
    assert_eq!(loaded.chat_llm_model, "opus");
    assert_eq!(loaded.voice_typing_llm_provider, "codex_cli");
    assert_eq!(loaded.voice_typing_llm_model, "gpt-6.2-astra");
    assert_eq!(loaded.voice_typing_media_behavior, "mute");
    assert_eq!(loaded.voice_typing_meeting_mute, "stay_muted");

    // Invalid enum values normalize safely back to defaults
    let mut invalid = loaded;
    invalid.voice_typing_media_behavior = "loud".into();
    invalid.voice_typing_meeting_mute = "always_unmute".into();
    store.save_ai_settings(&invalid).unwrap();

    let normalized = store.get_ai_settings().unwrap();
    assert_eq!(normalized.voice_typing_media_behavior, "duck");
    assert_eq!(normalized.voice_typing_meeting_mute, "during_dictation");
}

#[test]
fn task_overview_limits_only_suggestions_and_completed_tasks() {
    let store = StorageEngine::open_in_memory().unwrap();
    let now = Utc::now();
    let add = |id: String, status: &str, age_days: i64, completed: Option<i64>, expired: bool| {
        let task: ContextTask = serde_json::from_value(serde_json::json!({
            "id": id, "task": id, "owner": "Ich", "status": status, "confidence": 1.0,
            "direction": "self_commitment", "extraction_mode": "manual", "rationale": "",
            "evidence_quote": "", "source_kind": "manual", "source_app": "backtext",
            "source_window_title": "", "fingerprint_hash": id,
            "created_at": now - chrono::Duration::days(age_days),
            "updated_at": now,
            "expires_at": expired.then(|| now - chrono::Duration::hours(1)),
            "completed_at": completed.map(|d| now - chrono::Duration::days(d)),
        }))
        .unwrap();
        store.upsert_context_task(&task, &[]).unwrap();
    };
    for i in 0..5 {
        add(format!("accepted_{i}"), "accepted", 90 + i, None, false);
        add(format!("suggested_{i}"), "suggested", i, None, false);
        add(format!("completed_{i}"), "completed", 1, Some(i + 1), false);
    }
    // An old task that was checked off just now.
    add("just_done".into(), "completed", 200, Some(0), false);
    add("expired".into(), "suggested", 0, None, true);
    add("dismissed".into(), "dismissed", 0, None, false);

    let ids: Vec<String> = store
        .list_context_tasks_overview(2)
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(
        ids,
        [
            "suggested_0",
            "suggested_1",
            "accepted_0",
            "accepted_1",
            "accepted_2",
            "accepted_3",
            "accepted_4",
            "completed_0",
            "just_done"
        ]
    );
}

#[test]
fn context_tasks_migration_crud_dedup_notifications_and_selective_purge_work() {
    let store = StorageEngine::open_in_memory().unwrap();
    let now = Utc::now();

    let mut t1 = ContextTask {
        id: "ct_suggested_1".into(),
        task: "Angebot an ACME bis Freitag senden".into(),
        owner: "Luka".into(),
        requester: Some("Clara".into()),
        due_hint: Some("Freitag".into()),
        project_tag: Some("ACME".into()),
        status: "suggested".into(),
        confidence: 0.91,
        direction: "direct_request_to_me".into(),
        extraction_mode: "hybrid_llm".into(),
        rationale: "Direkte Anfrage".into(),
        evidence_quote: "kannst du bis Freitag das Angebot an ACME schicken".into(),
        source_kind: "email".into(),
        source_app: "Mail".into(),
        source_window_title: "Re: ACME".into(),
        source_url: None,
        source_snapshot_id: Some("snap_1".into()),
        source_episode_id: None,
        fingerprint_hash: "fp_acme_1".into(),
        notified_at: None,
        created_at: now,
        updated_at: now,
        expires_at: Some(now + chrono::Duration::days(7)),
        completed_at: None,
        completion_source: None,
        completion_evidence: None,
        completion_app: None,
        has_screenshot: false,
    };
    let emb = embed_text_local_256(&t1.task);
    store.upsert_context_task(&t1, &emb).unwrap();
    assert_eq!(store.get_context_task_screenshot(&t1.id).unwrap(), None);
    assert!(store
        .set_context_task_screenshot(&t1.id, "data:image/jpeg;base64,/9j/4AAQSkZJRg==")
        .unwrap());
    assert_eq!(
        store
            .get_context_task_screenshot(&t1.id)
            .unwrap()
            .as_deref(),
        Some("data:image/jpeg;base64,/9j/4AAQSkZJRg==")
    );
    // Reject SVG/remote URLs
    assert!(!store
        .set_context_task_screenshot(&t1.id, "data:image/svg+xml;base64,PHN2Zz4=")
        .unwrap());
    let listed_with_shot = store.list_context_tasks(None, 10).unwrap();
    assert!(listed_with_shot
        .iter()
        .any(|t| t.id == t1.id && t.has_screenshot));

    // Unnotified lookup honors min_confidence and mark_context_tasks_notified sets notified_at
    let unnotified = store.list_unnotified_context_tasks(0.88, 10).unwrap();
    assert_eq!(unnotified.len(), 1);
    assert!(store
        .list_unnotified_context_tasks(0.95, 10)
        .unwrap()
        .is_empty());
    store.mark_context_tasks_notified(&[t1.id.clone()]).unwrap();
    assert!(store
        .list_unnotified_context_tasks(0.88, 10)
        .unwrap()
        .is_empty());

    // Dedup detects identical fingerprint and high semantic similarity
    assert!(store
        .find_duplicate_or_dismissed_context_task("fp_acme_1", &emb, 0.82, 0.78)
        .unwrap()
        .is_some());

    // Transition to accepted preserves task across purge_recent_context
    let accepted = store
        .update_context_task_status(&t1.id, "accepted")
        .unwrap()
        .unwrap();
    assert_eq!(accepted.status, "accepted");
    assert!(accepted.expires_at.is_none());

    // Add a fresh suggested task (will be purged by purge_recent_context) and an expired one
    let t_sug_recent = ContextTask {
        id: "ct_suggested_recent".into(),
        task: "Slides bis morgen aktualisieren".into(),
        status: "suggested".into(),
        fingerprint_hash: "fp_slides_2".into(),
        created_at: now,
        updated_at: now,
        expires_at: Some(now + chrono::Duration::days(7)),
        ..t1.clone()
    };
    store
        .upsert_context_task(&t_sug_recent, &embed_text_local_256(&t_sug_recent.task))
        .unwrap();

    let t_expired = ContextTask {
        id: "ct_suggested_expired".into(),
        task: "Alte Aufgabe ignorieren".into(),
        status: "suggested".into(),
        fingerprint_hash: "fp_expired_3".into(),
        expires_at: Some(now - chrono::Duration::hours(2)),
        ..t1.clone()
    };
    store
        .upsert_context_task(&t_expired, &embed_text_local_256(&t_expired.task))
        .unwrap();

    let purged_expired = store.purge_expired_context_tasks().unwrap();
    assert_eq!(purged_expired, 1);

    // purge_recent_context removes unaccepted recent suggestions while keeping accepted tasks
    store.purge_recent_context(15).unwrap();
    let remaining = store.list_context_tasks(None, 50).unwrap();
    assert!(remaining
        .iter()
        .any(|t| t.id == "ct_suggested_1" && t.status == "accepted"));
    assert!(!remaining.iter().any(|t| t.id == "ct_suggested_recent"));

    // Dismissed task suppresses near-identical re-suggestions for 14 days
    t1.id = "ct_dismissed_1".into();
    t1.task = "Monatsbericht für Team X senden".into();
    t1.status = "dismissed".into();
    t1.fingerprint_hash = "fp_dismissed_1".into();
    let d_emb = embed_text_local_256(&t1.task);
    store.upsert_context_task(&t1, &d_emb).unwrap();
    let dup = store
        .find_duplicate_or_dismissed_context_task("fp_other", &d_emb, 0.82, 0.78)
        .unwrap();
    assert!(matches!(dup, Some((_, ref s, _)) if s == "dismissed"));

    // Completing accepted task marks completed cleanly
    let done = store
        .update_context_task_status("ct_suggested_1", "completed")
        .unwrap()
        .unwrap();
    assert_eq!(done.status, "completed");
    assert_eq!(done.completion_source.as_deref(), Some("manual"));
    store
        .update_context_task_status("ct_suggested_1", "accepted")
        .unwrap();
    // Auto-complete sets completion provenance; reopening clears it cleanly
    let auto_done = store
        .auto_complete_context_task(
            "ct_suggested_1",
            "Angebot an ACME wurde gerade verschickt",
            "Outlook (PWA)",
        )
        .unwrap()
        .unwrap();
    assert_eq!(auto_done.status, "completed");
    assert_eq!(auto_done.completion_source.as_deref(), Some("context_auto"));
    assert_eq!(auto_done.completion_app.as_deref(), Some("Outlook (PWA)"));
    assert!(auto_done.completed_at.is_some());
    assert!(auto_done
        .completion_evidence
        .as_deref()
        .unwrap()
        .contains("verschickt"));

    let reopened = store
        .update_context_task_status("ct_suggested_1", "accepted")
        .unwrap()
        .unwrap();
    assert_eq!(reopened.status, "accepted");
    assert!(reopened.completed_at.is_none());
    assert!(reopened.completion_source.is_none());
    assert!(reopened.completion_evidence.is_none());
    assert!(reopened.completion_app.is_none());
}

#[test]
fn delete_screenshare_frame_removes_row_and_search_index() {
    let store = StorageEngine::open_in_memory().unwrap();
    let mid = "mtg_del_frame_test";
    store
        .save_meeting(&Meeting {
            id: mid.into(),
            title: "Screen Deletion Test".into(),
            calendar_event_id: None,
            detected_app: "Microsoft Teams (PWA)".into(),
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
            participants: vec![],
            transcript_count: 0,
            screenshare_count: 0,
            folder_ids: vec![],
            series_key: None,
            duration_ms: None,
        })
        .unwrap();

    let f1 = ScreenShareFrame {
        id: "frame_del_1".into(),
        meeting_id: mid.into(),
        captured_at_ms: 15_000,
        presenter_name: Some("Geteilter Bildschirm — Microsoft Teams (PWA)".into()),
        dhash_hex: "0000000000001234".into(),
        image_data_url: Some("data:image/jpeg;base64,AAAA".into()),
        ocr_text: "UniqueDeleteNeedle9911 Quartalszahlen".into(),
        slide_title: "Quartalszahlen".into(),
    };
    let f2 = ScreenShareFrame {
        id: "frame_keep_2".into(),
        meeting_id: mid.into(),
        captured_at_ms: 45_000,
        presenter_name: Some("Geteilter Bildschirm — Microsoft Teams (PWA)".into()),
        dhash_hex: "0000000000005678".into(),
        image_data_url: Some("data:image/jpeg;base64,BBBB".into()),
        ocr_text: "UniqueKeepNeedle8822 Roadmap".into(),
        slide_title: "Roadmap".into(),
    };
    store.insert_screenshare_frame(&f1).unwrap();
    store.insert_screenshare_frame(&f2).unwrap();

    assert!(
        store
            .search_hybrid("UniqueDeleteNeedle9911", 5, Some("screenshare"), None, None)
            .unwrap()
            .iter()
            .any(|h| h.id == "screenshare:frame_del_1"),
        "Inserted screenshare OCR must be searchable before deletion"
    );

    assert!(store.delete_screenshare_frame(mid, "frame_del_1").unwrap());
    assert!(!store.delete_screenshare_frame(mid, "frame_del_1").unwrap());
    assert!(
        !store
            .delete_screenshare_frame("other_meeting", "frame_keep_2")
            .unwrap(),
        "Deleting with wrong meeting_id must not remove frame"
    );

    let detail = store.get_meeting_detail(mid).unwrap().unwrap();
    assert_eq!(detail.screenshares.len(), 1);
    assert_eq!(detail.screenshares[0].id, "frame_keep_2");
    assert!(
        !store
            .search_hybrid("UniqueDeleteNeedle9911", 5, Some("screenshare"), None, None)
            .unwrap()
            .iter()
            .any(|h| h.id == "screenshare:frame_del_1"),
        "Deleted screenshare OCR must also be purged from search index"
    );
    assert!(
        store
            .search_hybrid("UniqueKeepNeedle8822", 5, Some("screenshare"), None, None)
            .unwrap()
            .iter()
            .any(|h| h.id == "screenshare:frame_keep_2"),
        "Remaining screenshare OCR must stay searchable"
    );
}

#[test]
fn update_notifications_default_on_for_existing_installs_and_stay_off_once_disabled() {
    let store = StorageEngine::open_in_memory().unwrap();
    assert!(store.get_ai_settings().unwrap().notify_on_new_versions);

    // Settings saved by an older version carry the former opt-in key as `false`.
    let mut old = serde_json::to_value(store.get_ai_settings().unwrap()).unwrap();
    let fields = old.as_object_mut().unwrap();
    fields.remove("notify_on_new_versions");
    fields.insert("notify_on_updates".into(), false.into());
    store
        .conn
        .lock()
        .execute(
            "INSERT OR REPLACE INTO kv_settings (key, value_json, updated_at) VALUES ('ai_settings', ?1, '')",
            [old.to_string()],
        )
        .unwrap();
    let mut settings = store.get_ai_settings().unwrap();
    assert!(settings.notify_on_new_versions);

    settings.notify_on_new_versions = false;
    store.save_ai_settings(&settings).unwrap();
    assert!(!store.get_ai_settings().unwrap().notify_on_new_versions);
}

#[test]
fn hide_dock_icon_persists_in_kv_settings() {
    let store = StorageEngine::open_in_memory().unwrap();
    assert!(!store.get_hide_dock_icon().unwrap());
    store.set_hide_dock_icon(true).unwrap();
    assert!(store.get_hide_dock_icon().unwrap());
    store.set_hide_dock_icon(false).unwrap();
    assert!(!store.get_hide_dock_icon().unwrap());
}

#[test]
fn schema_v7_migrates_legacy_v5_vocabulary_preserving_rows_and_defaults() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(migrations::SCHEMA_SQL).unwrap();
    // Every real v5 database already has the v3 `context_tasks` table that v6 extends.
    conn.execute_batch("CREATE TABLE context_tasks (id TEXT PRIMARY KEY)")
        .unwrap();
    conn.pragma_update(None, "user_version", 5u32).unwrap();
    conn.execute(
        "INSERT INTO custom_vocabulary (id, term, phonetic_hint, category, project_tag, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            "voc_legacy_1",
            "Backtext",
            Some("Bäck-Text"),
            "Produkt",
            Some("core"),
            "2026-01-15T10:00:00Z"
        ],
    )
    .unwrap();

    assert_eq!(migrations::read_schema_version(&conn).unwrap(), 5);
    let ver = migrations::apply_schema_migrations(&conn).unwrap();
    assert_eq!(ver, crate::migrations::LATEST_SCHEMA_VERSION);
    assert_eq!(
        migrations::read_schema_version(&conn).unwrap(),
        crate::migrations::LATEST_SCHEMA_VERSION
    );
    // Re-running migrations at v7 must stay idempotent
    assert_eq!(
        migrations::apply_schema_migrations(&conn).unwrap(),
        migrations::LATEST_SCHEMA_VERSION
    );

    let store = StorageEngine {
        db_path: PathBuf::from(":memory:"),
        conn: Arc::new(Mutex::new(conn)),
        secrets: SecretVault::open_ephemeral(),
        db_encrypted: false,
    };

    let all = store.list_vocabulary().unwrap();
    assert_eq!(all.len(), 1);
    let row = store.get_vocabulary_by_id("voc_legacy_1").unwrap().unwrap();
    assert_eq!(row.id, "voc_legacy_1");
    assert_eq!(row.term, "Backtext");
    assert_eq!(row.phonetic_hint.as_deref(), Some("Bäck-Text"));
    assert_eq!(row.category, "Produkt");
    assert_eq!(row.project_tag.as_deref(), Some("core"));
    assert!(row.misspellings.is_empty());
    assert_eq!(row.source, "manual");
    assert_eq!(row.use_count, 0);
    assert!(row.last_used_at.is_none());
}

#[test]
fn vocabulary_upsert_merges_misspellings_tracks_usage_and_removes_single_misspelling() {
    let store = StorageEngine::open_in_memory().unwrap();
    let now = Utc::now();

    // 1. Insert manual entry with initial misspelling
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_tekto_1".into(),
            term: "Tekto".into(),
            phonetic_hint: Some("Tek-to".into()),
            category: "Produkt".into(),
            project_tag: Some("alpha".into()),
            misspellings: vec!["tech toe".into()],
            source: "manual".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();

    let found_ci = store
        .find_vocabulary_by_term_ci("  tekto  ")
        .unwrap()
        .expect("case-insensitive lookup must find Tekto");
    assert_eq!(found_ci.id, "voc_tekto_1");
    assert_eq!(found_ci.misspellings, vec!["tech toe"]);
    assert_eq!(found_ci.source, "manual");

    // 2. Upsert by term (different id + lowercase + auto_dictation with non-empty auto metadata)
    //    merges misspellings, avoids duplicates, and preserves manual source & metadata
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_tekto_2".into(),
            term: "tekto".into(),
            phonetic_hint: Some("Auto-Tekto".into()),
            category: "Auto".into(),
            project_tag: Some("auto_meeting_proj".into()),
            misspellings: vec!["Tecto".into(), "TECH TOE".into(), "Tekto".into()],
            source: "auto_dictation".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();

    let tekto_rows: Vec<_> = store
        .list_vocabulary()
        .unwrap()
        .into_iter()
        .filter(|v| v.term.eq_ignore_ascii_case("tekto"))
        .collect();
    assert_eq!(
        tekto_rows.len(),
        1,
        "Case-insensitive term conflict must merge instead of duplicating"
    );
    let merged = &tekto_rows[0];
    assert_eq!(merged.id, "voc_tekto_1");
    assert_eq!(merged.term, "Tekto");
    assert_eq!(merged.source, "manual");
    assert_eq!(merged.phonetic_hint.as_deref(), Some("Tek-to"));
    assert_eq!(merged.category, "Produkt");
    assert_eq!(merged.project_tag.as_deref(), Some("alpha"));
    assert_eq!(merged.misspellings, vec!["tech toe", "Tecto"]);

    // 2b. Auto-sourced conflict still backfills phonetic_hint/project_tag when existing had None,
    //     and a later manual term-conflict upsert can update them
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_backfill_1".into(),
            term: "Velox".into(),
            phonetic_hint: None,
            category: "Produkt".into(),
            project_tag: None,
            misspellings: vec![],
            source: "manual".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_backfill_2".into(),
            term: "velox".into(),
            phonetic_hint: Some("We-lox".into()),
            category: "Auto".into(),
            project_tag: Some("velox-launch".into()),
            misspellings: vec!["Fellox".into()],
            source: "auto_jargon".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    let backfilled = store
        .get_vocabulary_by_id("voc_backfill_1")
        .unwrap()
        .unwrap();
    assert_eq!(backfilled.source, "manual");
    assert_eq!(backfilled.category, "Produkt");
    assert_eq!(backfilled.phonetic_hint.as_deref(), Some("We-lox"));
    assert_eq!(backfilled.project_tag.as_deref(), Some("velox-launch"));
    assert_eq!(backfilled.misspellings, vec!["Fellox"]);

    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_backfill_3".into(),
            term: "Velox".into(),
            phonetic_hint: Some("Veh-lox".into()),
            category: "Plattform".into(),
            project_tag: Some("velox-v2".into()),
            misspellings: vec![],
            source: "manual".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    let manual_updated = store
        .get_vocabulary_by_id("voc_backfill_1")
        .unwrap()
        .unwrap();
    assert_eq!(manual_updated.phonetic_hint.as_deref(), Some("Veh-lox"));
    assert_eq!(manual_updated.category, "Plattform");
    assert_eq!(manual_updated.project_tag.as_deref(), Some("velox-v2"));
    assert_eq!(manual_updated.misspellings, vec!["Fellox"]);

    // 3. Record usage increments use_count once per distinct id and sets last_used_at
    store
        .record_vocabulary_usage(&["voc_tekto_1".into(), "voc_tekto_1".into()])
        .unwrap();
    let after_usage = store.get_vocabulary_by_id("voc_tekto_1").unwrap().unwrap();
    assert_eq!(after_usage.use_count, 1);
    assert!(after_usage.last_used_at.is_some());

    // 4. Remove single misspelling (case-insensitively) preserves remaining misspellings
    assert!(store
        .remove_vocabulary_misspelling("voc_tekto_1", "tecto")
        .unwrap());
    assert!(!store
        .remove_vocabulary_misspelling("voc_tekto_1", "tecto")
        .unwrap());
    assert!(!store
        .remove_vocabulary_misspelling("voc_missing", "tech toe")
        .unwrap());
    let after_remove = store.get_vocabulary_by_id("voc_tekto_1").unwrap().unwrap();
    assert_eq!(after_remove.misspellings, vec!["tech toe"]);

    // 5. Explicit edit by id replaces fields (including misspellings & source) while preserving usage stats
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_tekto_1".into(),
            term: "Tekto AI".into(),
            phonetic_hint: None,
            category: "Unternehmen".into(),
            project_tag: None,
            misspellings: vec!["Tekko".into()],
            source: "auto_jargon".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    let edited = store.get_vocabulary_by_id("voc_tekto_1").unwrap().unwrap();
    assert_eq!(edited.term, "Tekto AI");
    assert_eq!(edited.phonetic_hint, None);
    assert_eq!(edited.category, "Unternehmen");
    assert_eq!(edited.project_tag, None);
    assert_eq!(edited.misspellings, vec!["Tekko"]);
    assert_eq!(edited.source, "auto_jargon");
    assert_eq!(edited.use_count, 1);
    assert!(edited.last_used_at.is_some());
}

#[test]
fn vocabulary_enforces_max_entries_limit_and_unicode_ci_uniqueness() {
    let store = StorageEngine::open_in_memory().unwrap();
    let now = Utc::now();

    // Auto-dictation entry promoted to manual on case-insensitive Unicode conflict ("überblick" -> "Überblick")
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_uni_1".into(),
            term: "überblick".into(),
            phonetic_hint: None,
            category: "Fachbegriff".into(),
            project_tag: None,
            misspellings: vec!["uberblick".into()],
            source: "auto_dictation".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_uni_2".into(),
            term: "Überblick".into(),
            phonetic_hint: Some("Ü-ber-blick".into()),
            category: "Glossar".into(),
            project_tag: None,
            misspellings: vec!["ueberblick".into()],
            source: "manual".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    let uni = store
        .find_vocabulary_by_term_ci("ÜBERBLICK")
        .unwrap()
        .expect("Unicode case-insensitive lookup must find Überblick");
    assert_eq!(uni.id, "voc_uni_1");
    assert_eq!(uni.term, "Überblick");
    assert_eq!(uni.source, "manual");
    assert_eq!(uni.misspellings, vec!["uberblick", "ueberblick"]);

    // Renaming another entry by id to collide case-insensitively with an existing term fails cleanly
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_other".into(),
            term: "BacktextTerm".into(),
            phonetic_hint: None,
            category: "Fachbegriff".into(),
            project_tag: None,
            misspellings: vec![],
            source: "manual".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    let rename_conflict = store.upsert_vocabulary(&VocabularyEntry {
        id: "voc_other".into(),
        term: "überblick".into(),
        phonetic_hint: None,
        category: "Fachbegriff".into(),
        project_tag: None,
        misspellings: vec![],
        source: "manual".into(),
        use_count: 0,
        last_used_at: None,
        created_at: now,
    });
    assert!(
        rename_conflict.is_err(),
        "Renaming by id to an existing term (CI) must fail instead of duplicating"
    );

    // Fill up to MAX_VOCABULARY_ENTRIES
    let existing_count = store.list_vocabulary().unwrap().len();
    for i in existing_count..MAX_VOCABULARY_ENTRIES {
        store
            .upsert_vocabulary(&VocabularyEntry {
                id: format!("voc_cap_{i}"),
                term: format!("TermCap{i}"),
                phonetic_hint: None,
                category: "Test".into(),
                project_tag: None,
                misspellings: vec![],
                source: "manual".into(),
                use_count: 0,
                last_used_at: None,
                created_at: now,
            })
            .unwrap();
    }
    assert_eq!(
        store.list_vocabulary().unwrap().len(),
        MAX_VOCABULARY_ENTRIES
    );

    // Brand-new entry beyond MAX_VOCABULARY_ENTRIES must be rejected
    let overflow = store.upsert_vocabulary(&VocabularyEntry {
        id: "voc_overflow".into(),
        term: "OverflowTerm".into(),
        phonetic_hint: None,
        category: "Test".into(),
        project_tag: None,
        misspellings: vec![],
        source: "manual".into(),
        use_count: 0,
        last_used_at: None,
        created_at: now,
    });
    assert!(overflow.is_err());

    // Merging into an existing term or updating by id still succeeds at capacity
    store
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_merge_at_cap".into(),
            term: "überblick".into(),
            phonetic_hint: None,
            category: "Test".into(),
            project_tag: None,
            misspellings: vec!["ueber blick".into()],
            source: "auto_dictation".into(),
            use_count: 0,
            last_used_at: None,
            created_at: now,
        })
        .unwrap();
    assert_eq!(
        store.list_vocabulary().unwrap().len(),
        MAX_VOCABULARY_ENTRIES
    );
}

#[test]
fn cloud_sync_roundtrips_vocabulary_misspellings_and_source() {
    let master = StorageEngine::open_in_memory().unwrap();
    let created = DateTime::parse_from_rfc3339("2026-06-01T08:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let last_used = DateTime::parse_from_rfc3339("2026-06-15T14:30:00Z")
        .unwrap()
        .with_timezone(&Utc);

    master
        .upsert_vocabulary(&VocabularyEntry {
            id: "voc_k8s_sync".into(),
            term: "Kubernetes".into(),
            phonetic_hint: Some("Ku-ber-ne-tes".into()),
            category: "Infrastruktur".into(),
            project_tag: Some("cloud".into()),
            misspellings: vec!["Kubernetis".into()],
            source: "auto_dictation".into(),
            use_count: 3,
            last_used_at: Some(last_used),
            created_at: created,
        })
        .unwrap();

    let settings = CloudSyncSettings {
        enabled: true,
        include_profile: true,
        include_meetings: false,
        include_persons: false,
        include_tasks: false,
        include_recipes: false,
        include_dictations: false,
        include_context_snapshots: false,
        include_clipboard: false,
        ..Default::default()
    };

    let snap = master
        .export_cloud_sync_snapshot(&settings, "1.9.15", "MacBook Pro")
        .unwrap();

    let replica = StorageEngine::open_in_memory_replica().unwrap();
    replica.import_cloud_sync_snapshot(&snap).unwrap();

    let synced = replica
        .get_vocabulary_by_id("voc_k8s_sync")
        .unwrap()
        .expect("Synced vocabulary entry must exist in replica");
    assert_eq!(synced.term, "Kubernetes");
    assert_eq!(synced.phonetic_hint.as_deref(), Some("Ku-ber-ne-tes"));
    assert_eq!(synced.category, "Infrastruktur");
    assert_eq!(synced.project_tag.as_deref(), Some("cloud"));
    assert_eq!(synced.misspellings, vec!["Kubernetis"]);
    assert_eq!(synced.source, "auto_dictation");
    // Usage counters stay on the desktop.
    assert_eq!(synced.use_count, 0);
    assert_eq!(synced.last_used_at, None);

    // Legacy JSON without the 4 new vocabulary fields must deserialize with defaults and import cleanly
    let legacy_payload_json = r#"{
        "vocabulary": [
            {
                "id": "voc_legacy_wire",
                "term": "SQLCipher",
                "phonetic_hint": "SQL Cipher",
                "category": "Sicherheit",
                "project_tag": "core",
                "created_at": "2026-01-01T00:00:00Z"
            }
        ]
    }"#;
    let legacy_payload: CloudSyncPayload = serde_json::from_str(legacy_payload_json).unwrap();
    assert_eq!(legacy_payload.vocabulary.len(), 1);
    assert!(legacy_payload.vocabulary[0].misspellings.is_empty());
    assert_eq!(legacy_payload.vocabulary[0].source, "manual");
    assert_eq!(legacy_payload.vocabulary[0].use_count, 0);
    assert!(legacy_payload.vocabulary[0].last_used_at.is_none());

    let policy = settings.policy_projection();
    let hash =
        cloud_sync::compute_cloud_sync_hash(CLOUD_SYNC_FORMAT_VERSION, &policy, &legacy_payload)
            .unwrap();
    let legacy_snap = CloudSyncSnapshot {
        format_version: CLOUD_SYNC_FORMAT_VERSION,
        app_version: "1.9.14".into(),
        exported_at: Utc::now(),
        device_name: "Legacy Mac".into(),
        content_hash: hash,
        policy,
        counts: legacy_payload.counts(),
        payload: legacy_payload,
    };
    let legacy_replica = StorageEngine::open_in_memory_replica().unwrap();
    legacy_replica
        .import_cloud_sync_snapshot(&legacy_snap)
        .unwrap();
    let imported_legacy = legacy_replica
        .get_vocabulary_by_id("voc_legacy_wire")
        .unwrap()
        .unwrap();
    assert_eq!(imported_legacy.term, "SQLCipher");
    assert!(imported_legacy.misspellings.is_empty());
    assert_eq!(imported_legacy.source, "manual");
    assert_eq!(imported_legacy.use_count, 0);
    assert!(imported_legacy.last_used_at.is_none());
}

#[test]
fn voiceprint_gallery_scaling_and_runner_up_margin_prevent_false_matches() {
    let store = StorageEngine::open_in_memory().unwrap();
    let dim = 64usize;

    // Enroll 15 distinct neural voiceprint profiles (triggers gallery-size threshold & margin scaling)
    for i in 0..15usize {
        let mut emb = vec![0.0f32; dim];
        emb[i] = 1.0;
        let person = Person {
            id: format!("per_gal_{i}"),
            full_name: format!("Speaker {i}"),
            email: None,
            company: None,
            role_notes: String::new(),
            voiceprint_samples: 3,
            voiceprint_confidence: 0.9,
            voiceprint_model: VOICEPRINT_MODEL_NEURAL.to_string(),
            meeting_count: 1,
            open_commitments: vec![],
            last_seen_at: Some(Utc::now()),
        };
        store.upsert_person(&person).unwrap();
        store
            .save_person_voiceprint_with_model(&person.id, &emb, VOICEPRINT_MODEL_NEURAL, 3, 0.9)
            .unwrap();
    }

    // 1. Borderline probe scoring ~0.69 against Speaker 0 (above single-speaker 0.68,
    //    but below 15-profile scaled threshold ~0.709) -> must be rejected!
    let mut borderline = vec![0.0f32; dim];
    borderline[0] = 0.69;
    borderline[40] = (1.0f32 - 0.69 * 0.69).sqrt();
    assert!(
        store
            .match_voiceprint_for_model(&borderline, VOICEPRINT_MODEL_NEURAL, &[], &[], 0.68)
            .unwrap()
            .is_none(),
        "Large-gallery scaling must reject weak 0.69 probe when 15 profiles are enrolled"
    );

    // 2. High-similarity ambiguous probe with tiny runner-up margin must be rejected even at > 0.88 similarity
    let mut close_a = vec![0.0f32; dim];
    close_a[50] = 0.995;
    close_a[51] = (1.0f32 - 0.995 * 0.995).sqrt();
    let mut close_b = vec![0.0f32; dim];
    close_b[50] = 0.995;
    close_b[51] = -(1.0f32 - 0.995 * 0.995).sqrt();
    for (id, name, emb) in [
        ("per_close_a", "Close Alpha", close_a),
        ("per_close_b", "Close Beta", close_b),
    ] {
        store
            .upsert_person(&Person {
                id: id.into(),
                full_name: name.into(),
                email: None,
                company: None,
                role_notes: String::new(),
                voiceprint_samples: 3,
                voiceprint_confidence: 0.9,
                voiceprint_model: VOICEPRINT_MODEL_NEURAL.to_string(),
                meeting_count: 1,
                open_commitments: vec![],
                last_seen_at: Some(Utc::now()),
            })
            .unwrap();
        store
            .save_person_voiceprint_with_model(id, &emb, VOICEPRINT_MODEL_NEURAL, 3, 0.9)
            .unwrap();
    }
    let mut ambiguous_high = vec![0.0f32; dim];
    ambiguous_high[50] = 0.999;
    ambiguous_high[51] = 0.04;
    let norm = (ambiguous_high[50].powi(2) + ambiguous_high[51].powi(2)).sqrt();
    ambiguous_high[50] /= norm;
    ambiguous_high[51] /= norm;
    assert!(
        store
            .match_voiceprint_for_model(&ambiguous_high, VOICEPRINT_MODEL_NEURAL, &[], &[], 0.68)
            .unwrap()
            .is_none(),
        "Ambiguous high-similarity probe with tiny runner-up margin must be rejected"
    );

    // 3. Strong, unambiguous probe (~0.94 to Speaker 2) matches Speaker 2 cleanly
    let mut clear_probe = vec![0.0f32; dim];
    clear_probe[2] = 0.94;
    clear_probe[41] = (1.0f32 - 0.94 * 0.94).sqrt();
    let matched = store
        .match_voiceprint_for_model(&clear_probe, VOICEPRINT_MODEL_NEURAL, &[], &[], 0.68)
        .unwrap()
        .expect("Clear high-confidence probe should match Speaker 2");
    assert_eq!(matched.0.id, "per_gal_2");
}

#[test]
fn context_task_screenshot_persists_raster_and_rejects_svg() {
    let store = StorageEngine::open_in_memory().unwrap();
    let now = Utc::now();
    let task = ContextTask {
        id: "ctx_shot_test".into(),
        task: "Check deployment logs".into(),
        owner: "Ich".into(),
        requester: None,
        due_hint: None,
        project_tag: None,
        status: "accepted".into(),
        confidence: 0.92,
        direction: "direct_request_to_me".into(),
        extraction_mode: "hybrid_llm".into(),
        rationale: "Direct ping".into(),
        evidence_quote: "Please check deployment logs".into(),
        source_kind: "chat".into(),
        source_app: "Slack".into(),
        source_window_title: "#ops".into(),
        source_url: None,
        source_snapshot_id: Some("snap_ops_1".into()),
        source_episode_id: None,
        fingerprint_hash: "fp_shot_test".into(),
        notified_at: None,
        created_at: now,
        updated_at: now,
        expires_at: None,
        completed_at: None,
        completion_source: None,
        completion_evidence: None,
        completion_app: None,
        has_screenshot: false,
    };
    store.upsert_context_task(&task, &[]).unwrap();

    // SVG data URLs must be rejected without persisting
    assert!(!store
        .set_context_task_screenshot(&task.id, "data:image/svg+xml;base64,PHN2Zy8+")
        .unwrap());
    assert!(store
        .get_context_task_screenshot(&task.id)
        .unwrap()
        .is_none());

    // Valid PNG data URL persists and surfaces has_screenshot=true
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    assert!(store.set_context_task_screenshot(&task.id, png).unwrap());
    assert_eq!(
        store
            .get_context_task_screenshot(&task.id)
            .unwrap()
            .as_deref(),
        Some(png)
    );
    let listed = store.list_context_tasks(None, 20).unwrap();
    let loaded = listed.iter().find(|t| t.id == task.id).unwrap();
    assert!(loaded.has_screenshot);
}

/// v1.9.15 shipped schema v6 (context-task screenshots), so installed databases must still
/// receive the vocabulary columns via v7.
#[test]
fn schema_v7_upgrades_shipped_v6_database_without_vocabulary_columns() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(migrations::SCHEMA_SQL).unwrap();
    conn.execute_batch("ALTER TABLE context_tasks ADD COLUMN screenshot_data_url TEXT")
        .ok();
    conn.pragma_update(None, "user_version", 6u32).unwrap();

    migrations::apply_schema_migrations(&conn).unwrap();

    assert_eq!(
        migrations::read_schema_version(&conn).unwrap(),
        migrations::LATEST_SCHEMA_VERSION
    );
    conn.query_row(
        "SELECT COUNT(misspellings_json) + COUNT(source) + COUNT(use_count) + COUNT(last_used_at)
         FROM custom_vocabulary",
        [],
        |row| row.get::<_, i64>(0),
    )
    .unwrap();
}

#[test]
fn ai_settings_report_connected_providers_and_replace_retired_models() {
    let store = StorageEngine::open_in_memory().unwrap();
    store
        .secrets()
        .set_secret("deepseek_api_key", "sk-test")
        .unwrap();
    let mut cfg = store.get_ai_settings().unwrap();
    assert!(cfg
        .connected_llm_providers
        .contains(&"deepseek".to_string()));

    cfg.llm_provider = "anthropic".into();
    cfg.llm_model = "claude-sonnet-4-20250514".into();
    // Empty provider means "same as main LLM".
    cfg.chat_llm_model = "claude-3-5-haiku-latest".into();
    cfg.voice_typing_llm_provider = "custom:ep_1".into();
    cfg.voice_typing_llm_model = "claude-sonnet-4-20250514".into();
    store.save_ai_settings(&cfg).unwrap();

    let loaded = store.get_ai_settings().unwrap();
    assert_eq!(loaded.llm_model, "claude-sonnet-5-6");
    assert_eq!(loaded.chat_llm_model, "claude-haiku-5-5");
    assert_eq!(loaded.voice_typing_llm_model, "claude-sonnet-4-20250514");
}

#[test]
fn trash_restores_a_meeting_exactly_and_hides_it_meanwhile() {
    let store = StorageEngine::open_in_memory().unwrap();
    let before = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
    let snapshot = |s: &StorageEngine| {
        let conn = s.conn.lock();
        [
            "transcript_segments",
            "screenshare_frames",
            "meeting_participants",
            "meeting_folder_links",
            "meeting_note_revisions",
            "memory_vectors",
            "memory_fts",
        ]
        .map(|t| {
            conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        })
    };
    let counts = snapshot(&store);
    let hits = store.search_text("Zwischenablage", &[], 50).unwrap().len();
    let semantic = |s: &StorageEngine| {
        s.search_hybrid("ScreenCaptureKit", 50, None, None, None)
            .unwrap()
            .iter()
            .filter(|h| h.metadata["meeting_id"] == "mtg_arch_sync")
            .count()
    };
    let semantic_before = semantic(&store);
    assert!(semantic_before > 0);

    let item = store.trash_meeting("mtg_arch_sync").unwrap().unwrap();
    assert!(store.get_meeting_detail("mtg_arch_sync").unwrap().is_none());
    assert_eq!(semantic(&store), 0);
    assert_eq!(store.list_trash().unwrap().len(), 1);
    assert!(store.purge_expired_trash().unwrap().is_empty());

    assert!(store.restore_trash_item(&item.id).unwrap());
    let after = store.get_meeting_detail("mtg_arch_sync").unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        serde_json::to_value(&after).unwrap()
    );
    assert_eq!(snapshot(&store), counts);
    assert_eq!(semantic(&store), semantic_before);
    assert_eq!(
        store.search_text("Zwischenablage", &[], 50).unwrap().len(),
        hits
    );
    assert!(store.list_trash().unwrap().is_empty());
    assert!(!store.restore_trash_item(&item.id).unwrap());
    assert!(store.trash_meeting("gibt_es_nicht").unwrap().is_none());
}

#[test]
fn trash_restores_a_contact_with_voiceprint_and_links() {
    let store = StorageEngine::open_in_memory().unwrap();
    let person = store
        .list_persons()
        .unwrap()
        .into_iter()
        .find(|p| p.full_name == "Anna Weber")
        .unwrap();
    let state = |s: &StorageEngine| {
        s.conn
            .lock()
            .query_row(
                "SELECT (SELECT count(*) FROM meeting_participants WHERE person_id = ?1),
                        (SELECT count(*) FROM transcript_segments WHERE person_id = ?1),
                        (SELECT hex(voiceprint_blob) FROM persons WHERE id = ?1)",
                [&person.id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .unwrap()
    };
    let before = state(&store);
    assert!(before.0 > 0 && before.1 > 0);
    let item = store.trash_person(&person.id).unwrap().unwrap();
    assert_eq!(state(&store), (0, 0, None));

    // A meeting deleted and restored meanwhile must not keep a link to a missing contact
    let meeting = store.trash_meeting("mtg_arch_sync").unwrap().unwrap();
    store.restore_trash_item(&meeting.id).unwrap();

    store.restore_trash_item(&item.id).unwrap();
    assert_eq!(state(&store), before);
}

/// Slow work (AI summary, import, a last audio piece) can end after the user deleted the meeting.
#[test]
fn late_writes_do_not_bring_back_a_trashed_meeting() {
    let store = StorageEngine::open_in_memory().unwrap();
    let id = "mtg_arch_sync";
    let before = store.get_meeting_detail(id).unwrap().unwrap();
    assert!(!before.transcript.is_empty() && !before.screenshares.is_empty());
    let item = store.trash_meeting(id).unwrap().unwrap();

    assert!(!store.update_meeting(&before.meeting).unwrap());
    assert!(!store
        .insert_transcript_segment(&before.transcript[0])
        .unwrap());
    store
        .replace_system_transcript_segments(id, &before.transcript, &before.meeting.participants)
        .unwrap();
    store
        .insert_screenshare_frame(&before.screenshares[0])
        .unwrap();
    assert!(store
        .record_meeting_note_revision(id, "neu", "neu", "general", "x", "enhance", None)
        .unwrap()
        .is_none());

    {
        let conn = store.conn.lock();
        let rows = |sql: &str| conn.query_row(sql, [id], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(rows("SELECT COUNT(*) FROM meetings WHERE id = ?1"), 0);
        for table in [
            "transcript_segments",
            "meeting_participants",
            "screenshare_frames",
            "meeting_note_revisions",
        ] {
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE meeting_id = ?1");
            assert_eq!(rows(&sql), 0, "{table}");
        }
        let docs =
            "SELECT COUNT(*) FROM memory_vectors WHERE metadata_json LIKE '%' || ?1 || '\"%'";
        assert_eq!(rows(docs), 0);
    }
    assert!(store.restore_trash_item(&item.id).unwrap());
    let after = store.get_meeting_detail(id).unwrap().unwrap();
    assert_eq!(after.transcript.len(), before.transcript.len());
    assert!(store.update_meeting(&after.meeting).unwrap());
}

#[test]
fn trash_expires_and_can_be_emptied() {
    let store = StorageEngine::open_in_memory().unwrap();
    let old = store.trash_meeting("mtg_arch_sync").unwrap().unwrap();
    store.trash_meeting("mtg_arch_sync_prev").unwrap().unwrap();
    store
        .conn
        .lock()
        .execute(
            "UPDATE trash_items SET deleted_at = ?2 WHERE id = ?1",
            params![old.id, (Utc::now() - Duration::days(31)).to_rfc3339()],
        )
        .unwrap();
    let purged = store.purge_expired_trash().unwrap();
    assert_eq!(purged.len(), 1);
    assert_eq!(purged[0].item_id, "mtg_arch_sync");
    assert_eq!(store.delete_trash(None).unwrap().len(), 1);
    assert!(store.list_trash().unwrap().is_empty());
}

#[test]
fn restoring_a_live_meeting_finishes_it() {
    let store = StorageEngine::open_in_memory().unwrap();
    let mut meeting = store
        .get_meeting_detail("mtg_arch_sync")
        .unwrap()
        .unwrap()
        .meeting;
    meeting.status = MeetingStatus::Live;
    meeting.ended_at = None;
    store.save_meeting(&meeting).unwrap();
    let item = store.trash_meeting(&meeting.id).unwrap().unwrap();
    store.restore_trash_item(&item.id).unwrap();
    let restored = store.get_meeting_detail(&meeting.id).unwrap().unwrap();
    assert_eq!(restored.meeting.status, MeetingStatus::Completed);
    assert!(restored.meeting.ended_at.is_some());
}

#[test]
fn text_search_finds_transcripts_and_ai_notes_but_nothing_unrelated() {
    let store = StorageEngine::open_in_memory().unwrap();
    let segment = store
        .get_meeting_detail("mtg_arch_sync")
        .unwrap()
        .unwrap()
        .transcript[0]
        .clone();
    let words: Vec<&str> = segment
        .text
        .split_whitespace()
        .filter(|w| w.chars().all(char::is_alphabetic))
        .take(3)
        .collect();
    let hits = store
        .search_text(&words.join(" "), &["transcript"], 20)
        .unwrap();
    let hit = hits
        .iter()
        .find(|h| h.doc_id == format!("transcript:{}", segment.id))
        .unwrap();
    assert_eq!(hit.metadata["meeting_id"], "mtg_arch_sync");
    assert!(hit.excerpt.contains('\u{2}'));
    assert!(store
        .search_text("hamming", &["meeting"], 20)
        .unwrap()
        .iter()
        .any(|h| h.doc_id == "meeting:mtg_arch_sync"));
    assert!(store
        .search_text("hamming quarkkuchen", &[], 20)
        .unwrap()
        .is_empty());
    for odd in ["", "  ", "\" OR *", "title:x (", "NEAR("] {
        store.search_text(odd, &[], 20).unwrap();
    }
}

#[test]
fn backup_round_trip_works_with_a_different_master_key() {
    let dir = std::env::temp_dir().join(format!("bt_backup_{}", uuid::Uuid::new_v4()));
    let (a_path, b_path) = (dir.join("a/backtext.db"), dir.join("b/backtext.db"));
    let file = dir.join("sicherung's.btbackup");
    let a = StorageEngine::open_replica(&a_path).unwrap();
    a.ensure_defaults_seeded().unwrap();
    a.update_meeting_title("mtg_arch_sync", "Nur in der Sicherung")
        .unwrap();
    let hits = a.search_text("hamming", &[], 50).unwrap().len();
    assert!(hits > 0);

    assert!(a.create_backup(&file, "kurz").is_err());
    a.create_backup(&file, "x'geheim \"1\"").unwrap();
    let raw = std::fs::read(&file).unwrap();
    assert!(!raw.starts_with(b"SQLite format 3"));
    assert!(!raw.windows(20).any(|w| w == b"Nur in der Sicherung"));

    let b = StorageEngine::open_replica(&b_path).unwrap();
    assert!(b.stage_restore(&file, "falsches Passwort").is_err());
    assert!(b.stage_restore(&a_path, "x'geheim \"1\"").is_err());
    assert!(!StorageEngine::apply_pending_restore(&b_path).unwrap());
    b.stage_restore(&file, "x'geheim \"1\"").unwrap();
    drop(b);
    assert!(StorageEngine::apply_pending_restore(&b_path).unwrap());
    assert!(!StorageEngine::apply_pending_restore(&b_path).unwrap());

    let b = StorageEngine::open_replica(&b_path).unwrap();
    assert_eq!(
        b.schema_version().unwrap(),
        crate::migrations::LATEST_SCHEMA_VERSION
    );
    assert_eq!(b.search_text("hamming", &[], 50).unwrap().len(), hits);
    assert_eq!(
        b.get_meeting_detail("mtg_arch_sync")
            .unwrap()
            .unwrap()
            .meeting
            .title,
        "Nur in der Sicherung"
    );
    assert!(dir.join("b/backtext.db.before-restore").exists());
    b.purge_replaced_database();
    assert!(dir.join("b/backtext.db.before-restore").exists());
    drop((a, b));
    let _ = std::fs::remove_dir_all(&dir);
}
