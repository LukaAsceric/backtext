use super::*;
use chrono::FixedOffset;

struct TempDb(std::path::PathBuf);

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn controller() -> (AppController, TempDb) {
    let dir = std::env::temp_dir().join(format!(
        "backtext_schedules_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let ctrl = AppController::open_at(dir.join("backtext.db")).unwrap();
    (ctrl, TempDb(dir))
}

fn recipe_id(ctrl: &AppController, slug: &str) -> String {
    ctrl.storage
        .list_recipes()
        .unwrap()
        .into_iter()
        .find(|r| r.slug == slug)
        .unwrap()
        .id
}

/// Monday `2027-01-04`, 08:00:10 local time.
fn monday_morning() -> DateTime<FixedOffset> {
    FixedOffset::east_opt(3600)
        .unwrap()
        .with_ymd_and_hms(2027, 1, 4, 8, 0, 10)
        .unwrap()
}

fn store(ctrl: &AppController, id: &str, recipe_id: &str, enabled: bool) {
    let created_at = (monday_morning() - chrono::Duration::days(3)).with_timezone(&Utc);
    ctrl.storage
        .update_recipe_schedules(|list| {
            list.push(RecipeSchedule {
                id: id.into(),
                recipe_id: recipe_id.into(),
                time: "08:00".into(),
                weekdays: vec![1, 2, 3, 4, 5],
                enabled,
                created_at,
                last_run_at: None,
                last_status: None,
                last_error: None,
                last_thread_id: None,
            });
            Ok(())
        })
        .unwrap();
}

fn stored(ctrl: &AppController, id: &str) -> RecipeSchedule {
    ctrl.storage
        .list_recipe_schedules()
        .unwrap()
        .into_iter()
        .find(|s| s.id == id)
        .unwrap()
}

fn notifications(
    rx: &mut tokio::sync::broadcast::Receiver<BacktextEvent>,
) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let BacktextEvent::NativeNotificationRequested {
            title,
            body,
            open_route,
            ..
        } = event
        {
            out.push((title, body, open_route));
        }
    }
    out
}

/// Points the chat at a local OpenAI-compatible server that always gives the same reply.
async fn use_llm(ctrl: &AppController, status: &'static str, body: &'static str) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut raw = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw);
                let complete = text.split_once("\r\n\r\n").is_some_and(|(head, rest)| {
                    let len = head
                        .to_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
                        .unwrap_or(0usize);
                    rest.len() >= len
                });
                if complete || n == 0 {
                    break;
                }
            }
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.llm_provider = "custom:mock".into();
    ai.llm_model = "mock-model".into();
    ai.custom_llm_endpoints = vec![CustomLlmEndpoint {
        id: "mock".into(),
        name: "Mock".into(),
        base_url,
        api_format: "openai_chat_completions".into(),
        default_model: "mock-model".into(),
        api_key_set: false,
    }];
    ctrl.storage.save_ai_settings(&ai).unwrap();
}

async fn use_working_llm(ctrl: &AppController) {
    use_llm(
        ctrl,
        "200 OK",
        "data: {\"choices\":[{\"delta\":{\"content\":\"## Zusagen\\n- **Anna** schickt das Angebot\"}}]}\n\ndata: [DONE]\n\n",
    )
    .await;
}

#[tokio::test]
async fn a_due_schedule_runs_once_and_notifies() {
    let (ctrl, _db) = controller();
    let recipe = recipe_id(&ctrl, "/weekly-commitments");
    store(&ctrl, "s1", &recipe, true);
    use_working_llm(&ctrl).await;
    let mut rx = ctrl.events.subscribe();

    let first = ctrl.check_due_recipe_schedules(monday_morning()).unwrap();
    // Before the run had a chance to do anything, the moment is already used up.
    let claimed = stored(&ctrl, "s1");
    assert_eq!(
        claimed.last_run_at,
        Some(monday_morning().with_timezone(&Utc))
    );
    assert_eq!(claimed.last_status.as_deref(), Some("running"));
    let thread = "schedule:s1:2027-01-04";
    assert_eq!(claimed.last_thread_id.as_deref(), Some(thread));

    let second = ctrl.check_due_recipe_schedules(monday_morning()).unwrap();
    assert_eq!((first.len(), second.len()), (1, 0));
    for handle in first {
        handle.await.unwrap();
    }
    assert!(ctrl
        .check_due_recipe_schedules(monday_morning())
        .unwrap()
        .is_empty());

    let done = stored(&ctrl, "s1");
    assert_eq!(done.last_status.as_deref(), Some("ok"));
    assert_eq!(done.last_error, None);
    let messages = ctrl.storage.list_chat_messages(thread).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content, "/weekly-commitments");
    assert_eq!(
        messages[1].recipe_slug.as_deref(),
        Some("/weekly-commitments")
    );

    let recipe_name = ctrl
        .storage
        .list_recipes()
        .unwrap()
        .into_iter()
        .find(|r| r.id == recipe)
        .unwrap()
        .name_de;
    let sent = notifications(&mut rx);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, recipe_name);
    assert_eq!(sent[0].1, "Zusagen Anna schickt das Angebot");
    assert_eq!(
        sent[0].2.as_deref(),
        Some(format!("chat:{thread}").as_str())
    );
}

/// Runs the due schedule and returns it together with the notification that was sent.
async fn run_due(ctrl: &AppController) -> (RecipeSchedule, String) {
    let mut rx = ctrl.events.subscribe();
    for handle in ctrl.check_due_recipe_schedules(monday_morning()).unwrap() {
        handle.await.unwrap();
    }
    let sent = notifications(&mut rx);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2.as_deref(), Some("chat:schedule:s1:2027-01-04"));
    (stored(ctrl, "s1"), sent[0].1.clone())
}

#[tokio::test]
async fn a_failing_ai_provider_is_an_error_and_keeps_the_thread() {
    let (ctrl, _db) = controller();
    store(&ctrl, "s1", &recipe_id(&ctrl, "/weekly-commitments"), true);
    use_llm(&ctrl, "500 Internal Server Error", "model exploded").await;

    let (failed, body) = run_due(&ctrl).await;

    assert_eq!(failed.last_status.as_deref(), Some("error"));
    let error = failed.last_error.unwrap();
    assert!(error.contains("Mock") && error.contains("500"), "{error}");
    assert!(body.starts_with("Lauf fehlgeschlagen: Mock"), "{body}");
    let messages = ctrl
        .storage
        .list_chat_messages("schedule:s1:2027-01-04")
        .unwrap();
    assert_eq!(messages.len(), 2);
}

#[tokio::test]
async fn a_run_without_any_ai_model_is_an_error() {
    let (ctrl, _db) = controller();
    store(&ctrl, "s1", &recipe_id(&ctrl, "/weekly-commitments"), true);
    let mut ai = ctrl.storage.get_ai_settings().unwrap();
    ai.llm_provider = "hybrid_auto".into();
    ai.ollama_url = "http://127.0.0.1:1".into();
    ctrl.storage.save_ai_settings(&ai).unwrap();

    let (failed, body) = run_due(&ctrl).await;

    assert_eq!(failed.last_status.as_deref(), Some("error"));
    assert_eq!(
        failed.last_error.as_deref(),
        Some("Kein KI-Modell erreichbar. Geplante Rezepte brauchen ein KI-Modell.")
    );
    assert!(body.contains("KI-Modell"), "{body}");
}

#[tokio::test]
async fn a_failed_run_is_stored_and_announced() {
    let (ctrl, _db) = controller();
    store(&ctrl, "s1", "rec_gone", true);
    let mut rx = ctrl.events.subscribe();

    for handle in ctrl.check_due_recipe_schedules(monday_morning()).unwrap() {
        handle.await.unwrap();
    }

    let failed = stored(&ctrl, "s1");
    assert_eq!(failed.last_status.as_deref(), Some("error"));
    assert!(failed.last_error.is_some());
    assert!(failed.last_run_at.is_some());
    let sent = notifications(&mut rx);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.contains("fehlgeschlagen"), "{}", sent[0].1);
    assert_eq!(sent[0].2.as_deref(), Some("chat:schedule:s1:2027-01-04"));
}

#[tokio::test]
async fn a_disabled_schedule_does_not_run_but_can_be_run_by_hand() {
    let (ctrl, _db) = controller();
    let recipe = recipe_id(&ctrl, "/weekly-commitments");
    store(&ctrl, "s1", &recipe, false);
    use_working_llm(&ctrl).await;
    assert!(ctrl
        .check_due_recipe_schedules(monday_morning())
        .unwrap()
        .is_empty());

    let (thread, handle) = ctrl.run_recipe_schedule_now("s1").unwrap();
    assert!(thread.starts_with("schedule:s1:"), "{thread}");
    // The same schedule never runs twice at once.
    assert!(ctrl.run_recipe_schedule_now("s1").is_err());
    handle.await.unwrap();

    let after = stored(&ctrl, "s1");
    assert_eq!(after.last_run_at, None);
    assert_eq!(after.last_status.as_deref(), Some("ok"));
    assert_eq!(after.last_thread_id, Some(thread));
    assert!(ctrl.run_recipe_schedule_now("nope").is_err());
}

#[tokio::test]
async fn a_run_interrupted_by_a_restart_becomes_an_error() {
    let (ctrl, _db) = controller();
    store(&ctrl, "s1", "r", true);
    ctrl.storage
        .update_recipe_schedules(|list| {
            list[0].last_status = Some("running".into());
            Ok(())
        })
        .unwrap();

    ctrl.recover_interrupted_recipe_schedules().unwrap();
    let after = stored(&ctrl, "s1");
    assert_eq!(after.last_status.as_deref(), Some("error"));
    assert_eq!(
        after.last_error.as_deref(),
        Some("Durch Neustart unterbrochen")
    );
}

async fn save(ctrl: &AppController, schedule: Value) -> Result<Vec<RecipeScheduleView>> {
    let res = ctrl
        .dispatch_rpc(
            "save_recipe_schedule",
            serde_json::json!({ "schedule": schedule }),
        )
        .await?;
    Ok(serde_json::from_value(res)?)
}

#[tokio::test]
async fn saving_rejects_unusable_schedules() {
    let (ctrl, _db) = controller();
    let multi = recipe_id(&ctrl, "/weekly-commitments");
    let single = recipe_id(&ctrl, "/follow-up-email");
    let valid = |recipe: &str, time: &str, weekdays: Vec<u8>| {
        serde_json::json!({
            "recipe_id": recipe, "time": time, "weekdays": weekdays, "enabled": true
        })
    };
    for bad in [
        valid(&multi, "24:00", vec![1]),
        valid(&multi, "8", vec![1]),
        valid(&multi, "08:00", vec![]),
        valid(&multi, "08:00", vec![0]),
        valid(&multi, "08:00", vec![8]),
        valid("rec_unknown", "08:00", vec![1]),
        valid(&single, "08:00", vec![1]),
        serde_json::json!({
            "id": "nope", "recipe_id": multi, "time": "08:00", "weekdays": [1], "enabled": true
        }),
    ] {
        assert!(save(&ctrl, bad.clone()).await.is_err(), "{bad}");
    }
    assert!(ctrl.storage.list_recipe_schedules().unwrap().is_empty());

    for _ in 0..MAX_RECIPE_SCHEDULES {
        save(&ctrl, valid(&multi, "08:00", vec![1])).await.unwrap();
    }
    assert!(save(&ctrl, valid(&multi, "08:00", vec![1])).await.is_err());
}

#[tokio::test]
async fn only_a_changed_plan_resets_the_reference_time() {
    let (ctrl, _db) = controller();
    let recipe = recipe_id(&ctrl, "/weekly-commitments");
    store(&ctrl, "s1", &recipe, true);
    let old = stored(&ctrl, "s1").created_at;
    let input = |time: &str, weekdays: Vec<u8>, enabled: bool| {
        serde_json::json!({
            "id": "s1", "recipe_id": recipe, "time": time,
            "weekdays": weekdays, "enabled": enabled
        })
    };

    // Same values, other order and a duplicate.
    let views = save(&ctrl, input("08:00", vec![5, 4, 3, 2, 1, 1], true))
        .await
        .unwrap();
    assert_eq!(views[0].schedule.created_at, old);
    assert_eq!(views[0].schedule.weekdays, vec![1, 2, 3, 4, 5]);
    assert!(views[0].next_run_at.is_some_and(|next| next > Utc::now()));

    let mut previous = old;
    for change in [
        input("09:00", vec![1, 2, 3, 4, 5], true),
        input("09:00", vec![1], true),
        input("09:00", vec![1], false),
        input("09:00", vec![1], true),
    ] {
        let views = save(&ctrl, change).await.unwrap();
        assert!(views[0].schedule.created_at > previous);
        assert_eq!(views[0].next_run_at.is_some(), views[0].schedule.enabled);
        previous = views[0].schedule.created_at;
    }

    let res = ctrl
        .dispatch_rpc("delete_recipe_schedule", serde_json::json!({ "id": "s1" }))
        .await
        .unwrap();
    assert_eq!(res, serde_json::json!([]));
}
