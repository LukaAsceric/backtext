use super::dictation_learning_tests::{edit_settings, setup, Script, TempDir, PID};
use super::*;
use axum::{extract::State, routing::post, Json, Router};
use backtext_platform::{DictationTargetContext, SelectionSnapshot};

const SELECTED: &str = " Grüße 👋🏽 aus Köln\n";
/// Worded like a task, so a wrongly running task extraction would find one.
const INSTRUCTION: &str = "Ich schicke dir das Angebot bis Freitag.";

type Requests = Arc<Mutex<Vec<String>>>;

/// Local OpenAI-compatible server that records every request and always gives `answer`.
/// `None` lets it fail instead.
async fn use_model(ctrl: &AppController, answer: Option<&str>) -> Requests {
    type Shared = (Requests, Option<String>);
    async fn reply(
        State((requests, answer)): State<Shared>,
        Json(body): Json<Value>,
    ) -> std::result::Result<Json<Value>, axum::http::StatusCode> {
        for message in body["messages"].as_array().unwrap() {
            requests
                .lock()
                .push(message["content"].as_str().unwrap().to_string());
        }
        answer
            .map(|a| Json(serde_json::json!({ "choices": [{ "message": { "content": a } }] })))
            .ok_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR)
    }
    let requests = Requests::default();
    let app = Router::new()
        .route("/v1/chat/completions", post(reply))
        .with_state((requests.clone(), answer.map(str::to_string)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    edit_settings(ctrl, |s| {
        s.custom_llm_endpoints = vec![CustomLlmEndpoint {
            id: "test".into(),
            name: "Test".into(),
            base_url,
            api_format: "openai_chat_completions".into(),
            default_model: "test-model".into(),
            api_key_set: false,
        }];
        s.voice_typing_llm_provider = "custom:test".into();
    });
    requests
}

fn selection(text: &str) -> SelectionSnapshot {
    SelectionSnapshot {
        pid: PID,
        app_bundle_id: "com.apple.Notes".into(),
        app_name: "Notes".into(),
        window_title: "Notiz".into(),
        selected_text: text.into(),
        ..Default::default()
    }
}

struct Run {
    _dir: TempDir,
    ctrl: AppController,
    script: Arc<Mutex<Script>>,
    requests: Requests,
    entry: DictationEntry,
    events: Vec<String>,
    last_status: String,
}

impl Run {
    fn pasted(&self) -> Vec<String> {
        self.script.lock().pasted.clone()
    }
    fn screenshots(&self) -> usize {
        self.script.lock().screenshots
    }
    fn model_saw(&self, text: &str) -> bool {
        self.requests.lock().iter().any(|r| r.contains(text))
    }
    /// Nothing was pasted and the HUD says why.
    fn assert_unchanged(&self, reason: &str) {
        assert!(self.pasted().is_empty(), "{reason}: {:?}", self.pasted());
        assert_eq!(self.last_status, format!("{reason} · nichts geändert"));
        assert!(!self.entry.pasted);
        assert_eq!(self.screenshots(), 0, "{reason}");
    }
}

/// One dictation with the context shortcut unless `prepare` returns `false`.
async fn run(
    selections: Vec<Option<SelectionSnapshot>>,
    answer: Option<&str>,
    prepare: impl FnOnce(&AppController, &mut Script) -> bool,
) -> Run {
    let (dir, ctrl, script) = setup("bt_voice_edit", INSTRUCTION);
    let requests = use_model(&ctrl, answer).await;
    script.lock().selections = selections.into();
    let with_context = prepare(&ctrl, &mut script.lock());
    let mut rx = ctrl.events.subscribe();
    ctrl.start_dictation_with_options("system", with_context)
        .await
        .unwrap();
    let entry = ctrl.stop_dictation().await.unwrap();

    let (mut events, mut last_status) = (Vec::new(), String::new());
    while let Ok(ev) = rx.try_recv() {
        events.push(serde_json::to_string(&ev).unwrap());
        if let BacktextEvent::VoiceTypingStateChanged { status, .. } = ev {
            last_status = status;
        }
    }
    Run {
        _dir: dir,
        ctrl,
        script,
        requests,
        entry,
        events,
        last_status,
    }
}

#[tokio::test]
async fn edits_the_selection_and_keeps_its_text_out_of_history_and_events() {
    let run = run(
        vec![Some(selection(SELECTED))],
        Some("Liebe Grüße vom Rhein"),
        |_, _| true,
    )
    .await;

    assert_eq!(run.pasted(), vec![" Liebe Grüße vom Rhein\n"]);
    assert_eq!(run.last_status, "Auswahl geändert");
    assert_eq!(run.screenshots(), 0);
    // The model got the selection byte for byte, next to the instruction.
    assert!(run.model_saw(&format!(">\n{SELECTED}\n</auswahl-")));
    assert!(run.model_saw(INSTRUCTION));

    let stored = &run.ctrl.storage.list_dictation_history(1).unwrap()[0];
    assert_eq!(stored.id, run.entry.id);
    assert_eq!(stored.raw_text, INSTRUCTION);
    assert_eq!(stored.cleaned_text, INSTRUCTION);
    assert!(stored.pasted && stored.context.as_ref().unwrap().edited_selection);
    let stored_json = serde_json::to_string(stored).unwrap();
    for json in run.events.iter().chain([&stored_json]) {
        assert!(!json.contains("Köln") && !json.contains("Rhein"), "{json}");
    }
    assert!(run.events.iter().any(|e| e.contains("Bearbeite Auswahl…")));
    assert!(run.ctrl.active_auto_learn_handle.lock().is_none());
}

#[tokio::test]
async fn edit_creates_no_task_while_the_same_words_as_dictation_do() {
    // Without an answer the plain dictation keeps the spoken words.
    for (selected, answer, creates_task) in [("", None, true), (SELECTED, Some("neu"), false)] {
        let run = run(vec![Some(selection(selected))], answer, |ctrl, _| {
            edit_settings(ctrl, |s| {
                s.context_tasks_enabled = true;
                s.context_tasks_mode = "offline_only".into();
            });
            true
        })
        .await;
        let mut found = false;
        for _ in 0..30 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            found = run
                .ctrl
                .storage
                .list_context_tasks(None, 100)
                .unwrap()
                .iter()
                .any(|t| t.task.contains("Angebot"));
            if found {
                break;
            }
        }
        assert_eq!(found, creates_task, "selection {selected:?}");
    }
}

#[tokio::test]
async fn without_an_editable_selection_the_dictation_works_as_before() {
    type Prepare = fn(&AppController, &mut Script) -> bool;
    let off: Prepare = |ctrl, _| {
        edit_settings(ctrl, |s| s.voice_typing_edit_selection = false);
        true
    };
    // (name, selection, preparation, screenshots)
    let cases: [(&str, Option<SelectionSnapshot>, Prepare, usize); 5] = [
        ("unavailable", None, |_, _| true, 1),
        ("none", Some(selection("")), |_, _| true, 1),
        ("whitespace", Some(selection(" \n\t")), |_, _| true, 1),
        ("setting off", Some(selection(SELECTED)), off, 1),
        ("normal trigger", Some(selection(SELECTED)), |_, _| false, 0),
    ];
    for (name, selected, prepare, screenshots) in cases {
        let run = run(vec![selected], Some("KI-Text"), prepare).await;
        assert_eq!(run.screenshots(), screenshots, "{name}");
        assert_eq!(run.pasted().len(), 1, "{name}");
        assert!(run.last_status.contains("eingefügt"), "{name}");
        assert!(!run.model_saw("<auswahl-"), "{name}");
        assert!(!run.entry.context.as_ref().unwrap().edited_selection);
        if name == "normal trigger" || name == "setting off" {
            assert_eq!(run.script.lock().selection_reads, 0, "{name}");
        }
    }
}

#[tokio::test]
async fn protected_or_unknown_windows_are_never_edited() {
    type Change = fn(&mut SelectionSnapshot);
    let cases: [(&str, Change); 5] = [
        ("secure field", |s| s.is_secure_field = true),
        ("private window", |s| s.is_private_browsing = true),
        ("blocked app", |s| {
            s.app_bundle_id = "com.example.geheim".into()
        }),
        ("browser without address", |s| {
            s.app_bundle_id = "com.google.Chrome".into()
        }),
        ("other app", |s| s.pid = PID + 1),
    ];
    for (name, change) in cases {
        let mut selected = selection(SELECTED);
        change(&mut selected);
        let run = run(vec![Some(selected)], Some("KI-Text"), |ctrl, _| {
            ctrl.storage
                .upsert_privacy_rule(&PrivacyRule {
                    id: "r_test".into(),
                    kind: "app_bundle".into(),
                    pattern: "com.example.geheim".into(),
                    is_enabled: true,
                    description: "Test".into(),
                    is_builtin: false,
                })
                .unwrap();
            true
        })
        .await;
        assert!(!run.model_saw("Köln"), "{name}");
        assert_eq!(run.script.lock().selection_reads, 1, "{name}");
        assert!(!run.entry.context.as_ref().unwrap().edited_selection);
    }
}

#[tokio::test]
async fn secure_field_found_by_the_context_probe_also_prevents_the_edit() {
    let run = run(
        vec![Some(selection(SELECTED))],
        Some("KI-Text"),
        |_, script| {
            script.context = Some(DictationTargetContext {
                pid: PID,
                is_secure_field: true,
                ..Default::default()
            });
            true
        },
    )
    .await;
    assert!(run.requests.lock().is_empty());
    assert_eq!(run.pasted(), vec![INSTRUCTION]);
    assert!(run.entry.raw_text.is_empty());
}

#[tokio::test]
async fn unsafe_selections_stay_untouched_and_never_reach_the_model() {
    let truncated = SelectionSnapshot {
        truncated: true,
        ..selection(SELECTED)
    };
    let secret = selection("password = SuperGeheim123");
    for (selected, reason) in [
        (truncated, "Auswahl zu lang"),
        (secret, "Vertrauliche Daten erkannt"),
    ] {
        let run = run(vec![Some(selected)], Some("KI-Text"), |_, _| true).await;
        run.assert_unchanged(reason);
        assert!(run.requests.lock().is_empty());
        assert_eq!(run.entry.cleaned_text, INSTRUCTION);
        assert!(!run.events.iter().any(|e| e.contains("SuperGeheim123")));
    }
}

#[tokio::test]
async fn without_a_usable_answer_the_instruction_never_replaces_the_selection() {
    for answer in [None, Some(" \n"), Some("```\n```")] {
        let run = run(vec![Some(selection(SELECTED))], answer, |_, _| true).await;
        run.assert_unchanged("Keine KI-Antwort");
        assert!(run.model_saw(SELECTED));
    }
}

#[tokio::test]
async fn changes_during_the_edit_prevent_the_paste() {
    let other = |change: fn(&mut SelectionSnapshot)| {
        let mut s = selection(SELECTED);
        change(&mut s);
        Some(s)
    };
    for (later, reason) in [
        (None, "Auswahl nicht mehr aktiv"),
        (
            other(|s| s.selected_text.clear()),
            "Auswahl nicht mehr aktiv",
        ),
        (
            other(|s| s.selected_text = SELECTED.trim_end().into()),
            "Auswahl nicht mehr aktiv",
        ),
        (
            other(|s| s.is_private_browsing = true),
            "Auswahl nicht mehr aktiv",
        ),
        (other(|s| s.pid = PID + 1), "Andere App aktiv"),
    ] {
        let run = run(
            vec![Some(selection(SELECTED)), later],
            Some("KI-Text"),
            |_, _| true,
        )
        .await;
        run.assert_unchanged(reason);
        assert!(run.model_saw(SELECTED));
    }
}

#[tokio::test]
async fn silence_changes_nothing() {
    let run = run(
        vec![Some(selection(SELECTED))],
        Some("KI-Text"),
        |_, script| {
            script.spoken = "  ".into();
            true
        },
    )
    .await;
    assert!(run.pasted().is_empty() && run.requests.lock().is_empty());
    assert_eq!(run.last_status, "Keine Sprache erkannt");
}
