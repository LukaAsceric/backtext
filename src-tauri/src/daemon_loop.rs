use crate::controller::AppController;
use backtext_context::{
    check_privacy_gate_with_shield, compact_snapshots_to_episode,
    evaluate_clipboard_capture_with_bundle_and_shield, evaluate_context_candidate_with_shield,
    scrub_secrets_and_pii, scrub_url_secrets, FilterDecision, RawContextCandidate,
};
use backtext_core::*;
use backtext_meeting::{DetectorPhase, DetectorTransition, MeetingDetector};
use backtext_platform::{CalendarMeetingEvent, PermissionStatus};
use chrono::{DateTime, Utc};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct AmbientTickState {
    pub last_focus_key: String,
    pub focus_dwell_ms: u64,
    pub accepted_since_compact: u32,
    pub consecutive_ocr_duplicates: u32,
    pub last_clip_hash: Option<String>,
    pub last_clip_diag_key: Option<u64>,
    pub last_clip_change_count: Option<i64>,
    pub active_window_privacy_blocked: Option<String>,
    pub pending_task_snapshots: Vec<ContextSnapshot>,
    pub last_task_batch_at: Option<chrono::DateTime<Utc>>,
    pub last_task_checked_snapshot_id: Option<String>,
}

/// Computes the adaptive background daemon poll interval in seconds based on live activity and
/// macOS power state, minimizing idle wakeups while preserving responsive meeting and context
/// capture.
pub fn compute_daemon_sleep_secs(
    is_recording_meeting: bool,
    is_paused: bool,
    screen_locked: bool,
    idle_seconds: u64,
    low_power_mode: bool,
) -> u64 {
    if is_recording_meeting {
        4
    } else if is_paused || screen_locked {
        15
    } else if idle_seconds > 60 {
        12
    } else if low_power_mode {
        8
    } else {
        4
    }
}

/// Keeps scheduled recipes waiting after app start and after sleep until the network had time to
/// come back, because each planned moment gets only one run.
struct WakeGuard {
    awake_since: Instant,
    last_seen: (Instant, DateTime<Utc>),
}

impl WakeGuard {
    const GRACE: Duration = Duration::from_secs(60);
    /// Larger than any usual correction of the clock.
    const SLEEP_JUMP_SECS: i64 = 10;

    fn new(at: Instant, wall: DateTime<Utc>) -> Self {
        Self {
            awake_since: at,
            last_seen: (at, wall),
        }
    }

    /// Call it on every tick. `Instant` stands still while the Mac sleeps, the wall clock does
    /// not, so a slow tick is not mistaken for sleep.
    fn is_settled(&mut self, at: Instant, wall: DateTime<Utc>) -> bool {
        let (last_at, last_wall) = self.last_seen;
        self.last_seen = (at, wall);
        let wall_secs = (wall - last_wall).num_seconds();
        let awake_secs = at.duration_since(last_at).as_secs() as i64;
        if wall_secs - awake_secs > Self::SLEEP_JUMP_SECS {
            self.awake_since = at;
        }
        at.duration_since(self.awake_since) >= Self::GRACE
    }
}

const APPLESCRIPT_BROWSER_BUNDLES: &[&str] = &[
    "com.google.chrome",
    "com.google.chrome.canary",
    "com.google.chrome.beta",
    "org.chromium.chromium",
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    "com.kagi.kagimacos",
    "company.thebrowser.browser",
    "company.thebrowser.dia",
    "com.brave.browser",
    "com.microsoft.edgemac",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
];

const AX_ONLY_BROWSER_BUNDLES: &[&str] = &[
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "app.zen-browser.zen",
    "org.mozilla.librewolf",
];

pub(crate) fn is_applescript_url_browser(app_bundle_id: &str, app_name: &str) -> bool {
    let bid = app_bundle_id.trim().to_ascii_lowercase();
    if !bid.is_empty() && bid != "unknown" {
        return APPLESCRIPT_BROWSER_BUNDLES.contains(&bid.as_str());
    }
    let name = app_name.trim().to_ascii_lowercase();
    matches!(
        name.as_str(),
        "google chrome"
            | "chrome"
            | "chromium"
            | "safari"
            | "safari technology preview"
            | "arc"
            | "dia"
            | "brave"
            | "brave browser"
            | "microsoft edge"
            | "edge"
            | "vivaldi"
            | "opera"
            | "orion"
    )
}

pub(crate) fn is_known_browser(app_bundle_id: &str, app_name: &str) -> bool {
    let bid = app_bundle_id.trim().to_ascii_lowercase();
    if !bid.is_empty() && bid != "unknown" {
        return APPLESCRIPT_BROWSER_BUNDLES.contains(&bid.as_str())
            || AX_ONLY_BROWSER_BUNDLES.contains(&bid.as_str());
    }
    if is_applescript_url_browser(app_bundle_id, app_name) {
        return true;
    }
    let name = app_name.trim().to_ascii_lowercase();
    matches!(
        name.as_str(),
        "firefox"
            | "firefox developer edition"
            | "firefox nightly"
            | "zen"
            | "zen browser"
            | "librewolf"
    )
}

pub fn is_chromium_or_pwa_app(app_bundle_id: &str, app_name: &str) -> bool {
    let bid = app_bundle_id.trim().to_ascii_lowercase();
    let name = app_name.trim().to_ascii_lowercase();
    if bid.contains(".app.") || bid.starts_with("com.apple.safari.webapp") || name.contains("(pwa)")
    {
        return true;
    }
    is_known_browser(app_bundle_id, app_name)
        || bid.starts_with("com.microsoft.edgemac")
        || bid.starts_with("com.google.chrome")
        || bid.starts_with("com.brave.browser")
        || bid.starts_with("com.microsoft.teams")
        || bid.starts_with("com.tinyspeck.slackmacgap")
        || bid.starts_with("com.superhuman")
        || bid.starts_with("com.hnc.discord")
        || bid.starts_with("notion.id")
        || bid.starts_with("com.linear")
        || name.contains("outlook")
        || name.contains("teams")
        || name.contains("slack")
        || name.contains("notion")
}

pub fn ax_text_looks_like_chrome_only(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let char_count = trimmed.chars().count();
    if char_count >= 450 {
        return false;
    }
    let prose_segments = trimmed
        .split(['\n', '·'])
        .map(str::trim)
        .filter(|seg| {
            let wc = seg.split_whitespace().count();
            wc >= 6 && (seg.chars().count() >= 35 || seg.ends_with(['.', '?', '!', ':']))
        })
        .count();
    if prose_segments >= 2 {
        return false;
    }
    if prose_segments == 1 && char_count >= 240 {
        return false;
    }
    true
}

pub fn decide_vision_ocr(
    is_recording_meeting: bool,
    screen_capture_granted: bool,
    app_bundle_id: &str,
    app_name: &str,
    ax_text: &str,
    focus_dwell_ms: u64,
) -> (bool, &'static str) {
    if is_recording_meeting {
        return (false, "skipped_meeting_recording");
    }
    if !screen_capture_granted {
        return (false, "skipped_no_screen_permission");
    }
    let ax_char_count = ax_text.chars().count();
    if ax_char_count < 120 {
        return if focus_dwell_ms == 4_000 {
            (true, "ran_4s_sparse_ax")
        } else if focus_dwell_ms >= 24_000 && focus_dwell_ms.is_multiple_of(24_000) {
            (true, "ran_24s_periodic_sparse_ax")
        } else {
            (false, "waiting_next_24s_interval")
        };
    }

    if is_chromium_or_pwa_app(app_bundle_id, app_name)
        && (ax_char_count < 320 || ax_text_looks_like_chrome_only(ax_text))
    {
        return if focus_dwell_ms == 4_000 {
            (true, "ran_pwa_chrome_sparse_ax")
        } else if focus_dwell_ms >= 16_000 && focus_dwell_ms.is_multiple_of(16_000) {
            (true, "ran_16s_spa_refresh")
        } else {
            (false, "waiting_next_16s_interval")
        };
    }

    (false, "skipped_ax_sufficient_gte_120")
}

fn sanitize_privacy_reason(reason: &str) -> String {
    // Strip any embedded parenthesized URL (e.g. from allowlist mode) so blocked URLs never leak into diagnostics
    if let Some(idx) = reason.find("(http") {
        let prefix = reason[..idx].trim_end();
        return format!("{prefix} (URL ausgeblendet)");
    }
    scrub_secrets_and_pii(reason).0
}

fn diag_id() -> String {
    format!("diag_{}", uuid::Uuid::new_v4().simple())
}

fn clip_diag_fingerprint(text: &str, is_concealed: bool) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    is_concealed.hash(&mut h);
    h.finish()
}

/// Processes a single ambient active-window observation:
/// 1. Enforces the Privacy Gate strictly BEFORE Vision OCR so blocked apps/domains are never screenshotted.
/// 2. Records an ephemeral, privacy-safe `ContextDiagnosticEntry` explaining the exact pipeline decision.
pub(crate) async fn process_ambient_window_tick(
    controller: &AppController,
    state: &mut AmbientTickState,
    perms: &PermissionStatus,
    is_recording_meeting: bool,
) {
    let obs = match controller.sensors.observe_active_window().await {
        Ok(o) => o,
        Err(err) => {
            controller.record_context_diagnostic(ContextDiagnosticEntry {
                id: diag_id(),
                timestamp: Utc::now(),
                source: "window".into(),
                decision: "sensor_error".into(),
                app_name: "macOS Sensor".into(),
                app_bundle_id: String::new(),
                window_title: None,
                browser_url: None,
                url_status: "not_browser".into(),
                extraction_method: "none".into(),
                ax_char_count: 0,
                final_char_count: 0,
                ocr_triggered: false,
                ocr_reason: Some("sensor_error".into()),
                dwell_ms: 0,
                relevance_score: None,
                redacted_secrets_count: 0,
                reason: format!("active-window Sensor-Fehler: {err}"),
            });
            return;
        }
    };

    let is_self_app = obs
        .app_bundle_id
        .eq_ignore_ascii_case("ai.backtext.desktop")
        || obs.app_name.eq_ignore_ascii_case("backtext");

    if is_self_app || obs.app_name.is_empty() {
        state.active_window_privacy_blocked = None;
        return;
    }

    let focus_key = format!(
        "{}::{}::{:?}",
        obs.app_bundle_id, obs.window_title, obs.browser_url
    );
    if focus_key == state.last_focus_key {
        state.focus_dwell_ms = state.focus_dwell_ms.saturating_add(4_000);
    } else {
        state.last_focus_key = focus_key;
        state.focus_dwell_ms = 4_000;
        state.consecutive_ocr_duplicates = 0;
    }

    let rules = controller.storage.list_privacy_rules().unwrap_or_default();
    let shield = controller
        .storage
        .get_privacy_shield_settings()
        .unwrap_or_default();

    // Stage 1 pre-check: NEVER invoke Vision OCR on apps, domains, private windows, or secure fields
    // that are blocked by the Privacy Shield!
    let pre_gate_candidate = RawContextCandidate {
        app_bundle_id: obs.app_bundle_id.clone(),
        app_name: obs.app_name.clone(),
        window_title: obs.window_title.clone(),
        browser_url: obs.browser_url.clone(),
        dwell_ms: state.focus_dwell_ms,
        dhash_u64: obs.dhash_u64,
        visible_text: String::new(),
        extraction_method: obs.extraction_method,
        is_private_browsing: obs.is_private_browsing,
        is_secure_field_focused: obs.is_secure_field_focused,
    };

    if let Some(block_reason) = check_privacy_gate_with_shield(&pre_gate_candidate, &rules, &shield)
    {
        let sanitized_reason = sanitize_privacy_reason(&block_reason);
        state.active_window_privacy_blocked = Some(sanitized_reason.clone());
        controller.update_telemetry(|t| {
            t.snapshots_filtered += 1;
            t.last_window_app = Some(obs.app_name.clone());
        });
        controller.record_context_diagnostic(ContextDiagnosticEntry {
            id: diag_id(),
            timestamp: Utc::now(),
            source: "window".into(),
            decision: "blocked_by_privacy".into(),
            app_name: obs.app_name,
            app_bundle_id: obs.app_bundle_id,
            window_title: None,
            browser_url: None,
            url_status: "redacted".into(),
            extraction_method: "none".into(),
            ax_char_count: 0,
            final_char_count: 0,
            ocr_triggered: false,
            ocr_reason: Some("skipped_privacy_blocked".into()),
            dwell_ms: state.focus_dwell_ms,
            relevance_score: None,
            redacted_secrets_count: 0,
            reason: sanitized_reason,
        });
        return;
    }

    let ax_char_count = obs.visible_text.chars().count();
    let mut visible_text = obs.visible_text.clone();
    let mut extraction_method = obs.extraction_method;
    let mut dhash_u64 = obs.dhash_u64;

    let (mut should_run_ocr, reason_code) = decide_vision_ocr(
        is_recording_meeting,
        perms.screen_capture_granted,
        &obs.app_bundle_id,
        &obs.app_name,
        &obs.visible_text,
        state.focus_dwell_ms,
    );
    let mut ocr_reason = reason_code.to_string();
    // Skip periodic Vision OCR refreshes while the user is idle (>= 12s without input),
    // and back off static screens from 16s/24s to 48s after a duplicate OCR refresh.
    if should_run_ocr && state.focus_dwell_ms > 4_000 {
        if perms.idle_seconds >= 12 {
            should_run_ocr = false;
            ocr_reason = "skipped_user_idle".to_string();
        } else if state.consecutive_ocr_duplicates >= 1
            && !state.focus_dwell_ms.is_multiple_of(48_000)
        {
            should_run_ocr = false;
            ocr_reason = "waiting_backed_off_48s_interval".to_string();
        }
    }

    let ai_cfg_for_tick = controller.storage.get_ai_settings().ok();
    let tasks_enabled_for_tick = ai_cfg_for_tick
        .as_ref()
        .map(|c| c.context_tasks_enabled)
        .unwrap_or(false);

    let mut ocr_triggered = false;
    let mut captured_ocr_image: Option<String> = None;
    if should_run_ocr {
        ocr_triggered = true;
        match controller
            .sensors
            .capture_window_screenshot_ocr(tasks_enabled_for_tick)
            .await
        {
            Ok(shot) if shot.ok && !shot.ocr_text.trim().is_empty() => {
                if !ax_text_looks_like_chrome_only(&shot.ocr_text)
                    || ax_text_looks_like_chrome_only(&obs.visible_text)
                    || shot.ocr_text.chars().count() > ax_char_count
                {
                    visible_text = shot.ocr_text;
                }
                dhash_u64 = shot.dhash_u64;
                captured_ocr_image = shot.image_data_url;
                extraction_method = ExtractionMethod::VisionOcr;
            }
            Ok(_) => {
                ocr_reason = "ran_but_empty_or_failed".to_string();
            }
            Err(_) => {
                ocr_reason = "ran_but_sensor_error".to_string();
            }
        }
    }

    let profile = controller.storage.get_user_profile().unwrap_or_default();
    let vocab = controller.storage.list_vocabulary().unwrap_or_default();
    let prev_snap = controller
        .storage
        .list_recent_snapshots(1)
        .ok()
        .and_then(|v| v.into_iter().next());

    let url_status = if obs.browser_url.is_some() {
        "captured"
    } else if is_applescript_url_browser(&obs.app_bundle_id, &obs.app_name) {
        "missing_automation_or_unavailable"
    } else if is_known_browser(&obs.app_bundle_id, &obs.app_name) {
        "unavailable_ax_browser"
    } else {
        "not_browser"
    }
    .to_string();

    let safe_title = Some(scrub_secrets_and_pii(&obs.window_title).0);
    let safe_url = obs.browser_url.as_deref().map(|u| scrub_url_secrets(u).0);
    let final_char_count = visible_text.chars().count();

    let candidate = RawContextCandidate {
        app_bundle_id: obs.app_bundle_id.clone(),
        app_name: obs.app_name.clone(),
        window_title: obs.window_title.clone(),
        browser_url: obs.browser_url.clone(),
        dwell_ms: state.focus_dwell_ms,
        dhash_u64,
        visible_text,
        extraction_method,
        is_private_browsing: obs.is_private_browsing,
        is_secure_field_focused: obs.is_secure_field_focused,
    };

    let decision = evaluate_context_candidate_with_shield(
        candidate,
        prev_snap.as_ref(),
        &rules,
        &shield,
        &profile,
        &vocab,
    );

    match decision {
        FilterDecision::Accepted { snapshot } => {
            state.active_window_privacy_blocked = None;
            state.consecutive_ocr_duplicates = 0;
            if controller
                .storage
                .insert_context_snapshot(&snapshot)
                .is_ok()
            {
                state.accepted_since_compact += 1;
                controller.update_telemetry(|t| {
                    t.snapshots_accepted += 1;
                    t.last_window_app = Some(snapshot.app_name.clone());
                    t.last_window_title = Some(snapshot.window_title.clone());
                });
                controller
                    .events
                    .publish(BacktextEvent::ContextSnapshotCaptured {
                        app_name: snapshot.app_name.clone(),
                        window_title: snapshot.window_title.clone(),
                    });
                let ai_cfg_opt = ai_cfg_for_tick.as_ref();
                if let Some(ai_cfg) = ai_cfg_opt {
                    if ai_cfg.context_tasks_enabled {
                        let task_input = backtext_context::TaskSourceInput {
                            id: snapshot.id.clone(),
                            source_kind_hint: None,
                            app_bundle_id: snapshot.app_bundle_id.clone(),
                            app_name: snapshot.app_name.clone(),
                            window_title: snapshot.window_title.clone(),
                            browser_url: snapshot.browser_url.clone(),
                            text: snapshot.extracted_text.clone(),
                            dwell_ms: snapshot.dwell_ms,
                            captured_at: snapshot.captured_at,
                            project_tag: snapshot.project_tag.clone(),
                        };
                        let preq_hit = backtext_context::prequalify_context_for_tasks(
                            &task_input,
                            &profile,
                            &ai_cfg.context_tasks_sources,
                        )
                        .is_some();
                        let completion_hit = ai_cfg.context_tasks_auto_complete
                            && backtext_context::has_completion_signal(&snapshot.extracted_text);
                        if preq_hit
                            && snapshot.redacted_secrets_count == 0
                            && !obs.is_private_browsing
                            && !obs.is_secure_field_focused
                        {
                            let task_img = if let Some(img) = captured_ocr_image.take() {
                                Some(img)
                            } else if perms.screen_capture_granted
                                && !matches!(
                                    controller.current_capture_status(),
                                    CaptureStatus::RecordingMeeting { .. }
                                )
                            {
                                controller
                                    .sensors
                                    .capture_window_screenshot_ocr(true)
                                    .await
                                    .ok()
                                    .filter(|s| s.ok)
                                    .and_then(|s| s.image_data_url)
                            } else {
                                None
                            };
                            if let Some(img) = task_img {
                                controller.cache_recent_context_screenshot(&snapshot.id, img);
                            }
                        }
                        if preq_hit || completion_hit {
                            state.last_task_checked_snapshot_id = Some(snapshot.id.clone());
                            state.pending_task_snapshots.retain(|s| {
                                !(s.app_name == snapshot.app_name
                                    && s.window_title == snapshot.window_title)
                            });
                            state.pending_task_snapshots.push((*snapshot).clone());
                            if state.pending_task_snapshots.len() > 12 {
                                let overflow = state.pending_task_snapshots.len() - 12;
                                state.pending_task_snapshots.drain(0..overflow);
                            }
                        }
                    }
                }
                let char_len = snapshot.extracted_text.chars().count();
                controller.record_context_diagnostic(ContextDiagnosticEntry {
                    id: diag_id(),
                    timestamp: Utc::now(),
                    source: "window".into(),
                    decision: "accepted".into(),
                    app_name: snapshot.app_name.clone(),
                    app_bundle_id: snapshot.app_bundle_id.clone(),
                    window_title: Some(snapshot.window_title.clone()),
                    browser_url: snapshot.browser_url.clone(),
                    url_status,
                    extraction_method: snapshot.extraction_method.as_str().to_string(),
                    ax_char_count,
                    final_char_count: char_len,
                    ocr_triggered,
                    ocr_reason: Some(ocr_reason),
                    dwell_ms: snapshot.dwell_ms,
                    relevance_score: Some(snapshot.relevance_score),
                    redacted_secrets_count: snapshot.redacted_secrets_count,
                    reason: format!(
                        "Erfasst (Score {} %, {} Zeichen)",
                        (snapshot.relevance_score * 100.0).round() as i32,
                        char_len
                    ),
                });

                // Upgrade vector embedding asynchronously if Ollama/OpenAI neural embeddings are enabled
                if let Some(ai_cfg) = ai_cfg_opt {
                    if ai_cfg.embedding_provider != "local_hybrid" {
                        let emb = backtext_ai::compute_embedding_256(
                            controller.ai.http_client(),
                            &format!("{} {}", snapshot.window_title, snapshot.extracted_text),
                            ai_cfg,
                            controller.storage.secrets(),
                        )
                        .await;
                        let _ = controller.storage.update_memory_vector_embedding(
                            &format!("snapshot:{}", snapshot.id),
                            &emb,
                        );
                    }
                }

                let has_no_episodes = controller
                    .storage
                    .list_context_episodes(1)
                    .map(|e| e.is_empty())
                    .unwrap_or(false);

                if has_no_episodes || state.accepted_since_compact >= 2 {
                    state.accepted_since_compact = 0;
                    if let Ok(recent) = controller.storage.list_recent_snapshots(5) {
                        if let Some(ep) = compact_snapshots_to_episode(&recent) {
                            if controller.storage.upsert_context_episode(&ep).is_ok() {
                                controller
                                    .events
                                    .publish(BacktextEvent::ContextEpisodeUpdated(ep));
                            }
                        }
                    }
                }
            }
        }
        FilterDecision::MergedDuplicate {
            previous_snapshot_id,
            added_dwell_ms,
        } => {
            state.active_window_privacy_blocked = None;
            if ocr_triggered {
                state.consecutive_ocr_duplicates =
                    state.consecutive_ocr_duplicates.saturating_add(1);
            }
            let clamped = added_dwell_ms.min(4_000);
            let _ = controller
                .storage
                .update_snapshot_dwell(&previous_snapshot_id, clamped);
            if state.focus_dwell_ms >= 4_000
                && state.last_task_checked_snapshot_id.as_deref()
                    != Some(previous_snapshot_id.as_str())
            {
                if let Some(mut snap_for_tasks) =
                    prev_snap.clone().filter(|s| s.id == previous_snapshot_id)
                {
                    snap_for_tasks.dwell_ms = state.focus_dwell_ms;
                    if let Some(ai_cfg) = ai_cfg_for_tick.as_ref() {
                        if ai_cfg.context_tasks_enabled {
                            let task_input = backtext_context::TaskSourceInput {
                                id: snap_for_tasks.id.clone(),
                                source_kind_hint: None,
                                app_bundle_id: snap_for_tasks.app_bundle_id.clone(),
                                app_name: snap_for_tasks.app_name.clone(),
                                window_title: snap_for_tasks.window_title.clone(),
                                browser_url: snap_for_tasks.browser_url.clone(),
                                text: snap_for_tasks.extracted_text.clone(),
                                dwell_ms: snap_for_tasks.dwell_ms,
                                captured_at: snap_for_tasks.captured_at,
                                project_tag: snap_for_tasks.project_tag.clone(),
                            };
                            let preq_hit = state.focus_dwell_ms >= 8_000
                                && backtext_context::prequalify_context_for_tasks(
                                    &task_input,
                                    &profile,
                                    &ai_cfg.context_tasks_sources,
                                )
                                .is_some();
                            let completion_hit = ai_cfg.context_tasks_auto_complete
                                && backtext_context::has_completion_signal(
                                    &snap_for_tasks.extracted_text,
                                );
                            if preq_hit
                                && snap_for_tasks.redacted_secrets_count == 0
                                && !obs.is_private_browsing
                                && !obs.is_secure_field_focused
                                && controller
                                    .get_cached_context_screenshot(&snap_for_tasks.id)
                                    .is_none()
                            {
                                let task_img = if let Some(img) = captured_ocr_image.take() {
                                    Some(img)
                                } else if perms.screen_capture_granted
                                    && !matches!(
                                        controller.current_capture_status(),
                                        CaptureStatus::RecordingMeeting { .. }
                                    )
                                {
                                    controller
                                        .sensors
                                        .capture_window_screenshot_ocr(true)
                                        .await
                                        .ok()
                                        .filter(|s| s.ok)
                                        .and_then(|s| s.image_data_url)
                                } else {
                                    None
                                };
                                if let Some(img) = task_img {
                                    controller
                                        .cache_recent_context_screenshot(&snap_for_tasks.id, img);
                                }
                            }
                            if preq_hit || completion_hit {
                                state.last_task_checked_snapshot_id =
                                    Some(previous_snapshot_id.clone());
                                state.pending_task_snapshots.retain(|s| {
                                    !(s.app_name == snap_for_tasks.app_name
                                        && s.window_title == snap_for_tasks.window_title)
                                });
                                state.pending_task_snapshots.push(snap_for_tasks);
                                if state.pending_task_snapshots.len() > 12 {
                                    let overflow = state.pending_task_snapshots.len() - 12;
                                    state.pending_task_snapshots.drain(0..overflow);
                                }
                            }
                        }
                    }
                }
            }
            controller.update_telemetry(|t| {
                t.last_window_app = Some(obs.app_name.clone());
                t.last_window_title = safe_title.clone();
            });
            controller.record_context_diagnostic(ContextDiagnosticEntry {
                id: diag_id(),
                timestamp: Utc::now(),
                source: "window".into(),
                decision: "merged_duplicate".into(),
                app_name: obs.app_name,
                app_bundle_id: obs.app_bundle_id,
                window_title: safe_title,
                browser_url: safe_url,
                url_status,
                extraction_method: extraction_method.as_str().to_string(),
                ax_char_count,
                final_char_count,
                ocr_triggered,
                ocr_reason: Some(ocr_reason),
                dwell_ms: state.focus_dwell_ms,
                relevance_score: None,
                redacted_secrets_count: 0,
                reason: format!(
                    "Unveränderte Ansicht mit vorherigem Snapshot zusammengeführt (+{} s)",
                    clamped / 1_000
                ),
            });
        }
        FilterDecision::BlockedByPrivacy { reason } => {
            let sanitized_reason = sanitize_privacy_reason(&reason);
            state.active_window_privacy_blocked = Some(sanitized_reason.clone());
            controller.update_telemetry(|t| {
                t.snapshots_filtered += 1;
                t.last_window_app = Some(obs.app_name.clone());
            });
            controller.record_context_diagnostic(ContextDiagnosticEntry {
                id: diag_id(),
                timestamp: Utc::now(),
                source: "window".into(),
                decision: "blocked_by_privacy".into(),
                app_name: obs.app_name,
                app_bundle_id: obs.app_bundle_id,
                window_title: None,
                browser_url: None,
                url_status: "redacted".into(),
                extraction_method: "none".into(),
                ax_char_count: 0,
                final_char_count: 0,
                ocr_triggered,
                ocr_reason: Some(ocr_reason),
                dwell_ms: state.focus_dwell_ms,
                relevance_score: None,
                redacted_secrets_count: 0,
                reason: sanitized_reason,
            });
        }
        FilterDecision::DroppedAsNoise { reason } => {
            state.active_window_privacy_blocked = None;
            controller.update_telemetry(|t| {
                t.snapshots_filtered += 1;
                t.last_window_app = Some(obs.app_name.clone());
                t.last_window_title = safe_title.clone();
            });
            controller.record_context_diagnostic(ContextDiagnosticEntry {
                id: diag_id(),
                timestamp: Utc::now(),
                source: "window".into(),
                decision: "dropped_as_noise".into(),
                app_name: obs.app_name,
                app_bundle_id: obs.app_bundle_id,
                window_title: safe_title,
                browser_url: safe_url,
                url_status,
                extraction_method: extraction_method.as_str().to_string(),
                ax_char_count,
                final_char_count,
                ocr_triggered,
                ocr_reason: Some(ocr_reason),
                dwell_ms: state.focus_dwell_ms,
                relevance_score: None,
                redacted_secrets_count: 0,
                reason,
            });
        }
    }
}

/// Processes a single safe-clipboard observation and records a diagnostic entry only when the
/// clipboard content changes (never leaking concealed password-manager text).
pub(crate) async fn process_ambient_clipboard_tick(
    controller: &AppController,
    state: &mut AmbientTickState,
) {
    let Ok(Some(clip)) = controller.sensors.read_safe_clipboard().await else {
        return;
    };

    if let Some(cc) = clip.change_count {
        if state.last_clip_change_count == Some(cc) {
            return;
        }
        state.last_clip_change_count = Some(cc);
    }

    let fp = clip_diag_fingerprint(&clip.text, clip.is_concealed);
    let is_new_clip_event = clip.change_count.is_some() || state.last_clip_diag_key != Some(fp);

    if clip.is_concealed {
        if is_new_clip_event {
            state.last_clip_diag_key = Some(fp);
            controller.record_context_diagnostic(ContextDiagnosticEntry {
                id: diag_id(),
                timestamp: Utc::now(),
                source: "clipboard".into(),
                decision: "blocked_by_privacy".into(),
                app_name: clip.source_app,
                app_bundle_id: clip.source_bundle_id,
                window_title: None,
                browser_url: None,
                url_status: "redacted".into(),
                extraction_method: "none".into(),
                ax_char_count: 0,
                final_char_count: 0,
                ocr_triggered: false,
                ocr_reason: None,
                dwell_ms: 0,
                relevance_score: None,
                redacted_secrets_count: 0,
                reason: "Geschützte Zwischenablage (Passwort-Manager / ConcealedType) blockiert"
                    .into(),
            });
        }
        return;
    }

    if let Some(ref win_reason) = state.active_window_privacy_blocked {
        if is_new_clip_event && !clip.text.trim().is_empty() {
            state.last_clip_diag_key = Some(fp);
            controller.record_context_diagnostic(ContextDiagnosticEntry {
                id: diag_id(),
                timestamp: Utc::now(),
                source: "clipboard".into(),
                decision: "blocked_by_privacy".into(),
                app_name: clip.source_app,
                app_bundle_id: clip.source_bundle_id,
                window_title: None,
                browser_url: None,
                url_status: "redacted".into(),
                extraction_method: "none".into(),
                ax_char_count: 0,
                final_char_count: 0,
                ocr_triggered: false,
                ocr_reason: None,
                dwell_ms: 0,
                relevance_score: None,
                redacted_secrets_count: 0,
                reason: format!(
                    "Zwischenablage blockiert (aktives Fenster geschützt: {win_reason})"
                ),
            });
        }
        return;
    }

    let rules = controller.storage.list_privacy_rules().unwrap_or_default();
    let shield = controller
        .storage
        .get_privacy_shield_settings()
        .unwrap_or_default();
    let profile = controller.storage.get_user_profile().unwrap_or_default();
    let vocab = controller.storage.list_vocabulary().unwrap_or_default();

    if let Some(item) = evaluate_clipboard_capture_with_bundle_and_shield(
        &clip.source_app,
        &clip.source_bundle_id,
        &clip.text,
        clip.is_concealed,
        state.last_clip_hash.as_deref(),
        &rules,
        &shield,
        &profile,
        &vocab,
    ) {
        state.last_clip_hash = Some(item.content_hash.clone());
        state.last_clip_diag_key = Some(fp);
        if controller.storage.insert_clipboard_item(&item).is_ok() {
            controller
                .events
                .publish(BacktextEvent::ContextSnapshotCaptured {
                    app_name: item.source_app.clone(),
                    window_title: "Zwischenablage".to_string(),
                });
            let chars = item.text_preview.chars().count();
            controller.record_context_diagnostic(ContextDiagnosticEntry {
                id: diag_id(),
                timestamp: Utc::now(),
                source: "clipboard".into(),
                decision: "accepted".into(),
                app_name: item.source_app,
                app_bundle_id: clip.source_bundle_id,
                window_title: Some(format!("Zwischenablage ({})", item.content_kind)),
                browser_url: None,
                url_status: "not_browser".into(),
                extraction_method: "none".into(),
                ax_char_count: clip.text.chars().count(),
                final_char_count: chars,
                ocr_triggered: false,
                ocr_reason: None,
                dwell_ms: 0,
                relevance_score: Some(item.relevance_score),
                redacted_secrets_count: 0,
                reason: format!(
                    "Zwischenablage erfasst ({}, {chars} Zeichen)",
                    item.content_kind
                ),
            });
        }
    } else if is_new_clip_event && clip.text.trim().len() >= 4 {
        state.last_clip_diag_key = Some(fp);
        controller.record_context_diagnostic(ContextDiagnosticEntry {
            id: diag_id(),
            timestamp: Utc::now(),
            source: "clipboard".into(),
            decision: "blocked_by_privacy".into(),
            app_name: clip.source_app,
            app_bundle_id: clip.source_bundle_id,
            window_title: None,
            browser_url: None,
            url_status: "redacted".into(),
            extraction_method: "none".into(),
            ax_char_count: 0,
            final_char_count: 0,
            ocr_triggered: false,
            ocr_reason: None,
            dwell_ms: 0,
            relevance_score: None,
            redacted_secrets_count: 0,
            reason: "Zwischenablage durch Privacy Shield oder Secret-Filter verworfen".into(),
        });
    }
}

/// Adds unrecorded `Scheduled` meetings from storage to the live calendar events used for
/// auto-start matching, skipping any whose calendar event id is already present. Meetings
/// without a calendar id get a synthetic `scheduled::<meeting id>` id; a missing end time
/// defaults to one hour after the start.
pub(crate) fn merge_scheduled_meetings_into_calendar_events(
    events: &mut Vec<CalendarMeetingEvent>,
    meetings: Vec<Meeting>,
) {
    let mut seen_ids: HashSet<String> = events.iter().map(|e| e.event_id.clone()).collect();
    for m in meetings
        .into_iter()
        .filter(|m| m.status == MeetingStatus::Scheduled && m.transcript_count == 0)
    {
        let ev_id = m
            .calendar_event_id
            .clone()
            .unwrap_or_else(|| format!("scheduled::{}", m.id));
        if seen_ids.insert(ev_id.clone()) {
            let ends_at = m
                .ended_at
                .unwrap_or_else(|| m.started_at + chrono::Duration::minutes(60));
            events.push(CalendarMeetingEvent {
                event_id: ev_id,
                title: m.title,
                starts_at: m.started_at,
                ends_at,
                conference_url: None,
                attendees: vec![],
                description: m.calendar_description,
                location: None,
            });
        }
    }
}

struct TelemetryPublishState {
    meeting_detector_phase: String,
    snapshots_accepted: u64,
    snapshots_filtered: u64,
    last_window_app: Option<String>,
    last_window_title: Option<String>,
    poll_interval_secs: u64,
    published_at: Instant,
}

impl TelemetryPublishState {
    fn from_telemetry(t: &DaemonTelemetry, now: Instant) -> Self {
        Self {
            meeting_detector_phase: t.meeting_detector_phase.clone(),
            snapshots_accepted: t.snapshots_accepted,
            snapshots_filtered: t.snapshots_filtered,
            last_window_app: t.last_window_app.clone(),
            last_window_title: t.last_window_title.clone(),
            poll_interval_secs: t.poll_interval_secs,
            published_at: now,
        }
    }

    fn should_publish(&self, t: &DaemonTelemetry, now: Instant) -> bool {
        self.meeting_detector_phase != t.meeting_detector_phase
            || self.snapshots_accepted != t.snapshots_accepted
            || self.snapshots_filtered != t.snapshots_filtered
            || self.last_window_app != t.last_window_app
            || self.last_window_title != t.last_window_title
            || self.poll_interval_secs != t.poll_interval_secs
            || now.duration_since(self.published_at) >= Duration::from_secs(32)
    }
}

/// Spawns the autonomous background context capture, meeting auto-detection,
/// and periodic calendar synchronization loop.
pub fn spawn_background_daemon(controller: AppController) {
    let _ = controller.recover_interrupted_recipe_schedules();
    // Left over when the app crashed; each one keeps the whole speech model in memory.
    std::thread::spawn(backtext_ai::kill_orphaned_crispasr_servers);
    tokio::spawn(async move {
        let mut detector = MeetingDetector::default();
        let mut ambient_state = AmbientTickState::default();
        let mut notified_meeting_ids: HashSet<String> = HashSet::new();
        let mut last_notified_update_version: Option<String> = None;
        let mut last_cloud_sync_check: Option<Instant> = None;
        let mut last_recipe_schedule_check: Option<Instant> = None;
        let mut tick_count: u64 = 0;

        let start_instant = Instant::now();
        let mut wake_guard = WakeGuard::new(start_instant, Utc::now());
        let mut last_calendar_sync: Option<Instant> = None;
        let mut last_prune_meetings: Option<Instant> = None;
        let mut did_initial_update_check = false;
        let mut last_update_check: Option<Instant> = None;
        let mut last_retention_purge: Option<Instant> = None;
        let mut last_usage_ping_check: Option<Instant> = None;
        let mut last_task_purge: Option<Instant> = None;
        let mut last_pre_meeting_check: Option<Instant> = None;
        let mut last_task_notify_check: Option<Instant> = None;
        let mut last_crispasr_idle_check: Option<Instant> = None;
        let mut last_audio_env_poll: Option<Instant> = None;
        let mut last_screenshare_probe: Option<Instant> = None;
        let mut last_screenshare_meeting_id: Option<String> = None;
        let mut consecutive_no_screenshare: u32 = 0;
        let mut cached_calendar_events: Option<(Instant, Vec<CalendarMeetingEvent>)> = None;
        let mut last_telemetry_publish: Option<TelemetryPublishState> = None;
        let mut next_sleep_secs: u64 = 4;

        controller.update_telemetry(|t| {
            t.loop_running = true;
            t.poll_interval_secs = 4;
        });

        // Pre-warm the persistent dictation worker so the first Voice Typing press starts listening in ~30ms
        // (keeps microphone hardware completely OFF until triggered).
        let warmup_sensors = controller.sensors.clone();
        tokio::spawn(async move {
            warmup_sensors.warmup_dictation().await;
        });

        loop {
            if tick_count > 0 {
                tokio::time::sleep(Duration::from_secs(next_sleep_secs)).await;
            }
            tick_count += 1;
            let tick_started = Instant::now();

            // Periodic calendar sync (on startup tick 2 and every ~5 minutes)
            let calendar_sync_due = tick_count == 2
                || last_calendar_sync
                    .map(|t| tick_started.duration_since(t) >= Duration::from_secs(300))
                    .unwrap_or(false);
            if calendar_sync_due {
                last_calendar_sync = Some(tick_started);
                cached_calendar_events = None;
                if let Ok(imported) = controller.sync_calendars().await {
                    if imported > 0 {
                        controller.events.publish(BacktextEvent::CalendarSynced {
                            imported_count: imported,
                        });
                    }
                }
            }

            // Automatically delete expired unrecorded calendar meetings (~15 min grace after end)
            let prune_due = tick_count == 3
                || last_prune_meetings
                    .map(|t| tick_started.duration_since(t) >= Duration::from_secs(60))
                    .unwrap_or(false);
            if prune_due {
                last_prune_meetings = Some(tick_started);
                if let Ok(pruned) = controller
                    .storage
                    .prune_expired_unrecorded_calendar_meetings(15)
                {
                    if !pruned.is_empty() {
                        controller
                            .events
                            .publish(BacktextEvent::CalendarSynced { imported_count: 0 });
                    }
                }
            }

            // Background update notification, on by default (once ~30s after launch, then every ~6 hours)
            let update_due = (!did_initial_update_check
                && tick_started.duration_since(start_instant) >= Duration::from_secs(30))
                || last_update_check
                    .map(|t| tick_started.duration_since(t) >= Duration::from_secs(21_600))
                    .unwrap_or(false);
            if update_due {
                did_initial_update_check = true;
                last_update_check = Some(tick_started);
                let wants_notify = controller
                    .storage
                    .get_ai_settings()
                    .map(|s| s.notify_on_new_versions)
                    .unwrap_or(false);
                if wants_notify {
                    if let Ok(info) = controller.check_for_updates().await {
                        if info.update_available
                            && last_notified_update_version.as_deref()
                                != Some(info.latest_version.as_str())
                        {
                            last_notified_update_version = Some(info.latest_version.clone());
                            controller.events.publish(
                                BacktextEvent::NativeNotificationRequested {
                                    title: format!("Update verfügbar: backtext v{}", info.latest_version),
                                    body: "Klicke hier, um die Änderungen anzusehen und das Update direkt zu installieren."
                                        .to_string(),
                                    meeting_id: None,
                                    open_route: None,
                                },
                            );
                        }
                    }
                }
            }

            // Scheduled recipes; the runs themselves are spawned and never block this loop
            let settled = wake_guard.is_settled(Instant::now(), Utc::now());
            if settled
                && last_recipe_schedule_check
                    .is_none_or(|t| tick_started.duration_since(t) >= Duration::from_secs(30))
            {
                last_recipe_schedule_check = Some(tick_started);
                if let Err(e) = controller.check_due_recipe_schedules(chrono::Local::now()) {
                    tracing::warn!("Recipe schedule check failed: {e}");
                }
            }

            // Anonymous user count: looks once an hour whether this month is still uncounted
            let usage_ping_due = last_usage_ping_check.map_or(tick_count >= 5, |t| {
                tick_started.duration_since(t) >= Duration::from_secs(3_600)
            });
            if usage_ping_due {
                last_usage_ping_check = Some(tick_started);
                let usage_controller = controller.clone();
                tokio::spawn(async move {
                    usage_controller.send_usage_ping_if_due().await;
                });
            }

            // Enforce configured retention_days policy (startup tick 5, then every ~6 hours)
            let retention_due = tick_count == 5
                || last_retention_purge
                    .map(|t| tick_started.duration_since(t) >= Duration::from_secs(21_600))
                    .unwrap_or(false);
            if retention_due {
                last_retention_purge = Some(tick_started);
                if let Ok(profile) = controller.storage.get_user_profile() {
                    if let Err(err) = controller
                        .storage
                        .purge_older_than_days(profile.retention_days)
                    {
                        tracing::warn!("Retention cleanup failed: {err}");
                    }
                }
            }

            // Opt-in periodic remote MCP replica sync (Stage 1, spawned non-blocking)
            if tick_count >= 4 {
                if let Ok(sync_cfg) = controller.storage.get_cloud_sync_settings() {
                    if sync_cfg.enabled {
                        let now_inst = Instant::now();
                        let due = last_cloud_sync_check
                            .map(|prev| {
                                now_inst.duration_since(prev)
                                    >= Duration::from_secs(sync_cfg.sync_interval_secs)
                            })
                            .unwrap_or(true);
                        if due {
                            last_cloud_sync_check = Some(now_inst);
                            let sync_ctrl = controller.clone();
                            tokio::spawn(async move {
                                if let Err(err) = sync_ctrl.trigger_cloud_sync(false, true).await {
                                    tracing::warn!("Background remote sync failed: {err}");
                                }
                            });
                        }
                    } else {
                        last_cloud_sync_check = None;
                    }
                }
            }

            // Pre-meeting 5-minute notification check (every ~60s using indexed scheduled query)
            let pre_meeting_due = tick_count >= 2
                && last_pre_meeting_check
                    .map(|t| tick_started.duration_since(t) >= Duration::from_secs(60))
                    .unwrap_or(true);
            if pre_meeting_due {
                last_pre_meeting_check = Some(tick_started);
                if let Ok(scheduled) = controller.storage.list_scheduled_meetings() {
                    let now = Utc::now();
                    if notified_meeting_ids.len() > 256 {
                        let active_ids: HashSet<String> =
                            scheduled.iter().map(|m| m.id.clone()).collect();
                        notified_meeting_ids.retain(|id| active_ids.contains(id));
                    }
                    for m in scheduled {
                        let mins = (m.started_at - now).num_minutes();
                        if (0..=5).contains(&mins) && !notified_meeting_ids.contains(&m.id) {
                            notified_meeting_ids.insert(m.id.clone());
                            controller
                                .events
                                .publish(BacktextEvent::NativeNotificationRequested {
                                    title: format!("Gleich startet: {}", m.title),
                                    body: "Dein Vorbereitungs-Briefing in backtext ist bereit."
                                        .to_string(),
                                    meeting_id: Some(m.id.clone()),
                                    open_route: None,
                                });
                        }
                    }
                }
            }

            let status = controller.current_capture_status();
            let perms = controller.sensors.check_permissions().await;
            let low_power_mode = controller.sensors.is_low_power_mode();
            let is_recording_meeting = matches!(status, CaptureStatus::RecordingMeeting { .. });

            // Reap idle local crispasr Metal server after 3 minutes of inactivity to free GPU/RAM
            let crispasr_check_due = last_crispasr_idle_check
                .map(|t| tick_started.duration_since(t) >= Duration::from_secs(30))
                .unwrap_or(true);
            if crispasr_check_due {
                last_crispasr_idle_check = Some(tick_started);
                if !is_recording_meeting && controller.may_stop_idle_stt_server() {
                    let _ =
                        backtext_ai::stop_crispasr_server_if_idle(Duration::from_secs(180)).await;
                }
            }

            // Respect explicit Pause mode globally
            if matches!(status, CaptureStatus::Paused { .. }) {
                next_sleep_secs = compute_daemon_sleep_secs(
                    false,
                    true,
                    perms.screen_locked,
                    perms.idle_seconds,
                    low_power_mode,
                );
                controller.update_telemetry(|t| {
                    t.ticks_processed = tick_count;
                    t.last_tick_at = Some(Utc::now());
                    t.poll_interval_secs = next_sleep_secs;
                });
                continue;
            }

            // Ambient desktop/clipboard capture pauses when locked or idle > 120s,
            // but Meeting-End Detection & Screen-Share Capture MUST keep running while a user
            // passively watches a presentation or walks away after hanging up!
            let allow_ambient_capture = !perms.screen_locked && perms.idle_seconds <= 120;

            if allow_ambient_capture {
                // 1. Active Window Observation, Pre-OCR Privacy Gate & 3-Stage Ambient Context Filter
                process_ambient_window_tick(
                    &controller,
                    &mut ambient_state,
                    &perms,
                    is_recording_meeting,
                )
                .await;

                // 2. Safe Clipboard Monitor (skips ConcealedType / 1Password)
                process_ambient_clipboard_tick(&controller, &mut ambient_state).await;
            } // end if allow_ambient_capture

            // 3. Autonomous Bot-Free Meeting Start / End Detection & Screen-Share Capture
            // Re-read the status here: the snapshot from the top of the tick may predate a stop.
            let (status, call_declined) = controller.take_capture_status_and_decline();
            let is_recording_meeting = matches!(status, CaptureStatus::RecordingMeeting { .. });
            if call_declined {
                detector.mark_call_declined();
            }

            // During active meetings, poll audio-env every ~8s so meeting-end transitions
            // and screen-share slides respond promptly without excessive sensor spawns.
            let should_poll_audio_env = !is_recording_meeting
                || last_audio_env_poll
                    .map(|t| tick_started.duration_since(t) >= Duration::from_millis(7_500))
                    .unwrap_or(true);
            if should_poll_audio_env {
                last_audio_env_poll = Some(tick_started);
                if let Ok(audio_sig) = controller.sensors.observe_audio_environment().await {
                    let profile = controller.storage.get_user_profile().unwrap_or_default();
                    let needs_calendar_context = !is_recording_meeting
                        && (audio_sig.microphone_in_use
                            || audio_sig.detected_meeting_app.is_some()
                            || audio_sig.has_call_controls_ui
                            || !matches!(detector.phase, DetectorPhase::Idle));
                    let cal_events = if !needs_calendar_context {
                        Vec::new()
                    } else {
                        let now_cal = Instant::now();
                        let mut events = match &cached_calendar_events {
                            Some((ts, evs))
                                if now_cal.duration_since(*ts) < Duration::from_secs(60) =>
                            {
                                evs.clone()
                            }
                            _ => {
                                let evs = controller
                                    .sensors
                                    .upcoming_calendar_events()
                                    .await
                                    .unwrap_or_default();
                                cached_calendar_events = Some((now_cal, evs.clone()));
                                evs
                            }
                        };
                        if let Ok(scheduled_meetings) = controller.storage.list_scheduled_meetings()
                        {
                            merge_scheduled_meetings_into_calendar_events(
                                &mut events,
                                scheduled_meetings,
                            );
                        }
                        events
                    };

                    // Sync detector with manually started or externally stopped meetings
                    if let CaptureStatus::RecordingMeeting {
                        ref meeting_id,
                        started_at,
                        ..
                    } = status
                    {
                        if matches!(
                            detector.phase,
                            DetectorPhase::Idle | DetectorPhase::Candidate { .. }
                        ) {
                            detector.mark_active(meeting_id.clone(), started_at);
                        }
                        if last_screenshare_meeting_id.as_deref() != Some(meeting_id.as_str()) {
                            last_screenshare_meeting_id = Some(meeting_id.clone());
                            last_screenshare_probe = None;
                            consecutive_no_screenshare = 0;
                        }
                        // Capture deduplicated Screen-Captures during active macOS meetings every ~8s
                        // (backing off to ~16s when no active screen share or static slide is detected).
                        if cfg!(target_os = "macos")
                            && perms.screen_capture_granted
                            && !perms.screen_locked
                        {
                            let probe_interval = if consecutive_no_screenshare >= 2 {
                                Duration::from_millis(15_500)
                            } else {
                                Duration::from_millis(7_500)
                            };
                            let probe_due = last_screenshare_probe
                                .map(|t| tick_started.duration_since(t) >= probe_interval)
                                .unwrap_or(true);
                            if probe_due {
                                last_screenshare_probe = Some(tick_started);
                                match controller
                                    .capture_live_screenshare_if_changed(
                                        meeting_id,
                                        audio_sig.detected_meeting_app.as_deref(),
                                        false,
                                    )
                                    .await
                                {
                                    Ok(true) => {
                                        consecutive_no_screenshare = 0;
                                    }
                                    Ok(false) | Err(_) => {
                                        consecutive_no_screenshare =
                                            consecutive_no_screenshare.saturating_add(1);
                                    }
                                }
                            }
                        }
                    } else {
                        last_screenshare_meeting_id = None;
                        last_screenshare_probe = None;
                        consecutive_no_screenshare = 0;
                        if matches!(
                            detector.phase,
                            DetectorPhase::Active { .. } | DetectorPhase::GraceCooldown { .. }
                        ) {
                            detector.mark_idle();
                        }
                    }

                    // Never auto-start a brand-new recording while screen is locked,
                    // but always allow end detection on an active recording.
                    let allow_auto_record = profile.auto_record_meetings && !perms.screen_locked;
                    let transition = detector.evaluate_tick(
                        Utc::now(),
                        &audio_sig,
                        &cal_events,
                        allow_auto_record,
                    );

                    match transition {
                        DetectorTransition::StartMeeting {
                            title,
                            app,
                            calendar_event_id,
                            confidence,
                        } => {
                            let matched_scheduled = controller.find_matching_scheduled_meeting(
                                Utc::now(),
                                calendar_event_id.as_deref(),
                                Some(&title),
                            );
                            let existing_id = matched_scheduled.as_ref().map(|m| m.id.clone());
                            if let Ok(detail) = controller.start_live_meeting(
                                existing_id,
                                Some(title.clone()),
                                Some(app.clone()),
                            ) {
                                let announced_title = detail.meeting.title.clone();
                                detector.mark_active(
                                    detail.meeting.id.clone(),
                                    detail.meeting.started_at,
                                );
                                controller.events.publish(BacktextEvent::MeetingDetected {
                                    meeting_id: detail.meeting.id.clone(),
                                    title: announced_title.clone(),
                                    detected_app: app,
                                    confidence,
                                });
                                if profile.consent_reminder_enabled {
                                    controller.events.publish(
                                        BacktextEvent::NativeNotificationRequested {
                                            title: format!("Meeting erkannt: {announced_title}"),
                                            body: "Bot-freie Aufnahme gestartet. Bitte denke an die Einwilligung der Teilnehmer."
                                                .to_string(),
                                            meeting_id: Some(detail.meeting.id.clone()),
                                            open_route: None,
                                        },
                                    );
                                }
                            }
                        }
                        DetectorTransition::EndMeeting { meeting_id } => {
                            if let Ok(detail) = controller
                                .stop_and_summarize_meeting_internal(&meeting_id, false)
                                .await
                            {
                                controller.events.publish(
                                    BacktextEvent::NativeNotificationRequested {
                                        title: format!("Meeting beendet: {}", detail.meeting.title),
                                        body:
                                            "Aufzeichnung gestoppt — deine KI-Notizen sind fertig."
                                                .to_string(),
                                        meeting_id: Some(meeting_id),
                                        open_route: None,
                                    },
                                );
                            }
                            controller.maybe_dispatch_context_task_notifications(true);
                        }
                        _ => {}
                    }
                }
            }

            let task_purge_due = tick_count == 10
                || last_task_purge
                    .map(|t| tick_started.duration_since(t) >= Duration::from_secs(21_600))
                    .unwrap_or(false);
            if task_purge_due {
                last_task_purge = Some(tick_started);
                let _ = controller.storage.purge_expired_context_tasks();
                if let Err(err) = controller.purge_expired_trash() {
                    tracing::warn!("Trash cleanup failed: {err}");
                }
            }

            let current_status_after = controller.current_capture_status();
            let recording_after =
                matches!(current_status_after, CaptureStatus::RecordingMeeting { .. });
            let paused_after = matches!(current_status_after, CaptureStatus::Paused { .. });

            if !recording_after && !paused_after && !controller.is_dictation_active_or_starting() {
                let should_process_batch = !ambient_state.pending_task_snapshots.is_empty()
                    && (ambient_state.pending_task_snapshots.len() >= 3
                        || ambient_state
                            .last_task_batch_at
                            .map(|t| (Utc::now() - t).num_seconds() >= 25)
                            .unwrap_or(true));
                if should_process_batch {
                    let batch: Vec<backtext_context::TaskSourceInput> = ambient_state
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
                    ambient_state.last_task_batch_at = Some(Utc::now());
                    if let Err(err) = controller
                        .process_context_task_inputs_full(batch, true)
                        .await
                    {
                        tracing::debug!("Background context task batch failed: {err}");
                    }
                    controller.maybe_dispatch_context_task_notifications(false);
                } else {
                    let notify_due = last_task_notify_check
                        .map(|t| tick_started.duration_since(t) >= Duration::from_secs(60))
                        .unwrap_or(true);
                    if notify_due {
                        last_task_notify_check = Some(tick_started);
                        controller.maybe_dispatch_context_task_notifications(false);
                    }
                }
            }

            let phase_label = match &detector.phase {
                DetectorPhase::Idle => "idle",
                DetectorPhase::Candidate { .. } => "candidate",
                DetectorPhase::Active { .. } => "active_recording",
                DetectorPhase::GraceCooldown { .. } => "grace_cooldown",
            }
            .to_string();

            let high_cadence =
                recording_after || matches!(detector.phase, DetectorPhase::Candidate { .. });
            next_sleep_secs = compute_daemon_sleep_secs(
                high_cadence,
                paused_after,
                perms.screen_locked,
                perms.idle_seconds,
                low_power_mode,
            );

            let updated_tel = controller.update_telemetry(|t| {
                t.ticks_processed = tick_count;
                t.last_tick_at = Some(Utc::now());
                t.meeting_detector_phase = phase_label;
                t.poll_interval_secs = next_sleep_secs;
            });

            let now_pub = Instant::now();
            let should_publish_tel = last_telemetry_publish
                .as_ref()
                .map(|prev| prev.should_publish(&updated_tel, now_pub))
                .unwrap_or(true);
            if should_publish_tel {
                last_telemetry_publish =
                    Some(TelemetryPublishState::from_telemetry(&updated_tel, now_pub));
                controller
                    .events
                    .publish(BacktextEvent::DaemonTelemetryUpdated(updated_tel));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_recipes_wait_after_start_and_after_sleep() {
        let (at, wall) = (Instant::now(), Utc::now());
        let mut guard = WakeGuard::new(at, wall);
        // (seconds awake, seconds on the wall clock, settled)
        for (awake, clock, settled) in [
            (0, 0, false),
            (59, 59, false),
            (60, 60, true),
            // One slow tick without sleep.
            (360, 361, true),
            // Two hours of sleep.
            (364, 7_564, false),
            (423, 7_623, false),
            (424, 7_624, true),
            // A second sleep during the wait starts it again.
            (428, 9_000, false),
            (460, 9_100, false),
            (519, 9_159, false),
            (520, 9_160, true),
            // The clock is set back.
            (524, 9_000, true),
        ] {
            assert_eq!(
                guard.is_settled(
                    at + Duration::from_secs(awake),
                    wall + chrono::Duration::seconds(clock)
                ),
                settled,
                "{awake} {clock}"
            );
        }
    }

    #[test]
    fn pwa_chrome_only_ax_triggers_vision_ocr_even_above_120_chars() {
        let outlook_pwa_bundle = "com.microsoft.edgemac.app.eoficlgicibekocmfdomjbfnjmehnhcd";
        assert!(is_chromium_or_pwa_app(outlook_pwa_bundle, "Outlook (PWA)"));
        // Simulated 204 chars of static Outlook PWA toolbar & sidebar labels
        let chrome_ax = "Posteingang · Entwürfe · Gesendete Elemente · Gelöschte Elemente · Favoriten · Suchen · Filter · Neue E-Mail · Antworten · Allen antworten · Weiterleiten · Archivieren · Kategorisieren · Markieren";
        assert!(chrome_ax.chars().count() >= 190);
        assert!(ax_text_looks_like_chrome_only(chrome_ax));

        assert_eq!(
            decide_vision_ocr(
                false,
                true,
                outlook_pwa_bundle,
                "Outlook (PWA)",
                chrome_ax,
                4_000
            ),
            (true, "ran_pwa_chrome_sparse_ax")
        );
        assert_eq!(
            decide_vision_ocr(
                false,
                true,
                outlook_pwa_bundle,
                "Outlook (PWA)",
                chrome_ax,
                8_000
            ),
            (false, "waiting_next_16s_interval")
        );
        assert_eq!(
            decide_vision_ocr(
                false,
                true,
                outlook_pwa_bundle,
                "Outlook (PWA)",
                chrome_ax,
                16_000
            ),
            (true, "ran_16s_spa_refresh")
        );

        // Rich full email prose >= 450 chars avoids unnecessary OCR
        let rich_ax = "Sehr geehrter Herr Asceric, wir möchten uns herzlich für das angenehme Gespräch gestern bedanken. Im Nachgang wurden wir um die Zusendung eines verbindlichen Angebots für 50 Enterprise-Lizenzen inklusive Support-Paket gebeten. Bitte senden Sie uns das Angebot bis spätestens Freitag um 14:00 Uhr als PDF zu, damit wir die Freigabe noch diese Woche abschließen können. Bei Rückfragen erreichen Sie mich jederzeit telefonisch oder per E-Mail.";
        assert!(!ax_text_looks_like_chrome_only(rich_ax));
        assert_eq!(
            decide_vision_ocr(
                false,
                true,
                outlook_pwa_bundle,
                "Outlook (PWA)",
                rich_ax,
                4_000
            ),
            (false, "skipped_ax_sufficient_gte_120")
        );
    }

    #[test]
    fn adaptive_daemon_sleep_cadence_scales_with_activity_and_power_state() {
        // Active desktop stays responsive at 4s
        assert_eq!(compute_daemon_sleep_secs(false, false, false, 0, false), 4);
        assert_eq!(compute_daemon_sleep_secs(false, false, false, 60, false), 4);

        // macOS Low Power Mode halves active desktop polling frequency
        assert_eq!(compute_daemon_sleep_secs(false, false, false, 10, true), 8);

        // Idle desktop (> 60s) backs off to 12s regardless of Low Power Mode
        assert_eq!(
            compute_daemon_sleep_secs(false, false, false, 61, false),
            12
        );
        assert_eq!(
            compute_daemon_sleep_secs(false, false, false, 180, true),
            12
        );

        // Paused or screen-locked drops to 15s
        assert_eq!(compute_daemon_sleep_secs(false, true, false, 0, false), 15);
        assert_eq!(compute_daemon_sleep_secs(false, false, true, 0, false), 15);

        // Active meeting recording (or candidate) always maintains 4s responsiveness
        assert_eq!(compute_daemon_sleep_secs(true, false, false, 300, true), 4);
        assert_eq!(compute_daemon_sleep_secs(true, false, true, 300, true), 4);
    }

    #[test]
    fn telemetry_publish_state_throttles_unchanged_ticks() {
        let base_time = Instant::now();
        let mut tel = DaemonTelemetry {
            loop_running: true,
            poll_interval_secs: 4,
            ticks_processed: 1,
            snapshots_accepted: 5,
            snapshots_filtered: 2,
            last_window_app: Some("Safari".into()),
            last_window_title: Some("Docs".into()),
            last_tick_at: None,
            meeting_detector_phase: "idle".into(),
            db_encrypted: true,
            keychain_backend: "file".into(),
            autostart_enabled: false,
            hide_dock_icon: false,
            global_shortcut: String::new(),
            voice_typing_shortcut: String::new(),
            voice_typing_context_shortcut: String::new(),
            voice_typing_trigger_mode: "toggle".into(),
            demo_data_present: false,
            whisper_cli_detected: false,
            whisper_server_detected: false,
            crispasr_detected: false,
            speakrs_detected: true,
            neural_voiceprints_ready: false,
            neural_voiceprint_backend: String::new(),
            persistent_signing_ready: false,
            claude_cli_detected: false,
            codex_cli_detected: false,
            antigravity_cli_detected: false,
            local_granola_cache_detected: false,
        };
        let state = TelemetryPublishState::from_telemetry(&tel, base_time);

        // Unchanged tick within 32s is suppressed
        assert!(!state.should_publish(&tel, base_time + Duration::from_secs(8)));

        // Heartbeat publishes once >= 32s have elapsed
        assert!(state.should_publish(&tel, base_time + Duration::from_secs(32)));

        // Any meaningful field change publishes immediately
        tel.poll_interval_secs = 12;
        assert!(state.should_publish(&tel, base_time + Duration::from_secs(4)));
    }
}
