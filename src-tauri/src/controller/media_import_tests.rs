use super::recording::AudioTiming;
use super::*;
use backtext_ai::TranscribedUtterance;
use backtext_meeting::write_wav_pcm16;
use futures_util::future::BoxFuture;
use std::path::Path;

pub(crate) type FakeStt =
    Arc<dyn Fn(PathBuf) -> BoxFuture<'static, Result<Vec<TranscribedUtterance>>> + Send + Sync>;

/// Gets the real speaker separation and decides when to run it.
pub(crate) type FakeDiarization = Arc<dyn Fn(Box<dyn FnOnce() + '_>) + Send + Sync>;

/// Replaces the parts of an import that need a model or a network.
#[derive(Default)]
pub(crate) struct ImportFakes {
    pub(crate) stt: Option<FakeStt>,
    pub(crate) summary_fails: bool,
    pub(crate) diarization: Option<FakeDiarization>,
}

const RATE: u32 = 16_000;
const LINE: &str =
    "Wir verschieben den Start auf Montag und informieren heute noch alle Beteiligten.";

struct Setup {
    ctrl: AppController,
    dir: PathBuf,
    events: tokio::sync::broadcast::Receiver<BacktextEvent>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Setup {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("bt_media_import_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctrl = AppController::open_at(dir.join("backtext.db")).unwrap();
        let events = ctrl.events.subscribe();
        Self { ctrl, dir, events }
    }

    /// The fake answers the n-th transcribed piece (from 0) with `answer(n)`.
    fn with_stt(
        answer: impl Fn(usize) -> Result<Vec<TranscribedUtterance>> + Send + Sync + 'static,
    ) -> Self {
        let setup = Self::new();
        let calls = AtomicU64::new(0);
        setup.set_stt(Arc::new(move |_| {
            let n = calls.fetch_add(1, Ordering::SeqCst) as usize;
            let result = answer(n);
            Box::pin(async move { result })
        }));
        setup
    }

    fn set_stt(&self, stt: FakeStt) {
        self.ctrl.import_fakes.lock().stt = Some(stt);
    }

    fn file(&self, name: &str, samples: &[f32]) -> PathBuf {
        let path = self.dir.join(name);
        write_wav_pcm16(&path, RATE, samples).unwrap();
        path
    }

    async fn start(&self, path: &Path) -> Result<String> {
        self.ctrl.start_media_import(path.to_str().unwrap()).await
    }

    /// All progress reports up to the end of the import.
    async fn progress(&mut self) -> Vec<MediaImportState> {
        let mut seen = Vec::new();
        loop {
            let event =
                tokio::time::timeout(std::time::Duration::from_secs(60), self.events.recv())
                    .await
                    .expect("import never ended");
            match event {
                Ok(BacktextEvent::MediaImportProgress(state)) => {
                    let ended = matches!(
                        state.stage,
                        MediaImportStage::Done
                            | MediaImportStage::Error
                            | MediaImportStage::Cancelled
                    );
                    seen.push(state);
                    if ended {
                        return seen;
                    }
                }
                Ok(_) => {}
                Err(err) => panic!("event stream broke: {err}"),
            }
        }
    }

    async fn end(&mut self) -> MediaImportState {
        self.progress().await.pop().unwrap()
    }

    fn meeting(&self, id: &str) -> Option<backtext_core::MeetingDetail> {
        self.ctrl.storage.get_meeting_detail(id).unwrap()
    }

    fn meeting_count(&self) -> usize {
        self.ctrl.storage.list_meetings().unwrap().len()
    }

    /// Nothing of an ended import may stay behind.
    fn assert_cleaned_up(&self, meeting_id: &str) {
        assert!(!self.dir.join("media-import").exists());
        assert!(self.ctrl.get_media_import().is_none());
        assert!(!self.ctrl.live_sessions.lock().contains_key(meeting_id));
    }

    /// Deleted for good: no meeting, nothing in the trash and no orphaned transcript lines.
    fn assert_gone(&self, meeting_id: &str) {
        assert!(self.meeting(meeting_id).is_none());
        assert!(self.ctrl.storage.list_trash().unwrap().is_empty());
        assert!(self.transcript_hits().is_empty());
        self.assert_cleaned_up(meeting_id);
    }

    fn transcript_hits(&self) -> Vec<TextSearchHit> {
        self.ctrl
            .storage
            .search_text("verschieben den Start auf Montag", &["transcript"], 20)
            .unwrap()
    }
}

fn utterance(start_ms: u64, text: &str) -> TranscribedUtterance {
    TranscribedUtterance {
        start_ms,
        end_ms: start_ms + 4_000,
        text: text.into(),
        speaker_hint: None,
        confidence: 0.9,
    }
}

fn speech(secs: usize) -> Vec<f32> {
    (0..secs * RATE as usize)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            0.3 * (t * 150.0 * std::f32::consts::TAU).sin()
                + 0.15 * (t * 300.0 * std::f32::consts::TAU).sin()
        })
        .collect()
}

/// 90 s with a pause from 55 s to 56 s, so the second piece starts inside the pause.
fn speech_in_two_pieces() -> Vec<f32> {
    let mut samples = speech(90);
    samples[55 * RATE as usize..56 * RATE as usize].fill(0.0);
    samples
}

#[tokio::test]
async fn imported_file_becomes_a_meeting_with_file_positions() {
    let mut setup = Setup::with_stt(|n| {
        Ok(vec![
            utterance(2_000, &format!("Teil {n}, Anfang. {LINE}")),
            utterance(20_000, &format!("Teil {n}, Ende. {LINE}")),
        ])
    });
    let path = setup.file("Kundentermin Mai.wav", &speech_in_two_pieces());
    let bytes_before = std::fs::read(&path).unwrap();
    let modified = Utc::now() - Duration::days(3);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified.into())
        .unwrap();

    let id = setup.start(&path).await.unwrap();
    let progress = setup.progress().await;

    let stages: Vec<_> = progress.iter().map(|p| p.stage).collect();
    assert_eq!(stages.first(), Some(&MediaImportStage::Converting));
    assert!(stages.contains(&MediaImportStage::Transcribing));
    assert!(stages.contains(&MediaImportStage::Summarizing));
    assert_eq!(stages.last(), Some(&MediaImportStage::Done));
    assert!(progress
        .windows(2)
        .all(|w| w[0].progress_pct <= w[1].progress_pct));
    assert!(progress
        .iter()
        .all(|p| p.meeting_id == id && p.file_name == "Kundentermin Mai.wav"));
    assert_eq!(progress.last().unwrap().progress_pct, 100);

    let detail = setup.meeting(&id).unwrap();
    let meeting = &detail.meeting;
    assert_eq!(meeting.title, "Kundentermin Mai");
    assert_eq!(meeting.detected_app, "Datei-Import");
    assert_eq!(meeting.status, MeetingStatus::Completed);
    let close =
        |a: chrono::DateTime<Utc>, b: chrono::DateTime<Utc>| (a - b).num_milliseconds().abs() <= 1;
    assert!(close(meeting.ended_at.unwrap(), modified));
    assert!(close(
        meeting.started_at,
        modified - Duration::milliseconds(90_000)
    ));
    assert!(!meeting.enhanced_markdown.is_empty());

    let starts: Vec<u64> = detail.transcript.iter().map(|s| s.start_ms).collect();
    assert_eq!(starts.len(), 4, "{:?}", detail.transcript);
    assert_eq!(starts[..2], [2_000, 20_000]);
    let second_piece = starts[2] - 2_000;
    assert!((55_000..=56_000).contains(&second_piece));
    assert_eq!(starts[3], second_piece + 20_000);
    assert!(detail
        .transcript
        .iter()
        .all(|s| s.channel == AudioChannel::System));

    let (status, declined) = setup.ctrl.take_capture_status_and_decline();
    assert!(matches!(status, CaptureStatus::Active));
    assert!(!declined, "an import says nothing about a running call");
    assert_eq!(std::fs::read(&path).unwrap(), bytes_before);
    setup.assert_cleaned_up(&id);
}

#[tokio::test]
async fn refused_files_create_no_meeting() {
    let setup = Setup::with_stt(|_| Ok(vec![utterance(0, LINE)]));
    let before = setup.meeting_count();
    let refusal = |res: Result<String>| res.unwrap_err().to_string();

    let notes = setup.dir.join("notes.txt");
    std::fs::write(&notes, "text").unwrap();
    assert!(refusal(setup.start(&notes).await).contains("Dateiformat"));
    let missing = setup.dir.join("missing.mp3");
    assert!(refusal(setup.start(&missing).await).contains("nicht gelesen"));
    let folder = setup.dir.join("folder.mp4");
    std::fs::create_dir(&folder).unwrap();
    assert!(refusal(setup.start(&folder).await).contains("nicht gelesen"));
    let fake_audio = setup.dir.join("broken.mp3");
    std::fs::write(&fake_audio, "text").unwrap();
    assert!(refusal(setup.start(&fake_audio).await).contains("nicht unterstützt"));
    assert!(setup.ctrl.get_media_import().is_none());

    let wav = setup.file("ok.wav", &speech(2));
    setup.ctrl.import_fakes.lock().stt = None;
    assert!(refusal(setup.start(&wav).await).contains("Spracherkennung"));

    assert_eq!(setup.meeting_count(), before);
}

/// A WAV header can claim any byte rate, which makes a tiny file four hours long.
#[tokio::test]
async fn file_longer_than_four_hours_is_refused() {
    let mut setup = Setup::with_stt(|_| Ok(vec![utterance(0, LINE)]));
    let before = setup.meeting_count();
    let path = setup.file("long.wav", &speech(1));
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[28..32].copy_from_slice(&2u32.to_le_bytes());
    std::fs::write(&path, bytes).unwrap();

    let err = setup.start(&path).await.unwrap_err();
    assert!(err.to_string().contains("4 Stunden"), "{err}");
    let end = setup.end().await;
    assert_eq!(end.stage, MediaImportStage::Error);
    assert_eq!(end.error, Some(err.to_string()));
    assert_eq!(setup.meeting_count(), before);
    setup.assert_cleaned_up(&end.meeting_id);
}

#[tokio::test]
async fn import_is_refused_while_a_meeting_is_recorded() {
    let setup = Setup::with_stt(|_| Ok(vec![utterance(0, LINE)]));
    let live = setup
        .ctrl
        .start_live_meeting(None, Some("Teams Call".into()), None)
        .unwrap();
    let before = setup.meeting_count();
    let wav = setup.file("ok.wav", &speech(2));

    let err = setup.start(&wav).await.unwrap_err();
    assert!(err.to_string().contains("Aufnahme"), "{err}");
    assert_eq!(setup.meeting_count(), before);
    assert!(matches!(
        setup.ctrl.current_capture_status(),
        CaptureStatus::RecordingMeeting { meeting_id, .. } if meeting_id == live.meeting.id
    ));
}

/// Answers the first `answered` pieces and then hangs until the import is stopped.
fn hanging_stt(answered: usize) -> (FakeStt, Arc<tokio::sync::Notify>) {
    let hangs = Arc::new(tokio::sync::Notify::new());
    let notify = hangs.clone();
    let calls = Arc::new(AtomicU64::new(0));
    let stt: FakeStt = Arc::new(move |_| {
        let n = calls.fetch_add(1, Ordering::SeqCst) as usize;
        let notify = notify.clone();
        Box::pin(async move {
            if n >= answered {
                notify.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(vec![utterance(1_000, LINE)])
        })
    });
    (stt, hangs)
}

#[tokio::test]
async fn cancel_before_the_first_line_deletes_the_meeting() {
    let mut setup = Setup::new();
    let (stt, hangs) = hanging_stt(0);
    setup.set_stt(stt);
    let path = setup.file("a.wav", &speech(3));
    let id = setup.start(&path).await.unwrap();
    hangs.notified().await;
    assert!(setup.meeting(&id).is_some());
    assert!(!setup.ctrl.may_stop_idle_stt_server());
    assert_eq!(setup.ctrl.get_media_import().unwrap().meeting_id, id);

    // The one slot is taken, and the meeting cannot be recorded into.
    let second = setup.start(&path).await.unwrap_err();
    assert!(second.to_string().contains("bereits"), "{second}");
    assert!(setup
        .ctrl
        .start_live_meeting(Some(id.clone()), None, None)
        .is_err());

    assert!(setup.ctrl.cancel_media_import());
    assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
    assert!(path.exists());
    setup.assert_gone(&id);
    assert!(setup.ctrl.may_stop_idle_stt_server());
    assert!(!setup.ctrl.cancel_media_import());
}

#[tokio::test]
async fn cancel_after_the_first_line_keeps_the_meeting() {
    let mut setup = Setup::new();
    let (stt, hangs) = hanging_stt(1);
    setup.set_stt(stt);
    let id = setup
        .start(&setup.file("a.wav", &speech_in_two_pieces()))
        .await
        .unwrap();
    hangs.notified().await;

    assert!(setup.ctrl.cancel_media_import());
    assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
    assert_eq!(setup.meeting(&id).unwrap().transcript.len(), 1);
    setup.assert_cleaned_up(&id);
}

#[tokio::test]
async fn trashing_an_import_with_lines_stops_it_and_can_be_undone() {
    let mut setup = Setup::new();
    let (stt, hangs) = hanging_stt(1);
    setup.set_stt(stt);
    let id = setup
        .start(&setup.file("a.wav", &speech_in_two_pieces()))
        .await
        .unwrap();
    hangs.notified().await;

    let trashed = setup.ctrl.delete_meeting(&id).unwrap().unwrap();
    assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
    assert!(setup.meeting(&id).is_none(), "not resurrected");
    assert!(setup.transcript_hits().is_empty());
    assert_eq!(setup.ctrl.storage.list_trash().unwrap().len(), 1);
    assert!(!setup.ctrl.take_capture_status_and_decline().1);
    setup.assert_cleaned_up(&id);

    assert!(setup.ctrl.storage.restore_trash_item(&trashed.id).unwrap());
    let restored = setup.meeting(&id).unwrap();
    assert_eq!(restored.transcript.len(), 1);
    assert_eq!(restored.meeting.status, MeetingStatus::Completed);
}

#[tokio::test]
async fn trashing_an_import_without_lines_deletes_it_for_good() {
    let mut setup = Setup::new();
    let (stt, hangs) = hanging_stt(0);
    setup.set_stt(stt);
    let id = setup.start(&setup.file("a.wav", &speech(3))).await.unwrap();
    hangs.notified().await;
    let recordings = setup.ctrl.meeting_recordings_dir(&id);
    std::fs::create_dir_all(&recordings).unwrap();

    assert!(setup.ctrl.delete_meeting(&id).unwrap().is_none());
    assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
    setup.assert_gone(&id);
    for _ in 0..100 {
        if !recordings.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("recordings were left behind");
}

/// The piece is transcribed in the same moment as the meeting goes into the trash, so the
/// import still tries to store its lines.
#[tokio::test]
async fn lines_that_arrive_after_trashing_are_dropped() {
    let mut setup = Setup::new();
    let ctrl = setup.ctrl.clone();
    let calls = AtomicU64::new(0);
    setup.set_stt(Arc::new(move |_| {
        if calls.fetch_add(1, Ordering::SeqCst) == 1 {
            let id = ctrl.get_media_import().unwrap().meeting_id;
            assert!(ctrl.delete_meeting(&id).unwrap().is_some());
        }
        Box::pin(async { Ok(vec![utterance(1_000, LINE)]) })
    }));
    let id = setup
        .start(&setup.file("a.wav", &speech_in_two_pieces()))
        .await
        .unwrap();

    assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
    assert!(setup.meeting(&id).is_none());
    assert!(setup.transcript_hits().is_empty());
    setup.assert_cleaned_up(&id);
    let item = setup.ctrl.storage.list_trash().unwrap().pop().unwrap();
    assert!(setup.ctrl.storage.restore_trash_item(&item.id).unwrap());
    assert_eq!(setup.meeting(&id).unwrap().transcript.len(), 1);
}

#[tokio::test]
async fn live_meeting_during_an_import_keeps_running() {
    let mut setup = Setup::new();
    let (stt, hangs) = hanging_stt(1);
    setup.set_stt(stt);
    let id = setup
        .start(&setup.file("a.wav", &speech_in_two_pieces()))
        .await
        .unwrap();
    hangs.notified().await;
    let live = setup
        .ctrl
        .start_live_meeting(None, Some("Teams Call".into()), None)
        .unwrap();

    setup.ctrl.cancel_media_import();
    setup.end().await;
    setup.assert_cleaned_up(&id);
    assert!(matches!(
        setup.ctrl.current_capture_status(),
        CaptureStatus::RecordingMeeting { .. }
    ));
    assert!(setup
        .ctrl
        .live_sessions
        .lock()
        .contains_key(&live.meeting.id));
}

#[tokio::test]
async fn transcription_error_keeps_only_a_meeting_with_lines() {
    let fail = || Err(anyhow::anyhow!("HTTP 500"));
    let mut setup = Setup::with_stt(move |_| fail());
    let id = setup.start(&setup.file("a.wav", &speech(3))).await.unwrap();
    let end = setup.end().await;
    assert_eq!(end.stage, MediaImportStage::Error);
    assert!(end.error.unwrap().contains("HTTP 500"));
    setup.assert_gone(&id);

    let mut setup = Setup::with_stt(move |n| match n {
        0 => Ok(vec![utterance(1_000, LINE)]),
        _ => fail(),
    });
    let id = setup
        .start(&setup.file("a.wav", &speech_in_two_pieces()))
        .await
        .unwrap();
    assert_eq!(setup.end().await.stage, MediaImportStage::Error);
    assert_eq!(setup.meeting(&id).unwrap().transcript.len(), 1);
    setup.assert_cleaned_up(&id);
}

fn type_notes(ctrl: &AppController, id: &str) {
    let mut meeting = ctrl
        .storage
        .get_meeting_detail(id)
        .unwrap()
        .unwrap()
        .meeting;
    meeting.raw_user_notes = "Wichtig".into();
    ctrl.storage.update_meeting(&meeting).unwrap();
}

#[tokio::test]
async fn a_failed_import_keeps_a_meeting_with_notes() {
    let mut setup = Setup::new();
    let ctrl = setup.ctrl.clone();
    setup.set_stt(Arc::new(move |_| {
        type_notes(&ctrl, &ctrl.get_media_import().unwrap().meeting_id);
        Box::pin(async { Err(anyhow::anyhow!("HTTP 500")) })
    }));
    let id = setup.start(&setup.file("a.wav", &speech(3))).await.unwrap();
    assert_eq!(setup.end().await.stage, MediaImportStage::Error);
    assert_eq!(
        setup.meeting(&id).unwrap().meeting.raw_user_notes,
        "Wichtig"
    );
    setup.assert_cleaned_up(&id);
}

#[tokio::test]
async fn cancelling_or_trashing_an_import_keeps_the_notes() {
    for trash in [false, true] {
        let mut setup = Setup::new();
        let (stt, hangs) = hanging_stt(0);
        setup.set_stt(stt);
        let id = setup.start(&setup.file("a.wav", &speech(3))).await.unwrap();
        hangs.notified().await;
        type_notes(&setup.ctrl, &id);

        if trash {
            let item = setup.ctrl.delete_meeting(&id).unwrap();
            assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
            assert!(setup.meeting(&id).is_none());
            let item = item.expect("the notes are in the trash");
            assert!(setup.ctrl.storage.restore_trash_item(&item.id).unwrap());
        } else {
            assert!(setup.ctrl.cancel_media_import());
            assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
        }
        assert_eq!(
            setup.meeting(&id).unwrap().meeting.raw_user_notes,
            "Wichtig",
            "trash: {trash}"
        );
        setup.assert_cleaned_up(&id);
    }
}

#[tokio::test]
async fn panic_during_an_import_frees_the_slot() {
    let mut setup = Setup::with_stt(|_| panic!("expected in this test"));
    let id = setup.start(&setup.file("a.wav", &speech(3))).await.unwrap();
    assert_eq!(setup.end().await.stage, MediaImportStage::Error);
    setup.assert_gone(&id);
}

#[tokio::test]
async fn file_without_speech_ends_with_an_error_and_no_meeting() {
    for samples in [vec![], vec![0.0; 70 * RATE as usize], speech(3)] {
        // Real speech recognition returns nothing for noise that is not speech.
        let mut setup = Setup::with_stt(|_| Ok(vec![]));
        let id = setup
            .start(&setup.file("still.wav", &samples))
            .await
            .unwrap();
        let end = setup.end().await;
        assert_eq!(end.stage, MediaImportStage::Error);
        assert_eq!(
            end.error.as_deref(),
            Some("Keine Sprache in der Datei erkannt.")
        );
        setup.assert_gone(&id);
    }
}

#[tokio::test]
async fn failed_summary_is_not_a_failed_import() {
    let mut setup = Setup::with_stt(|_| Ok(vec![utterance(0, LINE)]));
    setup.ctrl.import_fakes.lock().summary_fails = true;
    let id = setup.start(&setup.file("a.wav", &speech(3))).await.unwrap();

    let end = setup.end().await;
    assert_eq!((end.stage, end.error), (MediaImportStage::Done, None));
    let detail = setup.meeting(&id).unwrap();
    assert_eq!(detail.transcript.len(), 1);
    assert!(detail.meeting.enhanced_markdown.is_empty());
}

#[tokio::test]
async fn rpcs_use_the_agreed_field_names() {
    let setup = Setup::new();
    let (stt, hangs) = hanging_stt(0);
    setup.set_stt(stt);
    let path = setup.file("a.wav", &speech(3));
    let none = serde_json::json!({});
    let state = setup
        .ctrl
        .dispatch_rpc("get_media_import", none.clone())
        .await
        .unwrap();
    assert!(state.is_null());

    let started = setup
        .ctrl
        .dispatch_rpc("start_media_import", serde_json::json!({ "path": path }))
        .await
        .unwrap();
    hangs.notified().await;
    let state = setup
        .ctrl
        .dispatch_rpc("get_media_import", none.clone())
        .await
        .unwrap();
    assert_eq!(
        state,
        serde_json::json!({
            "meeting_id": started["meeting_id"],
            "file_name": "a.wav",
            "stage": "transcribing",
            "progress_pct": 5,
            "error": null
        })
    );
    let cancelled = setup
        .ctrl
        .dispatch_rpc("cancel_media_import", none)
        .await
        .unwrap();
    assert_eq!(cancelled, serde_json::json!({ "cancelled": true }));
}

/// Runs an import into the speaker separation, calls `stop`, lets the separation go on and
/// returns once it is through.
async fn stop_during_diarization(
    setup: &mut Setup,
    stop: impl FnOnce(&AppController, &str),
) -> String {
    let (reached_tx, reached) = std::sync::mpsc::channel();
    let (go, go_rx) = std::sync::mpsc::channel::<()>();
    let (through_tx, through) = std::sync::mpsc::channel();
    let pipes = Mutex::new((reached_tx, go_rx, through_tx));
    setup.ctrl.import_fakes.lock().diarization = Some(Arc::new(move |separate| {
        let (reached, go, through) = &*pipes.lock();
        reached.send(()).unwrap();
        go.recv().unwrap();
        separate();
        through.send(()).unwrap();
    }));
    let id = setup
        .start(&setup.file("a.wav", &speech(30)))
        .await
        .unwrap();
    let reached = tokio::task::spawn_blocking(move || reached.recv().unwrap());
    reached.await.unwrap();
    stop(&setup.ctrl, &id);
    assert_eq!(setup.end().await.stage, MediaImportStage::Cancelled);
    go.send(()).unwrap();
    tokio::task::spawn_blocking(move || through.recv().unwrap())
        .await
        .unwrap();
    id
}

fn two_lines(_: usize) -> Result<Vec<TranscribedUtterance>> {
    Ok(vec![utterance(1_000, LINE), utterance(20_000, LINE)])
}

#[tokio::test]
async fn cancelled_import_is_not_relabelled_afterwards() {
    let mut setup = Setup::with_stt(two_lines);
    let before = Arc::new(Mutex::new(None));
    let kept = before.clone();
    let id = stop_during_diarization(&mut setup, |ctrl, id| {
        *kept.lock() = ctrl.storage.get_meeting_detail(id).unwrap();
        assert!(ctrl.cancel_media_import());
    })
    .await;
    let json = |d: Option<MeetingDetail>| serde_json::to_value(d.unwrap()).unwrap();
    let before = json(before.lock().take());
    assert_eq!(json(setup.meeting(&id)), before);
    setup.assert_cleaned_up(&id);
}

#[tokio::test]
async fn meeting_trashed_during_diarization_stays_gone() {
    let mut setup = Setup::with_stt(two_lines);
    let id = stop_during_diarization(&mut setup, |ctrl, id| {
        assert!(ctrl.delete_meeting(id).unwrap().is_some());
    })
    .await;
    assert!(setup.meeting(&id).is_none());
    assert!(setup.transcript_hits().is_empty());
    let item = setup.ctrl.storage.list_trash().unwrap().pop().unwrap();
    assert!(setup.ctrl.storage.restore_trash_item(&item.id).unwrap());
    assert_eq!(setup.meeting(&id).unwrap().transcript.len(), 2);
}

#[tokio::test]
async fn unreadable_piece_or_missing_engine_is_an_error_only_for_files() {
    let setup = Setup::new();
    let broken = setup.dir.join("chunk.wav");
    std::fs::write(&broken, "text").unwrap();
    let id = "mtg_arch_sync";
    let run = |timing| {
        let wav = Some(broken.display().to_string());
        setup
            .ctrl
            .process_recorded_audio_pair(id, None, wav, timing)
    };
    assert_eq!(run(AudioTiming::Live).await.unwrap(), 0);
    assert!(run(AudioTiming::File { base_ms: 0 }).await.is_err());

    let settings = setup.ctrl.storage.get_ai_settings().unwrap();
    let missing = setup.dir.join("missing.wav");
    let transcribe = |timing| {
        setup
            .ctrl
            .transcribe_system_wav(&missing, "", "de", &settings, timing)
    };
    assert!(transcribe(AudioTiming::Live).await.unwrap().is_empty());
    assert!(transcribe(AudioTiming::File { base_ms: 0 }).await.is_err());
}

#[tokio::test]
async fn backup_is_not_restored_during_an_import_or_recording() {
    let mut setup = Setup::new();
    let (stt, hangs) = hanging_stt(0);
    setup.set_stt(stt);
    setup.ctrl.ensure_restore_allowed().unwrap();
    setup.start(&setup.file("a.wav", &speech(3))).await.unwrap();
    hangs.notified().await;
    let err = setup.ctrl.ensure_restore_allowed().unwrap_err();
    assert!(err.to_string().contains("Import"), "{err}");
    setup.ctrl.cancel_media_import();
    setup.end().await;
    setup.ctrl.ensure_restore_allowed().unwrap();

    setup.ctrl.start_live_meeting(None, None, None).unwrap();
    let err = setup.ctrl.ensure_restore_allowed().unwrap_err();
    assert!(err.to_string().contains("Aufnahme"), "{err}");
}

/// Quitting stops everything at once; only the database and the import folder remain.
#[tokio::test]
async fn quitting_during_an_import_leaves_no_empty_meeting() {
    for (answered, notes, kept) in [(0, "", false), (1, "", true), (0, "Wichtig", true)] {
        let setup = Setup::new();
        let (stt, hangs) = hanging_stt(answered);
        setup.set_stt(stt);
        let path = setup.file("a.wav", &speech_in_two_pieces());
        let id = setup.start(&path).await.unwrap();
        hangs.notified().await;
        let mut meeting = setup.meeting(&id).unwrap().meeting;
        meeting.raw_user_notes = notes.into();
        setup.ctrl.storage.update_meeting(&meeting).unwrap();

        let restarted = AppController::open_at(setup.dir.join("backtext.db")).unwrap();
        restarted.clean_up_interrupted_import();
        let found = restarted.storage.get_meeting_detail(&id).unwrap();
        assert_eq!(found.is_some(), kept, "{answered} {notes}");
        assert!(!setup.dir.join("media-import").exists());
        assert!(restarted.storage.list_trash().unwrap().is_empty());
    }
}
