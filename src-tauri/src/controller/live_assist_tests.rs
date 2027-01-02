use super::super::tests::TempDirGuard;
use super::*;
use backtext_platform::SimulatorPlatformSensors;

/// Waits until the state fits. Fails after five seconds.
async fn wait_for(ctrl: &AppController, what: &str, ok: impl Fn(&LiveAssistRuntime) -> bool) {
    for _ in 0..250 {
        if ok(&ctrl.live_assist.lock()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for: {what}");
}

fn segment(meeting_id: &str, text: &str) -> TranscriptSegment {
    TranscriptSegment {
        id: format!("seg_{}", text.len()),
        meeting_id: meeting_id.into(),
        speaker_label: "S1".into(),
        speaker_name: "Kundin".into(),
        person_id: None,
        channel: AudioChannel::System,
        start_ms: 9_000_000,
        end_ms: 9_004_000,
        text: text.into(),
        confidence: 1.0,
    }
}

struct Recording {
    ctrl: AppController,
    id: String,
    sensors: SimulatorPlatformSensors,
    _dir: TempDirGuard,
}

/// A controller that "records" a demo meeting with one approved and one unchecked entry.
fn recording(share: ScreenShareState) -> Recording {
    let dir = TempDirGuard::new(&format!("bt_live_assist_{}", uuid::Uuid::new_v4().simple()));
    let mut ctrl = AppController::open_at(dir.0.join("backtext.db")).unwrap();
    let sensors = SimulatorPlatformSensors::new();
    sensors.inject_screen_share(share);
    ctrl.sensors = Arc::new(sensors.clone());
    let storage = &ctrl.storage;
    let id = storage.list_meetings().unwrap()[0].id.clone();
    let entry = |id: &str, question: &str, approved| CheatSheetEntry {
        id: id.into(),
        question: question.into(),
        answer: "Antwort".into(),
        approved,
        ..Default::default()
    };
    storage
        .save_cheat_sheet(CheatSheet {
            meeting_id: id.clone(),
            entries: vec![
                entry(
                    "betrieb",
                    "Wer übernimmt den Betrieb nach dem Projekt?",
                    true,
                ),
                entry("offen", "Was kosten die Lizenzen?", false),
            ],
            generated_at: None,
        })
        .unwrap();
    *ctrl.capture_status.lock() = CaptureStatus::RecordingMeeting {
        meeting_id: id.clone(),
        meeting_title: "Test".into(),
        started_at: Utc::now(),
    };
    Recording {
        ctrl,
        id,
        sensors,
        _dir: dir,
    }
}

#[tokio::test]
async fn approved_entry_is_shown_without_the_ai_and_next_to_the_open_sheet() {
    let Recording { ctrl, id, _dir, .. } = recording(ScreenShareState::NotSharing);
    ctrl.toggle_cheat_sheet_overlay(None);
    wait_for(&ctrl, "sheet", |rt| rt.sheet.visible).await;
    assert_eq!(ctrl.live_assist_state().1.entries.len(), 1, "only approved");

    let seg = segment(&id, "Wer übernimmt denn den Betrieb nach dem Projekt?");
    ctrl.storage.insert_transcript_segment(&seg).unwrap();
    ctrl.match_live_cheat_sheet(&seg);
    ctrl.start_live_assist(false);
    wait_for(&ctrl, "answer", |rt| {
        rt.answer.phase == LiveAssistPhase::Done
    })
    .await;

    let (answer, sheet) = ctrl.live_assist_state();
    assert!(answer.visible && sheet.visible, "both are open at once");
    assert_eq!(answer.verified.unwrap().id, "betrieb");
    assert_eq!(sheet.matched_id.as_deref(), Some("betrieb"));

    ctrl.close_live_answer();
    let (answer, sheet) = ctrl.live_assist_state();
    assert!(
        !answer.visible && sheet.visible,
        "closing one keeps the other"
    );

    ctrl.stop_recorder_for_meeting(&id);
    assert!(!ctrl.live_assist_state().1.visible, "meeting ended");
}

#[tokio::test]
async fn nothing_is_visible_while_sharing_or_when_unknown() {
    for state in [ScreenShareState::Sharing, ScreenShareState::Unknown] {
        let Recording { ctrl, _dir, .. } = recording(state);
        ctrl.start_live_assist(false);
        ctrl.toggle_cheat_sheet_overlay(None);
        wait_for(&ctrl, "blocked", |rt| {
            rt.answer.blocked == Some(state) && rt.sheet.blocked == Some(state)
        })
        .await;
        let (answer, sheet) = ctrl.live_assist_state();
        assert!(!answer.visible && !sheet.visible);

        let mut settings = ctrl.storage.get_live_assist_settings().unwrap();
        settings.hide_while_sharing = false;
        ctrl.storage.save_live_assist_settings(&settings).unwrap();
        ctrl.start_live_assist(false);
        wait_for(&ctrl, "visible on request", |rt| rt.answer.visible).await;
    }
}

#[tokio::test]
async fn starting_a_share_closes_the_answer_and_only_pauses_the_sheet() {
    let Recording {
        ctrl,
        sensors,
        _dir,
        ..
    } = recording(ScreenShareState::NotSharing);
    ctrl.toggle_cheat_sheet_overlay(None);
    wait_for(&ctrl, "sheet", |rt| rt.sheet.visible).await;
    ctrl.live_assist.lock().answer.visible = true;

    sensors.inject_screen_share(ScreenShareState::Sharing);
    wait_for(&ctrl, "hidden", |rt| {
        !rt.sheet.visible && !rt.answer.visible
    })
    .await;
    sensors.inject_screen_share(ScreenShareState::NotSharing);
    wait_for(&ctrl, "sheet back", |rt| rt.sheet.visible).await;
    assert!(!ctrl.live_assist_state().0.visible);
}

#[tokio::test]
async fn without_a_recording_the_card_says_so() {
    let Recording { ctrl, _dir, .. } = recording(ScreenShareState::NotSharing);
    *ctrl.capture_status.lock() = CaptureStatus::Active;
    ctrl.start_live_assist(false);
    wait_for(&ctrl, "error", |rt| {
        rt.answer.phase == LiveAssistPhase::Error
    })
    .await;
    let answer = ctrl.live_assist_state().0;
    assert!(answer.visible && answer.error.unwrap().contains("Aufnahme"));
}

#[tokio::test]
async fn flush_wakes_the_answer_and_ignores_other_meetings() {
    let Recording { ctrl, id, _dir, .. } = recording(ScreenShareState::NotSharing);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let waiters = ctrl.set_recorder_flush(&id, Some(tx));
    let started = Instant::now();
    tokio::join!(ctrl.flush_recorder(&id), async {
        rx.recv().await.unwrap();
        for waiter in waiters.lock().drain(..) {
            let _ = waiter.send(());
        }
    });
    ctrl.flush_recorder("another").await;
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(rx.try_recv().is_err());
}
