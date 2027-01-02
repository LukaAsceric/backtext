use super::*;
use backtext_ai::TranscribedUtterance;
use backtext_platform::{
    ActiveWindowObservation, AudioEnvironmentSignal, CalendarMeetingEvent, DictationCaptureResult,
    DictationCaptureSession, DictationTargetContext, DualAudioCaptureChunk, DualAudioStreamSession,
    FocusedFieldSnapshot, SafeClipboardObservation, SelectionSnapshot, WindowScreenshotOcr,
};
use std::collections::VecDeque;
use std::time::Duration;

pub(super) const PID: i32 = 424_242;

pub(super) struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) type Hook = Box<dyn FnOnce(&mut Script) + Send>;

#[derive(Default)]
pub(super) struct Script {
    pub(super) spoken: String,
    pub(super) context: Option<DictationTargetContext>,
    /// Successive field reads; the last one repeats.
    fields: VecDeque<FocusedFieldSnapshot>,
    pub(super) field_reads: usize,
    /// Successive selection reads; the last one repeats.
    pub(super) selections: VecDeque<Option<SelectionSnapshot>>,
    pub(super) selection_reads: usize,
    /// Runs inside the second selection read, the one right before the paste.
    pub(super) during_recheck: Option<Hook>,
    pub(super) selection_check_crashes: bool,
    /// Process id of the frontmost app; `restore_app_focus` changes it.
    pub(super) frontmost: Option<i32>,
    pub(super) focus_changes: Vec<i32>,
    pub(super) screenshots: usize,
    pub(super) pasted: Vec<String>,
}

struct ScriptedSensors {
    inner: Arc<dyn PlatformSensors>,
    script: Arc<Mutex<Script>>,
}

#[async_trait::async_trait]
impl PlatformSensors for ScriptedSensors {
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
    async fn capture_window_screenshot_ocr(&self, image: bool) -> Result<WindowScreenshotOcr> {
        self.script.lock().screenshots += 1;
        self.inner.capture_window_screenshot_ocr(image).await
    }
    async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
        self.inner.observe_audio_environment().await
    }
    async fn record_dual_audio_chunk(&self, dir: &str, secs: u64) -> Result<DualAudioCaptureChunk> {
        self.inner.record_dual_audio_chunk(dir, secs).await
    }
    async fn start_dual_audio_stream(
        &self,
        dir: &str,
        secs: u64,
    ) -> Result<DualAudioStreamSession> {
        self.inner.start_dual_audio_stream(dir, secs).await
    }
    async fn start_dictation_capture(&self, _out: &str) -> Result<DictationCaptureSession> {
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let spoken = self.script.lock().spoken.clone();
        tokio::spawn(async move {
            let _ = stop_rx.await;
            let _ = done_tx.send(DictationCaptureResult {
                wav_path: None,
                duration_ms: 400,
                simulated_text: Some(spoken),
                error: None,
            });
        });
        Ok(DictationCaptureSession::new(stop_tx, done_rx)
            .with_target_app(Some("Google Chrome".into()))
            .with_target_pid(Some(PID)))
    }
    async fn observe_dictation_context(
        &self,
        _pid: Option<i32>,
    ) -> Result<Option<DictationTargetContext>> {
        Ok(self.script.lock().context.clone())
    }
    async fn read_focused_field_text(&self, _pid: i32) -> Result<Option<FocusedFieldSnapshot>> {
        let mut script = self.script.lock();
        script.field_reads += 1;
        if script.fields.len() > 1 {
            Ok(script.fields.pop_front())
        } else {
            Ok(script.fields.front().cloned())
        }
    }
    async fn read_selection(&self, pid: i32) -> Result<Option<SelectionSnapshot>> {
        let mut script = self.script.lock();
        script.selection_reads += 1;
        assert!(!script.selection_check_crashes, "scripted crash");
        // Like the sensor: only the frontmost app is read.
        if script.frontmost != Some(pid) {
            return Ok(None);
        }
        if script.selection_reads == 2 {
            if let Some(hook) = script.during_recheck.take() {
                hook(&mut script);
            }
        }
        if script.selections.len() > 1 {
            Ok(script.selections.pop_front().flatten())
        } else {
            Ok(script.selections.front().cloned().flatten())
        }
    }
    async fn frontmost_app_pid(&self) -> Option<i32> {
        self.script.lock().frontmost
    }
    async fn restore_app_focus(&self, pid: i32) -> Result<bool> {
        let mut script = self.script.lock();
        let changed = script.frontmost.replace(pid) != Some(pid);
        if changed {
            script.focus_changes.push(pid);
        }
        Ok(changed)
    }
    async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
        self.script.lock().pasted.push(text.to_string());
        Ok(true)
    }
    async fn record_mic_wav(&self, out: &str, secs: u64) -> Result<bool> {
        self.inner.record_mic_wav(out, secs).await
    }
    async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
        self.inner.upcoming_calendar_events().await
    }
    async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
        self.inner.read_safe_clipboard().await
    }
    async fn run_vision_ocr_on_image_path(&self, path: &str) -> Result<String> {
        self.inner.run_vision_ocr_on_image_path(path).await
    }
    async fn send_native_notification(&self, title: &str, body: &str) -> Result<()> {
        self.inner.send_native_notification(title, body).await
    }
}

pub(super) fn setup(name: &str, spoken: &str) -> (TempDir, AppController, Arc<Mutex<Script>>) {
    let dir = TempDir(std::env::temp_dir().join(format!("{name}_{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let mut ctrl = AppController::open_at(dir.0.join("backtext.db")).unwrap();
    let script = Arc::new(Mutex::new(Script {
        spoken: spoken.into(),
        frontmost: Some(PID),
        ..Default::default()
    }));
    ctrl.sensors = Arc::new(ScriptedSensors {
        inner: ctrl.sensors.clone(),
        script: script.clone(),
    });
    for entry in ctrl.storage.list_vocabulary().unwrap() {
        ctrl.storage.delete_vocabulary(&entry.id).unwrap();
    }
    let mut settings = ctrl.storage.get_ai_settings().unwrap();
    settings.voice_typing_polish_mode = "off".into();
    settings.voice_typing_ai_polish = false;
    settings.voice_typing_hud_detail = "minimal".into();
    ctrl.storage.save_ai_settings(&settings).unwrap();
    (dir, ctrl, script)
}

pub(super) fn edit_settings(ctrl: &AppController, edit: impl FnOnce(&mut AiProviderSettings)) {
    let mut settings = ctrl.storage.get_ai_settings().unwrap();
    edit(&mut settings);
    ctrl.storage.save_ai_settings(&settings).unwrap();
}

fn field(text: &str) -> FocusedFieldSnapshot {
    FocusedFieldSnapshot {
        ok: true,
        pid: PID,
        app_bundle_id: "com.apple.Notes".into(),
        app_name: "Notes".into(),
        window_title: "Notiz".into(),
        field_role: "AXTextArea".into(),
        text: text.into(),
        ..Default::default()
    }
}

fn term(ctrl: &AppController, name: &str) -> Option<VocabularyEntry> {
    ctrl.storage.find_vocabulary_by_term_ci(name).unwrap()
}

async fn dictate(ctrl: &AppController) -> DictationEntry {
    ctrl.start_dictation("system").await.unwrap();
    ctrl.stop_dictation().await.unwrap()
}

/// Waits until the post-paste watcher ended on its own.
async fn watcher_done(ctrl: &AppController) {
    let handle = ctrl.active_auto_learn_handle.lock().take();
    if let Some(handle) = handle {
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("watcher must end")
            .unwrap();
    }
}

fn auto_added_events(
    rx: &mut tokio::sync::broadcast::Receiver<BacktextEvent>,
) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let BacktextEvent::DictationWordAutoAdded {
            entry_id,
            term,
            added_misspelling_only,
            ..
        } = ev
        {
            out.push((entry_id, term, added_misspelling_only));
        }
    }
    out
}

#[tokio::test]
async fn dictation_smart_context_applies_app_style_and_replacements_and_records_usage() {
    let (_dir, ctrl, script) = setup(
        "bt_smart_ctx",
        "Hallo du. Kubernetis Infos an my email bitte.",
    );
    // The default shield blocks messengers; allow the window so its text may be used.
    for rule in ctrl.storage.list_privacy_rules().unwrap() {
        ctrl.storage.delete_privacy_rule(&rule.id).unwrap();
    }
    ctrl.dispatch_rpc(
        "upsert_vocabulary",
        serde_json::json!({ "term": "Kubernetes", "misspellings": ["Kubernetis"] }),
    )
    .await
    .unwrap();
    edit_settings(&ctrl, |s| {
        s.voice_typing_app_styles.personal_chat = DictationStyle::VeryCasual;
        s.voice_typing_replacements = vec![DictationReplacement {
            id: "r1".into(),
            trigger: "my email".into(),
            replacement: "luka@example.com".into(),
        }];
    });
    script.lock().context = Some(DictationTargetContext {
        pid: PID,
        app_bundle_id: "com.google.Chrome".into(),
        app_name: "Google Chrome".into(),
        browser_url: Some("https://web.whatsapp.com/".into()),
        ..Default::default()
    });

    let entry = dictate(&ctrl).await;

    assert_eq!(
        script.lock().pasted,
        vec!["hallo du Kubernetes infos an luka@example.com bitte"]
    );
    assert!(entry.pasted);
    assert_eq!(term(&ctrl, "Kubernetes").unwrap().use_count, 1);
    let info = entry.context.unwrap();
    assert_eq!(info.status, DictationContextStatus::Applied);
    assert_eq!(info.app_category, DictationAppCategory::PersonalChat);
    assert_eq!(info.style, DictationStyle::VeryCasual);
    assert_eq!(info.site.as_deref(), Some("web.whatsapp.com"));
}

#[tokio::test]
async fn dictation_secure_field_fails_closed_no_history_no_replacements_no_auto_add() {
    for smart_context in [true, false] {
        let (_dir, ctrl, script) = setup("bt_secure", "geheim my email");
        edit_settings(&ctrl, |s| {
            s.voice_typing_smart_context = smart_context;
            s.voice_typing_replacements = vec![DictationReplacement {
                id: "r1".into(),
                trigger: "my email".into(),
                replacement: "luka@example.com".into(),
            }];
        });
        let history_before = ctrl.storage.list_dictation_history(50).unwrap().len();
        script.lock().context = Some(DictationTargetContext {
            pid: PID,
            is_secure_field: true,
            field_role: "AXSecureTextField".into(),
            ..Default::default()
        });
        script.lock().fields.push_back(field("geheim my email"));
        let mut rx = ctrl.events.subscribe();

        let entry = dictate(&ctrl).await;

        assert_eq!(script.lock().pasted, vec!["geheim my email"]);
        assert!(entry.raw_text.is_empty() && entry.cleaned_text.is_empty());
        assert_eq!(
            ctrl.storage.list_dictation_history(50).unwrap().len(),
            history_before
        );
        assert!(ctrl.active_auto_learn_handle.lock().is_none());
        assert_eq!(script.lock().field_reads, 0);
        while let Ok(ev) = rx.try_recv() {
            let json = serde_json::to_string(&ev).unwrap();
            assert!(!json.contains("geheim"), "secret leaked into event: {json}");
        }
    }
}

#[tokio::test]
async fn blocked_window_keeps_app_category_but_drops_all_text() {
    let (_dir, ctrl, script) = setup("bt_blocked", "Hallo");
    script.lock().context = Some(DictationTargetContext {
        pid: PID,
        app_bundle_id: "com.google.Chrome".into(),
        app_name: "Google Chrome".into(),
        window_title: "Geheimer Titel".into(),
        browser_url: Some("https://mail.google.com/".into()),
        is_private_browsing: true,
        text_before_cursor: "Privater Text".into(),
        surrounding_snippet: "Privater Text".into(),
        ..Default::default()
    });
    let ctx = ctrl
        .collect_dictation_smart_context(Some(PID), true)
        .await
        .unwrap();
    assert!(ctx.privacy_text_blocked && ctx.browser_url.is_none());
    assert!(ctx.window_title.is_empty() && ctx.text_before_cursor.is_empty());
    assert!(ctx.surrounding_snippet.is_empty());
    // Web category would require the URL, which must not be used in private windows.
    assert_eq!(ctx.app_category, DictationAppCategory::Other);

    // A probe that landed in another app is not the paste target.
    assert!(ctrl
        .collect_dictation_smart_context(Some(PID + 1), true)
        .await
        .is_none());
}

#[tokio::test]
async fn dictation_auto_add_words_learns_after_two_stable_ticks_and_undo_is_lossless_and_suppressed(
) {
    let (_dir, ctrl, script) = setup("bt_auto_add", "Hi Shavon");
    let correction = || {
        VecDeque::from([
            field("Msg: Hi Shavon"),
            field("Msg: Hi Siobh"),
            field("Msg: Hi Siobhan"),
            field("Msg: Hi Siobhan"),
        ])
    };
    script.lock().fields = correction();
    let mut rx = ctrl.events.subscribe();

    // 1. New word, learned only once stable
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    let learned = term(&ctrl, "Siobhan").expect("stable correction is learned");
    assert_eq!(learned.source, "auto_dictation");
    assert_eq!(learned.misspellings, vec!["Shavon"]);
    assert!(term(&ctrl, "Siobh").is_none());
    let events = auto_added_events(&mut rx);
    assert_eq!(events, vec![(learned.id.clone(), "Siobhan".into(), None)]);

    // 2. Undo removes it and suppresses re-learning in this session
    ctrl.dispatch_rpc(
        "undo_auto_added_vocabulary",
        serde_json::json!({ "entryId": learned.id, "term": "Siobhan" }),
    )
    .await
    .unwrap();
    assert!(term(&ctrl, "Siobhan").is_none());
    script.lock().fields = correction();
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    assert!(term(&ctrl, "Siobhan").is_none());

    // 3. Existing manual entry: only the new misspelling is attached and undone
    ctrl.dispatch_rpc(
        "upsert_vocabulary",
        serde_json::json!({ "term": "Kubernetes", "misspellings": ["Kubernetties"] }),
    )
    .await
    .unwrap();
    {
        let mut s = script.lock();
        s.spoken = "Kubernetis".into();
        s.fields = VecDeque::from([field("Kubernetis"), field("Kubernetes")]);
    }
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    let merged = term(&ctrl, "Kubernetes").unwrap();
    assert_eq!(merged.source, "manual");
    assert_eq!(merged.misspellings, vec!["Kubernetties", "Kubernetis"]);
    let events = auto_added_events(&mut rx);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].2.as_deref(), Some("Kubernetis"));

    ctrl.undo_auto_added_vocabulary(&merged.id, Some("Kubernetes"), Some("Kubernetis"))
        .unwrap();
    let kept = term(&ctrl, "Kubernetes").expect("manual entry survives undo");
    assert_eq!(kept.misspellings, vec!["Kubernetties"]);
}

fn auto_learn_status(ctrl: &AppController) -> Option<DictationAutoLearnStatus> {
    ctrl.storage.list_dictation_history(1).unwrap()[0]
        .context
        .as_ref()
        .and_then(|c| c.auto_learn)
}

#[tokio::test]
async fn auto_add_survives_app_switch_editor_whitespace_sending_and_learns_twice() {
    let away = || FocusedFieldSnapshot {
        ok: false,
        focus_changed: true,
        ..field("")
    };

    // Slow field, editor-specific whitespace, a short look at another app, two corrections.
    let (_dir, ctrl, script) = setup("bt_auto_robust", "Hi Shavon wir nutzen Kubernetis");
    script.lock().fields = VecDeque::from([
        away(),
        field(""),
        field("Hi\u{a0}Shavon wir nutzen\n\nKubernetis"),
        away(),
        field("Hi\u{a0}Siobhan wir nutzen\n\nKubernetis"),
        field("Hi\u{a0}Siobhan wir nutzen\n\nKubernetis"),
        field("Hi\u{a0}Siobhan wir nutzen\n\nKubernetes"),
    ]);
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    assert!(term(&ctrl, "Siobhan").is_some());
    assert!(term(&ctrl, "Kubernetes").is_some());
    assert_eq!(
        auto_learn_status(&ctrl),
        Some(DictationAutoLearnStatus::Learned)
    );

    // Corrected and sent right away: the chat field is empty at the next look.
    let (_dir, ctrl, script) = setup("bt_auto_sent", "Hi Shavon");
    script.lock().fields = VecDeque::from([field("Hi Shavon"), field("Hi Siobhan"), field("")]);
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    assert!(term(&ctrl, "Siobhan").is_some());

    // The toast gets the position of the text cursor at the moment of learning.
    let (_dir, ctrl, script) = setup("bt_auto_anchor", "Hi Shavon");
    let anchor = ScreenRect {
        x: 300.0,
        y: 200.0,
        width: 1.0,
        height: 18.0,
    };
    script.lock().fields = VecDeque::from([
        field("Hi Shavon"),
        FocusedFieldSnapshot {
            anchor: Some(anchor),
            ..field("Hi Siobhan")
        },
    ]);
    let mut rx = ctrl.events.subscribe();
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    let mut seen = None;
    while let Ok(ev) = rx.try_recv() {
        if let BacktextEvent::DictationWordAutoAdded { anchor, .. } = ev {
            seen = anchor;
        }
    }
    assert_eq!(seen, Some(anchor));

    // A field that can never be read is reported instead of failing silently.
    let (_dir, ctrl, script) = setup("bt_auto_unreadable", "Hi Shavon");
    script.lock().fields = VecDeque::from([away()]);
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    assert_eq!(
        auto_learn_status(&ctrl),
        Some(DictationAutoLearnStatus::FieldUnreadable)
    );
}

#[tokio::test]
async fn dictation_auto_add_words_respects_privacy_shield_even_when_smart_context_is_off() {
    let (_dir, ctrl, script) = setup("bt_auto_priv", "Hi Shavon");
    edit_settings(&ctrl, |s| s.voice_typing_smart_context = false);
    let private = |text: &str| FocusedFieldSnapshot {
        is_private_browsing: true,
        ..field(text)
    };
    script.lock().fields = VecDeque::from([private("Hi Shavon"), private("Hi Siobhan")]);
    dictate(&ctrl).await;
    watcher_done(&ctrl).await;
    assert!(term(&ctrl, "Siobhan").is_none());
    assert_eq!(script.lock().field_reads, 1);
}

#[tokio::test]
async fn new_dictation_and_disabled_setting_stop_auto_add() {
    let (_dir, ctrl, script) = setup("bt_auto_abort", "Hi Shavon");
    script.lock().fields = VecDeque::from([field("Hi Shavon"), field("Hi Siobhan")]);
    dictate(&ctrl).await;
    assert!(ctrl.active_auto_learn_handle.lock().is_some());
    ctrl.start_dictation("system").await.unwrap();
    assert!(ctrl.active_auto_learn_handle.lock().is_none());
    ctrl.cancel_dictation().await.unwrap();

    edit_settings(&ctrl, |s| s.voice_typing_auto_add_words = false);
    dictate(&ctrl).await;
    assert!(ctrl.active_auto_learn_handle.lock().is_none());
    assert!(term(&ctrl, "Siobhan").is_none());
}

#[tokio::test]
async fn meeting_transcription_applies_vocabulary_misspellings_and_tracks_usage() {
    let (_dir, ctrl, _script) = setup("bt_meeting_vocab", "");
    ctrl.dispatch_rpc(
        "upsert_vocabulary",
        serde_json::json!({ "term": "Tekto", "misspellings": ["tech toe"] }),
    )
    .await
    .unwrap();
    let vocab = ctrl.storage.list_vocabulary().unwrap();
    let utt = |text: &str| TranscribedUtterance {
        start_ms: 0,
        end_ms: 900,
        text: text.into(),
        speaker_hint: None,
        confidence: 0.9,
    };
    let mut utterances = vec![utt("Wir nutzen tech toe."), utt("Alles klar.")];
    ctrl.correct_transcribed_misspellings(&mut utterances, &vocab);
    assert_eq!(utterances[0].text, "Wir nutzen Tekto.");
    assert_eq!(utterances[1].text, "Alles klar.");
    assert_eq!(term(&ctrl, "Tekto").unwrap().use_count, 1);
}

#[tokio::test]
async fn upsert_vocabulary_rpc_validates_and_edits_by_id_without_losing_fields() {
    let (_dir, ctrl, _script) = setup("bt_vocab_rpc", "");
    for bad in ["x", "a b c d e f g"] {
        assert!(ctrl
            .dispatch_rpc("upsert_vocabulary", serde_json::json!({ "term": bad }))
            .await
            .is_err());
    }
    ctrl.dispatch_rpc(
        "upsert_vocabulary",
        serde_json::json!({
            "term": "Tekto", "phoneticHint": "Teck-to", "category": "Produkt",
            "misspellings": ["tech toe"]
        }),
    )
    .await
    .unwrap();
    let id = term(&ctrl, "Tekto").unwrap().id;
    ctrl.dispatch_rpc(
        "upsert_vocabulary",
        serde_json::json!({ "id": id, "term": "Tekto AI" }),
    )
    .await
    .unwrap();
    let edited = term(&ctrl, "Tekto AI").unwrap();
    assert_eq!(edited.id, id);
    assert_eq!(edited.phonetic_hint.as_deref(), Some("Teck-to"));
    assert_eq!(edited.category, "Produkt");
    assert_eq!(edited.misspellings, vec!["tech toe"]);
}
