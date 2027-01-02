use super::voice_edit::{VoiceEditCheck, VoiceEditDictation, VoiceEditFailure};
use super::{ActiveDictationState, AppController};
use anyhow::Result;
use backtext_ai::{
    extract_screen_context_vocab_hints, transcribe_wav_file, DictationPolishOverride,
    DictationScreenContext,
};
use backtext_context::{
    check_privacy_gate_with_shield, preview_filter_on_sample_with_shield, RawContextCandidate,
};
use backtext_core::*;
use backtext_platform::DictationPreviewEvent;
use chrono::Utc;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Maximum number of user-configured polish templates rendered per page around the Radial HUD ring.
/// When more than 6 templates exist, the user can scroll through pages with the scroll wheel.
pub const MAX_RADIAL_SLICES: usize = 6;

/// Returns the visible slice of polish templates for the given 0-based Radial HUD page.
pub fn radial_page_slice(
    templates: &[DictationPolishTemplate],
    page: usize,
) -> &[DictationPolishTemplate] {
    if templates.is_empty() {
        return templates;
    }
    let total_pages = templates.len().div_ceil(MAX_RADIAL_SLICES).max(1);
    let safe_page = page % total_pages;
    let start = (safe_page * MAX_RADIAL_SLICES).min(templates.len());
    let end = (start + MAX_RADIAL_SLICES).min(templates.len());
    &templates[start..end]
}

/// Computes the 0-based radial ring slice index for pointer offset `(dx, dy)` relative to the
/// donut center (`+x` right, `+y` down), returning `None` inside `inner_radius` (Center Hub = raw).
/// Slice `0` is centered at 12 o'clock (top) and subsequent slices proceed clockwise.
pub fn radial_slice_index_for_delta(
    dx: f64,
    dy: f64,
    inner_radius: f64,
    slice_count: usize,
) -> Option<usize> {
    if slice_count == 0 || dx.hypot(dy) <= inner_radius {
        return None;
    }
    let angle_from_top = dx.atan2(-dy);
    let tau = std::f64::consts::TAU;
    let step = tau / (slice_count as f64);
    let shifted = (angle_from_top + step / 2.0).rem_euclid(tau);
    let idx = ((shifted / step).floor() as usize) % slice_count;
    Some(idx)
}

struct ResetFlagOnDrop<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for ResetFlagOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl AppController {
    /// Starts continuous Voice Typing dictation (either system-wide paste or in-app chat mic)
    /// and streams live transcription previews to the Dictation HUD.
    pub async fn start_dictation(&self, mode: &str) -> Result<bool> {
        self.start_dictation_with_options(mode, false).await
    }

    /// Starts continuous Voice Typing dictation with optional foreground-window screen capture
    /// (Apple Vision OCR + Vision screenshot image, guarded by Privacy Shield).
    pub async fn start_dictation_with_options(
        &self,
        mode: &str,
        with_screen_context: bool,
    ) -> Result<bool> {
        use std::sync::atomic::Ordering;

        if self.dictation_starting.swap(true, Ordering::SeqCst) {
            return Ok(false);
        }
        let starting_guard = ResetFlagOnDrop(&self.dictation_starting);
        self.dictation_starting_in_chat
            .store(mode == "chat", Ordering::SeqCst);
        self.cancel_voice_edit();
        self.abort_auto_learn_watcher();
        self.pending_hold_release.store(false, Ordering::SeqCst);
        let press_started_at = std::time::Instant::now();
        *self.dictation_started_at.lock() = Some(press_started_at);

        let mode_clean = if mode == "chat" { "chat" } else { "system" }.to_string();
        let ai_settings = self.storage.get_ai_settings().unwrap_or_default();
        let initial_polish_override =
            if mode_clean == "system" && ai_settings.voice_typing_hud_detail == "radial" {
                // Radial HUD always defaults to Center ("Nur Transkribieren") on session start.
                Some(DictationPolishOverride::RawOnly)
            } else {
                None
            };

        // Start microphone capture FIRST so the audio tap is live in tens of milliseconds
        // without blocking on slow active-window AX/AppleScript/screen inspection.
        let wav_path = std::env::temp_dir().join(format!(
            "backtext_dictation_{}.wav",
            uuid::Uuid::new_v4().simple()
        ));
        let mut session = match self
            .sensors
            .start_dictation_capture(&wav_path.display().to_string())
            .await
        {
            Ok(s) => s,
            Err(err) => {
                *self.dictation_started_at.lock() = None;
                self.pending_hold_release.store(false, Ordering::SeqCst);
                self.events.publish(BacktextEvent::VoiceTypingStateChanged {
                    active: false,
                    mode: mode_clean,
                    status: format!("Mikrofon-Start fehlgeschlagen: {err}"),
                    text: None,
                    target_app: None,
                    with_screen_context,
                });
                return Err(err);
            }
        };

        let sensor_target_app = session
            .target_app()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let target_pid = if mode_clean == "system" {
            let own_pid = std::process::id() as i32;
            session
                .target_pid()
                .filter(|&pid| pid > 0 && pid != own_pid)
        } else {
            None
        };
        let needs_async_app_lookup = mode_clean != "chat" && sensor_target_app.is_none();
        let target_app = if mode_clean == "chat" {
            "backtext Chat".to_string()
        } else {
            sensor_target_app.unwrap_or_else(|| "Aktive App".to_string())
        };

        // Probe the focused field while the user speaks; the microphone is already live. This also
        // runs with Smart Context disabled so password fields are always recognised.
        let secure_field = Arc::new(AtomicBool::new(false));
        let smart_context_handle = if mode_clean == "system" {
            let ctrl = self.clone();
            let secure_flag = secure_field.clone();
            let enabled = ai_settings.voice_typing_smart_context;
            Some(tokio::spawn(async move {
                let ctx = ctrl
                    .collect_dictation_smart_context(target_pid, enabled)
                    .await;
                if ctx.as_ref().is_some_and(|c| c.is_secure_field) {
                    secure_flag.store(true, Ordering::SeqCst);
                }
                ctx
            }))
        } else {
            None
        };

        // With selected text the 2nd trigger edits the selection instead (`voice_edit.rs`). The
        // check runs while the user speaks; the screenshot waits until it says "no edit".
        let (voice_edit_handle, screenshot_allowed) = match target_pid
            .filter(|_| with_screen_context && ai_settings.voice_typing_edit_selection)
        {
            Some(pid) => {
                let (allow_tx, allow_rx) = tokio::sync::oneshot::channel();
                let ctrl = self.clone();
                let handle = tokio::spawn(async move {
                    let check = ctrl.check_voice_edit_selection(pid).await;
                    let _ = allow_tx.send(check == VoiceEditCheck::NoEdit);
                    check
                });
                (Some(handle), Some(allow_rx))
            }
            None => (None, None),
        };

        // For Screen-Context Dictation (2nd trigger), capture the active window screenshot +
        // Apple Vision OCR concurrently right at start while the user speaks, guarded by Privacy Shield.
        let screen_context_handle = if with_screen_context {
            let ctrl = self.clone();
            let fallback_app = target_app.clone();
            Some(tokio::spawn(async move {
                if let Some(allowed) = screenshot_allowed {
                    if !allowed.await.unwrap_or(false) {
                        return None;
                    }
                }
                let rules = ctrl.storage.list_privacy_rules().unwrap_or_default();
                let shield = ctrl
                    .storage
                    .get_privacy_shield_settings()
                    .unwrap_or_default();
                let profile = ctrl.storage.get_user_profile().unwrap_or_default();
                let vocab = ctrl.storage.list_vocabulary().unwrap_or_default();

                // Pre-capture Privacy Shield gate using live AX window metadata (bundle ID, URL,
                // private browsing flag, and AXSecureTextField) before reading any screen pixels.
                let pre_obs = ctrl.sensors.observe_active_window().await.ok();
                if let Some(ref obs) = pre_obs {
                    let pre_candidate = RawContextCandidate {
                        app_bundle_id: obs.app_bundle_id.clone(),
                        app_name: obs.app_name.clone(),
                        window_title: obs.window_title.clone(),
                        browser_url: obs.browser_url.clone(),
                        dwell_ms: 15_000,
                        dhash_u64: 0,
                        visible_text: String::new(),
                        extraction_method: ExtractionMethod::Accessibility,
                        is_private_browsing: obs.is_private_browsing,
                        is_secure_field_focused: obs.is_secure_field_focused,
                    };
                    if let Some(reason) =
                        check_privacy_gate_with_shield(&pre_candidate, &rules, &shield)
                    {
                        tracing::info!(
                            "Screen-context dictation skipped screenshot before capture ({}): {reason}",
                            obs.app_name
                        );
                        return None;
                    }
                }

                let Ok(shot) = ctrl.sensors.capture_window_screenshot_ocr(true).await else {
                    return None;
                };
                if !shot.ok {
                    return None;
                }
                let app_name = shot
                    .app_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&fallback_app)
                    .to_string();
                let raw_title = shot
                    .window_title
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                let matched_url = pre_obs.as_ref().and_then(|obs| {
                    if obs.app_name.eq_ignore_ascii_case(&app_name) {
                        obs.browser_url.as_deref()
                    } else {
                        None
                    }
                });

                let ocr_preview = preview_filter_on_sample_with_shield(
                    &app_name,
                    &raw_title,
                    matched_url,
                    &shot.ocr_text,
                    &rules,
                    &shield,
                    &profile,
                    &vocab,
                );
                if ocr_preview.blocked {
                    tracing::info!(
                        "Screen-context dictation skipped screen capture due to Privacy Shield ({app_name})"
                    );
                    return None;
                }
                let title_preview = preview_filter_on_sample_with_shield(
                    &app_name,
                    &raw_title,
                    matched_url,
                    &raw_title,
                    &rules,
                    &shield,
                    &profile,
                    &vocab,
                );
                let total_redacted =
                    ocr_preview.redacted_secrets_count + title_preview.redacted_secrets_count;
                // Never forward the raw screenshot image if Privacy Shield detected secrets in the window.
                let safe_image = if total_redacted > 0 {
                    tracing::info!(
                        "Screen-context dictation dropped raw screenshot because Privacy Shield redacted {total_redacted} secret(s); keeping scrubbed OCR text"
                    );
                    None
                } else {
                    shot.image_data_url
                };

                if ocr_preview.scrubbed_text.trim().is_empty()
                    && title_preview.scrubbed_text.trim().is_empty()
                    && safe_image.is_none()
                {
                    return None;
                }

                Some(DictationScreenContext {
                    app_name,
                    window_title: title_preview.scrubbed_text,
                    ocr_text: ocr_preview.scrubbed_text,
                    image_data_url: safe_image,
                })
            }))
        } else {
            None
        };

        // Concurrently duck/mute system media audio (Apple Music, Spotify, YouTube, etc.) and/or
        // mute the user inside an active meeting app without blocking microphone startup.
        let media_behavior = ai_settings.voice_typing_media_behavior.clone();
        let audio_duck_handle = if media_behavior == "duck" || media_behavior == "mute" {
            let sensors = self.sensors.clone();
            let mode_arg = media_behavior.clone();
            Some(tokio::spawn(async move {
                match sensors.duck_system_audio(&mode_arg).await {
                    Ok(snap) if snap.changed => Some(snap),
                    Ok(_) => None,
                    Err(err) => {
                        tracing::debug!("Dictation audio duck/mute skipped: {err}");
                        None
                    }
                }
            }))
        } else {
            None
        };

        let meeting_mute_mode = ai_settings.voice_typing_meeting_mute.clone();
        let meeting_mute_handle =
            if meeting_mute_mode == "during_dictation" || meeting_mute_mode == "stay_muted" {
                let sensors = self.sensors.clone();
                Some(tokio::spawn(async move {
                    match sensors.mute_active_meeting().await {
                        Ok(snap) if snap.changed => Some(snap),
                        Ok(_) => None,
                        Err(err) => {
                            tracing::debug!("Dictation meeting auto-mute skipped: {err}");
                            None
                        }
                    }
                }))
            } else {
                None
            };

        let preview_rx_opt = session.take_preview_rx();
        let level_rx_opt = session.take_level_rx();
        let displaced = {
            let mut guard = self.active_dictation.lock();
            let old = guard.take();
            *guard = Some(ActiveDictationState {
                mode: mode_clean.clone(),
                target_app: target_app.clone(),
                target_pid,
                with_screen_context,
                session_polish_override: initial_polish_override,
                radial_page: 0,
                radial_wheel_selected: false,
                screen_context_handle,
                smart_context_handle,
                voice_edit_handle,
                audio_duck_handle,
                meeting_mute_handle,
                meeting_mute_mode,
                session,
                preview_handle: None,
                level_handle: None,
            });
            *self.dictation_started_at.lock() = Some(press_started_at);
            old
        };
        if let Some(old) = displaced {
            if let Some(old_handle) = old.preview_handle {
                old_handle.abort();
            }
            if let Some(old_level) = old.level_handle {
                old_level.abort();
            }
            if let Some(old_ctx) = old.screen_context_handle {
                old_ctx.abort();
            }
            if let Some(old_smart) = old.smart_context_handle {
                old_smart.abort();
            }
            if let Some(old_edit) = old.voice_edit_handle {
                old_edit.abort();
            }
            self.restore_dictation_audio_and_meeting(
                old.audio_duck_handle,
                old.meeting_mute_handle,
                &old.meeting_mute_mode,
            )
            .await;
        }
        drop(starting_guard);
        if self.pending_hold_release.swap(false, Ordering::SeqCst) {
            if press_started_at.elapsed().as_millis() < 80 {
                let _ = self.cancel_dictation().await;
            } else {
                let _ = self.stop_dictation().await;
            }
            return Ok(false);
        }

        let status_prefix = if with_screen_context {
            "Kontext-Diktat"
        } else {
            "Diktat"
        };

        // If the sensor didn't immediately report the frontmost app (non-macOS / fallback path),
        // resolve it asynchronously without delaying microphone start.
        if needs_async_app_lookup {
            let ctrl = self.clone();
            let mode_bg = mode_clean.clone();
            tokio::spawn(async move {
                if let Ok(win) = ctrl.sensors.observe_active_window().await {
                    let resolved = win.app_name.trim().to_string();
                    if !resolved.is_empty() {
                        let mut updated = false;
                        {
                            let mut guard = ctrl.active_dictation.lock();
                            if let Some(ref mut st) = *guard {
                                if st.target_app == "Aktive App" {
                                    st.target_app = resolved.clone();
                                    updated = true;
                                }
                            }
                        }
                        if updated {
                            ctrl.events.publish(BacktextEvent::VoiceTypingStateChanged {
                                active: true,
                                mode: mode_bg,
                                status: format!("{status_prefix} · {resolved}"),
                                text: None,
                                target_app: Some(resolved),
                                with_screen_context,
                            });
                        }
                    }
                }
            });
        }

        if let Some(mut preview_rx) = preview_rx_opt {
            let ctrl = self.clone();
            let mode_bg = mode_clean.clone();
            let preview_handle = tokio::spawn(async move {
                let profile = ctrl.storage.get_user_profile().unwrap_or_default();
                let profile_lang = profile.preferred_output_language.as_code().to_string();
                let vocab = ctrl.storage.list_vocabulary().unwrap_or_default();
                let ai_settings = ctrl.storage.get_ai_settings().unwrap_or_default();
                let vocab_prompt = build_stt_vocabulary_prompt(&profile, &vocab, &[]);

                while let Some(mut ev) = preview_rx.recv().await {
                    // Always skip stale queued snapshots so live preview stays crisp and real-time
                    while let Ok(newer) = preview_rx.try_recv() {
                        ev = newer;
                    }
                    if ctrl.active_dictation.lock().is_none() {
                        break;
                    }
                    if secure_field.load(Ordering::SeqCst) {
                        continue;
                    }

                    let maybe_text = match ev {
                        DictationPreviewEvent::SimulatedPartial { text, .. } => Some(text),
                        DictationPreviewEvent::AudioSnapshot { wav_path, .. } => {
                            let src = PathBuf::from(&wav_path);
                            let snap_copy = std::env::temp_dir().join(format!(
                                "backtext_dict_preview_{}.wav",
                                uuid::Uuid::new_v4().simple()
                            ));
                            if std::fs::copy(&src, &snap_copy).is_ok() {
                                let res = transcribe_wav_file(
                                    ctrl.ai.http_client(),
                                    &snap_copy,
                                    &vocab_prompt,
                                    &profile_lang,
                                    &ai_settings,
                                    ctrl.storage.secrets(),
                                )
                                .await;
                                let _ = std::fs::remove_file(&snap_copy);
                                match res {
                                    Ok(utts) => Some(
                                        utts.into_iter()
                                            .map(|u| u.text)
                                            .collect::<Vec<_>>()
                                            .join(" ")
                                            .trim()
                                            .to_string(),
                                    ),
                                    Err(err) => {
                                        tracing::debug!("Dictation live preview STT error: {err}");
                                        None
                                    }
                                }
                            } else {
                                None
                            }
                        }
                    };

                    let current_app = {
                        let guard = ctrl.active_dictation.lock();
                        match guard.as_ref() {
                            Some(st) => st.target_app.clone(),
                            None => break,
                        }
                    };
                    if let Some(live_text) = maybe_text {
                        if !live_text.is_empty() && !secure_field.load(Ordering::SeqCst) {
                            ctrl.events.publish(BacktextEvent::VoiceTypingStateChanged {
                                active: true,
                                mode: mode_bg.clone(),
                                status: format!("{status_prefix} · {current_app}"),
                                text: Some(live_text),
                                target_app: Some(current_app),
                                with_screen_context,
                            });
                        }
                    }
                }
            });
            let mut guard = self.active_dictation.lock();
            if let Some(ref mut st) = *guard {
                st.preview_handle = Some(preview_handle);
            } else {
                preview_handle.abort();
            }
        }

        if let Some(mut level_rx) = level_rx_opt {
            let ctrl = self.clone();
            let level_handle = tokio::spawn(async move {
                while let Some(mut level) = level_rx.recv().await {
                    while let Ok(newer) = level_rx.try_recv() {
                        level = newer;
                    }
                    if ctrl.active_dictation.lock().is_none() {
                        break;
                    }
                    ctrl.events.publish(BacktextEvent::VoiceTypingAudioLevel {
                        level: level.clamp(0.0, 1.0),
                    });
                }
            });
            let mut guard = self.active_dictation.lock();
            if let Some(ref mut st) = *guard {
                st.level_handle = Some(level_handle);
            } else {
                level_handle.abort();
            }
        }

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: true,
            mode: mode_clean,
            status: format!("{status_prefix} · {target_app}"),
            text: None,
            target_app: Some(target_app),
            with_screen_context,
        });
        Ok(true)
    }

    /// Updates the active dictation session's per-session polish template override (used by the
    /// Radial HUD when hovering in Hold mode, scrolling, or clicking in Toggle mode) without mutating saved settings.
    pub fn set_dictation_session_template(&self, template_id: Option<String>) -> bool {
        self.set_dictation_session_template_with_meta(template_id, None, None, false)
    }

    /// Updates the active dictation session's polish template override along with optional Radial HUD
    /// pagination (`page`, `page_only`) and input `source` (`"wheel"`, `"pointer"`, `"click"`).
    pub fn set_dictation_session_template_with_meta(
        &self,
        template_id: Option<String>,
        page: Option<usize>,
        source: Option<&str>,
        page_only: bool,
    ) -> bool {
        let mut guard = self.active_dictation.lock();
        let Some(ref mut st) = *guard else {
            return false;
        };
        if let Some(p) = page {
            st.radial_page = p;
        }
        if page_only {
            return true;
        }
        st.radial_wheel_selected = matches!(source, Some("wheel"));
        let cleaned = template_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        st.session_polish_override = Some(match cleaned {
            Some(id) => DictationPolishOverride::TemplateId(id),
            None => DictationPolishOverride::RawOnly,
        });
        true
    }

    /// Resolves the live macOS cursor delta `(dx, dy)` relative to the Radial HUD center when
    /// releasing a Hold-mode shortcut, ensuring Hover/Flick-to-Select works reliably across pages
    /// even when the pointer flicks past the outer ring, while preserving scroll-wheel selections
    /// when the cursor stayed inside the center deadzone.
    pub fn apply_radial_cursor_selection_if_active(&self, dx: f64, dy: f64, inner_radius: f64) {
        let (radial_page, wheel_selected) = {
            let guard = self.active_dictation.lock();
            let Some(ref st) = *guard else {
                return;
            };
            (st.radial_page, st.radial_wheel_selected)
        };
        let templates = self
            .storage
            .get_ai_settings()
            .map(|s| s.voice_typing_templates)
            .unwrap_or_default();
        let page_templates = radial_page_slice(&templates, radial_page);
        let picked_idx = radial_slice_index_for_delta(dx, dy, inner_radius, page_templates.len());
        if wheel_selected && picked_idx.is_none() {
            // User selected a template via scroll wheel while keeping cursor near the hub — keep it!
            return;
        }
        let picked_id = picked_idx.and_then(|idx| page_templates.get(idx).map(|t| t.id.clone()));
        let _ = self.set_dictation_session_template_with_meta(
            picked_id,
            Some(radial_page),
            Some("pointer"),
            false,
        );
    }

    /// Restores any ducked/muted system audio and (when `meeting_mute_mode == "during_dictation"`)
    /// unmutes the meeting app that backtext muted on dictation start.
    async fn restore_dictation_audio_and_meeting(
        &self,
        audio_duck_handle: Option<
            tokio::task::JoinHandle<Option<backtext_platform::AudioDuckSnapshot>>,
        >,
        meeting_mute_handle: Option<
            tokio::task::JoinHandle<Option<backtext_platform::MeetingMuteSnapshot>>,
        >,
        meeting_mute_mode: &str,
    ) {
        if let Some(handle) = audio_duck_handle {
            if let Ok(Ok(Some(snap))) =
                tokio::time::timeout(std::time::Duration::from_millis(900), handle).await
            {
                let _ = self.sensors.restore_system_audio(&snap).await;
            }
        }
        if let Some(handle) = meeting_mute_handle {
            if let Ok(Ok(Some(snap))) =
                tokio::time::timeout(std::time::Duration::from_millis(1500), handle).await
            {
                if meeting_mute_mode == "during_dictation" {
                    let _ = self.sensors.unmute_active_meeting(&snap).await;
                }
            }
        }
    }

    /// Cancels an active Voice Typing session without transcribing or pasting anything, or the
    /// edit of selected text that the last one started.
    pub async fn cancel_dictation(&self) -> Result<bool> {
        let edit_cancelled = self.cancel_voice_edit();
        self.abort_auto_learn_watcher();
        self.pending_hold_release.store(false, Ordering::SeqCst);
        let taken = {
            *self.dictation_started_at.lock() = None;
            self.active_dictation.lock().take()
        };
        let Some(ActiveDictationState {
            mode,
            target_app,
            target_pid,
            with_screen_context,
            screen_context_handle,
            smart_context_handle,
            voice_edit_handle,
            audio_duck_handle,
            meeting_mute_handle,
            meeting_mute_mode,
            session,
            preview_handle,
            level_handle,
            ..
        }) = taken
        else {
            return Ok(edit_cancelled);
        };
        if let Some(handle) = preview_handle {
            handle.abort();
        }
        if let Some(handle) = level_handle {
            handle.abort();
        }
        if let Some(handle) = screen_context_handle {
            handle.abort();
        }
        if let Some(handle) = smart_context_handle {
            handle.abort();
        }
        if let Some(handle) = voice_edit_handle {
            handle.abort();
        }
        let capture = session.stop_and_finish().await;
        self.restore_dictation_audio_and_meeting(
            audio_duck_handle,
            meeting_mute_handle,
            &meeting_mute_mode,
        )
        .await;
        if let Some(wav_path) = capture.wav_path {
            let _ = std::fs::remove_file(wav_path);
        }
        if mode == "system" {
            if let Some(pid) = target_pid {
                let _ = self.sensors.restore_app_focus(pid).await;
            }
        }
        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode,
            status: "Abgebrochen".into(),
            text: None,
            target_app: Some(target_app),
            with_screen_context,
        });
        Ok(true)
    }

    /// Stops active Voice Typing, transcribes + polishes with custom vocabulary (and optional
    /// Radial template override + screen context), pastes at cursor in `system` mode, and stores a `DictationEntry`.
    pub async fn stop_dictation(&self) -> Result<DictationEntry> {
        self.pending_hold_release.store(false, Ordering::SeqCst);
        // Before the recording is taken, so that no cancellation is missed.
        let edit_cancelled = self.voice_edit_generation.subscribe();
        let taken = {
            *self.dictation_started_at.lock() = None;
            self.active_dictation.lock().take()
        };
        let Some(ActiveDictationState {
            mode,
            target_app,
            target_pid,
            with_screen_context,
            session_polish_override,
            screen_context_handle,
            smart_context_handle,
            voice_edit_handle,
            audio_duck_handle,
            meeting_mute_handle,
            meeting_mute_mode,
            session,
            preview_handle,
            level_handle,
            ..
        }) = taken
        else {
            anyhow::bail!("Keine aktive Diktat-Aufnahme gefunden.");
        };
        if let Some(handle) = preview_handle {
            handle.abort();
        }
        if let Some(handle) = level_handle {
            handle.abort();
        }

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode: mode.clone(),
            status: "Transkribiert & bereinigt…".into(),
            text: None,
            target_app: Some(target_app.clone()),
            with_screen_context,
        });

        let capture = session.stop_and_finish().await;
        // Restore music & meeting mic immediately once speech recording stops (before STT/LLM latency)
        self.restore_dictation_audio_and_meeting(
            audio_duck_handle,
            meeting_mute_handle,
            &meeting_mute_mode,
        )
        .await;
        let smart_context = match smart_context_handle {
            Some(handle) => tokio::time::timeout(std::time::Duration::from_millis(600), handle)
                .await
                .ok()
                .and_then(|joined| joined.ok())
                .flatten(),
            None => None,
        };
        let is_secure_field = smart_context.as_ref().is_some_and(|c| c.is_secure_field);
        // The sensor call is time-limited, so this wait is too.
        let voice_edit = match voice_edit_handle {
            Some(handle) if !is_secure_field => match handle.await {
                Ok(VoiceEditCheck::Edit(selection)) => Some(Ok(selection)),
                Ok(VoiceEditCheck::Refused(failure)) => Some(Err(failure)),
                Ok(VoiceEditCheck::NoEdit) => None,
                // The check crashed, so there may be a selection that must not be replaced.
                Err(_) => Some(Err(VoiceEditFailure::CheckFailed)),
            },
            _ => None,
        };
        let voice_edit = voice_edit.map(|selection| (selection, edit_cancelled));
        let screen_context = if let Some(handle) = screen_context_handle {
            match tokio::time::timeout(std::time::Duration::from_millis(1800), handle).await {
                Ok(Ok(ctx)) => ctx,
                _ => None,
            }
        } else {
            None
        };

        let profile = self.storage.get_user_profile()?;
        let vocab = self.storage.list_vocabulary()?;
        let ai_settings = self.storage.get_ai_settings()?;
        let mut screen_hints: Vec<String> = screen_context
            .as_ref()
            .map(|ctx| extract_screen_context_vocab_hints(ctx, 16))
            .unwrap_or_default();
        let mut smart_hint_count = 0u32;
        if let Some(ctx) = smart_context
            .as_ref()
            .filter(|c| !c.is_secure_field && !c.privacy_text_blocked)
        {
            for hint in
                extract_smart_context_name_hints(&ctx.window_title, &ctx.surrounding_snippet, 16)
            {
                smart_hint_count += 1;
                if !screen_hints.contains(&hint) {
                    screen_hints.push(hint);
                }
            }
        }
        let mut context_info = (mode == "system").then(|| {
            let usable = smart_context.as_ref().filter(|c| !c.privacy_text_blocked);
            DictationContextInfo {
                status: if !ai_settings.voice_typing_smart_context {
                    DictationContextStatus::Off
                } else if usable.is_some() {
                    DictationContextStatus::Applied
                } else if smart_context.is_some() {
                    DictationContextStatus::Blocked
                } else {
                    DictationContextStatus::Unavailable
                },
                site: usable
                    .and_then(|c| c.browser_url.as_deref())
                    .and_then(dictation_site_host),
                field_text_used: usable.is_some_and(|c| {
                    [
                        &c.text_before_cursor,
                        &c.text_after_cursor,
                        &c.selected_text,
                    ]
                    .iter()
                    .any(|t| !t.trim().is_empty())
                }),
                name_hints: smart_hint_count,
                ..Default::default()
            }
        });
        let vocab_prompt = build_stt_vocabulary_prompt(&profile, &vocab, &screen_hints);

        let raw_text = if let Some(sim) = capture.simulated_text {
            sim
        } else if let Some(ref wav_path_str) = capture.wav_path {
            let wav_path = PathBuf::from(wav_path_str);
            let res = transcribe_wav_file(
                self.ai.http_client(),
                &wav_path,
                &vocab_prompt,
                profile.preferred_output_language.as_code(),
                &ai_settings,
                self.storage.secrets(),
            )
            .await;
            let _ = std::fs::remove_file(&wav_path);
            match res {
                Ok(utts) => utts
                    .into_iter()
                    .map(|u| u.text)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .trim()
                    .to_string(),
                Err(err) => {
                    self.events.publish(BacktextEvent::VoiceTypingStateChanged {
                        active: false,
                        mode,
                        status: format!("STT-Fehler: {err}"),
                        text: None,
                        target_app: Some(target_app),
                        with_screen_context,
                    });
                    anyhow::bail!("Voice Typing Transkription fehlgeschlagen: {err}");
                }
            }
        } else {
            let err_msg = capture
                .error
                .unwrap_or_else(|| "Keine Sprache im Mikrofon erkannt.".into());
            self.events.publish(BacktextEvent::VoiceTypingStateChanged {
                active: false,
                mode,
                status: err_msg.clone(),
                text: None,
                target_app: Some(target_app),
                with_screen_context,
            });
            anyhow::bail!(err_msg);
        };

        if let Some((selection, cancelled)) = voice_edit {
            let dictation = VoiceEditDictation {
                instruction: raw_text,
                target_app,
                duration_ms: capture.duration_ms,
                context: context_info,
                cancelled,
            };
            return self.finish_voice_edit(selection, dictation).await;
        }

        let cleaned_text = if raw_text.trim().is_empty() {
            String::new()
        } else if is_secure_field {
            raw_text.trim().to_string()
        } else {
            match self
                .ai
                .polish_dictation_text_full(
                    &self.storage,
                    &raw_text,
                    &target_app,
                    session_polish_override.as_ref(),
                    screen_context.as_ref(),
                    smart_context.as_ref(),
                )
                .await
            {
                Ok(outcome) => {
                    if let Err(err) = self
                        .storage
                        .record_vocabulary_usage(&outcome.matched_vocabulary_ids)
                    {
                        tracing::debug!("Vocabulary usage update skipped: {err}");
                    }
                    if let Some(info) = context_info.as_mut() {
                        info.app_category = outcome.app_category;
                        info.style = outcome.app_style;
                    }
                    outcome.text
                }
                Err(_) => raw_text.clone(),
            }
        };

        let pasted = if mode == "system" && !cleaned_text.is_empty() {
            // Guarantee the originally chosen target app holds keyboard focus before Cmd+V.
            // Fast-path no-op (<0.1ms) when the target app already stayed frontmost.
            if let Some(pid) = target_pid {
                if self.sensors.restore_app_focus(pid).await.unwrap_or(false) {
                    tokio::time::sleep(std::time::Duration::from_millis(85)).await;
                }
            }
            self.sensors
                .paste_text_at_cursor(&cleaned_text)
                .await
                .unwrap_or(false)
        } else {
            false
        };

        // Text dictated into a password field never leaves this function except via the paste.
        let visible_text = if is_secure_field {
            String::new()
        } else {
            cleaned_text.trim().to_string()
        };
        let entry = DictationEntry {
            id: format!("dict_{}", uuid::Uuid::new_v4().simple()),
            raw_text: if is_secure_field {
                String::new()
            } else {
                raw_text
            },
            cleaned_text: visible_text.clone(),
            target_app: target_app.clone(),
            duration_ms: capture.duration_ms,
            pasted,
            created_at: Utc::now(),
            context: context_info,
        };
        if !entry.cleaned_text.is_empty() {
            self.storage.insert_dictation_entry(&entry)?;
            if let Some(ref ctx_img) = screen_context
                .as_ref()
                .and_then(|c| c.image_data_url.clone())
            {
                self.cache_recent_context_screenshot(&entry.id, ctx_img.clone());
            }
            let ctrl_tasks = self.clone();
            let dict_input = backtext_context::TaskSourceInput {
                id: entry.id.clone(),
                source_kind_hint: Some("dictation".into()),
                app_bundle_id: String::new(),
                app_name: entry.target_app.clone(),
                window_title: "Diktat".into(),
                browser_url: None,
                text: entry.cleaned_text.clone(),
                dwell_ms: entry.duration_ms.max(8_000),
                captured_at: entry.created_at,
                project_tag: None,
            };
            tokio::spawn(async move {
                if let Ok((saved, _completed)) = ctrl_tasks
                    .process_context_task_inputs_full(vec![dict_input], true)
                    .await
                {
                    if !saved.is_empty() {
                        ctrl_tasks.maybe_dispatch_context_task_notifications(false);
                    }
                }
            });
        }

        if let Some(pid) = target_pid.filter(|_| {
            pasted
                && !is_secure_field
                && ai_settings.voice_typing_auto_add_words
                // Without Smart Context there is no verdict yet; the watcher runs the gate itself.
                && !smart_context
                    .as_ref()
                    .is_some_and(|c| c.privacy_text_blocked)
        }) {
            self.spawn_auto_learn_watcher(pid, &entry.id, &cleaned_text);
        }

        let status_label = if cleaned_text.is_empty() {
            "Keine Sprache erkannt".to_string()
        } else if pasted {
            format!("In {target_app} eingefügt")
        } else if mode == "system" {
            if is_secure_field {
                "Passwortfeld · Text nicht eingefügt und nicht gespeichert".to_string()
            } else {
                "Bedienungshilfen für Auto-Einfügen prüfen · Text im Diktat-Verlauf".to_string()
            }
        } else {
            "Transkribiert".to_string()
        };

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode,
            status: status_label,
            text: (!is_secure_field).then_some(visible_text),
            target_app: Some(target_app),
            with_screen_context,
        });

        Ok(entry)
    }

    pub async fn toggle_voice_typing(&self, mode: &str) -> Result<Value> {
        self.toggle_voice_typing_with_context(mode, false).await
    }

    pub async fn toggle_voice_typing_with_context(
        &self,
        mode: &str,
        with_screen_context: bool,
    ) -> Result<Value> {
        let is_active = self.active_dictation.lock().is_some();
        if is_active {
            let entry = self.stop_dictation().await?;
            let dictations = self.storage.list_dictation_history(25)?;
            Ok(serde_json::json!({
                "active": false,
                "entry": entry,
                "dictations": dictations
            }))
        } else {
            self.start_dictation_with_options(mode, with_screen_context)
                .await?;
            Ok(serde_json::json!({
                "active": true,
                "with_screen_context": with_screen_context
            }))
        }
    }

    pub fn is_dictation_active(&self) -> bool {
        self.active_dictation.lock().is_some()
    }

    /// Starts Push-to-Talk dictation on key press (no-op if already recording).
    pub async fn start_voice_typing_hold(&self, mode: &str) -> Result<bool> {
        self.start_voice_typing_hold_with_context(mode, false).await
    }

    /// Starts Push-to-Talk dictation with optional Screen-Context capture on key press.
    pub async fn start_voice_typing_hold_with_context(
        &self,
        mode: &str,
        with_screen_context: bool,
    ) -> Result<bool> {
        if self.is_dictation_active() {
            return Ok(false);
        }
        self.start_dictation_with_options(mode, with_screen_context)
            .await
    }

    /// Finishes Push-to-Talk dictation on key release (cancels silently if held < 80ms).
    pub async fn finish_voice_typing_hold(&self) -> Result<()> {
        if !self.is_dictation_active() {
            if self.dictation_starting.load(Ordering::SeqCst) {
                self.pending_hold_release.store(true, Ordering::SeqCst);
            }
            return Ok(());
        }
        let elapsed_ms = self
            .dictation_started_at
            .lock()
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(500);
        if elapsed_ms < 80 {
            let _ = self.cancel_dictation().await;
            return Ok(());
        }
        let _ = self.stop_dictation().await?;
        Ok(())
    }
}
