use super::{ActiveDictationState, AppController};
use anyhow::Result;
use backtext_ai::transcribe_wav_file;
use backtext_core::*;
use backtext_platform::DictationPreviewEvent;
use chrono::Utc;
use serde_json::Value;
use std::path::PathBuf;

impl AppController {
    /// Starts continuous Voice Typing dictation (either system-wide paste or in-app chat mic)
    /// and streams live transcription previews to the Design B Floating Caption Card.
    pub async fn start_dictation(&self, mode: &str) -> Result<bool> {
        let mode_clean = if mode == "chat" { "chat" } else { "system" }.to_string();

        // Start microphone capture FIRST so the audio tap is live in tens of milliseconds
        // without blocking on slow active-window AX/AppleScript inspection.
        let wav_path = std::env::temp_dir().join(format!(
            "backtext_dictation_{}.wav",
            uuid::Uuid::new_v4().simple()
        ));
        let mut session = self
            .sensors
            .start_dictation_capture(&wav_path.display().to_string())
            .await?;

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

        let preview_rx_opt = session.take_preview_rx();
        {
            let mut guard = self.active_dictation.lock();
            if let Some(old) = guard.take() {
                if let Some(old_handle) = old.preview_handle {
                    old_handle.abort();
                }
            }
            *guard = Some(ActiveDictationState {
                mode: mode_clean.clone(),
                target_app: target_app.clone(),
                target_pid,
                session,
                preview_handle: None,
            });
            *self.dictation_started_at.lock() = Some(std::time::Instant::now());
        }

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
                                status: format!("Diktat · {resolved}"),
                                text: None,
                                target_app: Some(resolved),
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
                        if !live_text.is_empty() {
                            ctrl.events.publish(BacktextEvent::VoiceTypingStateChanged {
                                active: true,
                                mode: mode_bg.clone(),
                                status: format!("Diktat · {current_app}"),
                                text: Some(live_text),
                                target_app: Some(current_app),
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

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: true,
            mode: mode_clean,
            status: format!("Diktat · {target_app}"),
            text: None,
            target_app: Some(target_app),
        });
        Ok(true)
    }

    /// Cancels an active Voice Typing session without transcribing or pasting anything.
    pub async fn cancel_dictation(&self) -> Result<bool> {
        let taken = {
            *self.dictation_started_at.lock() = None;
            self.active_dictation.lock().take()
        };
        let Some(ActiveDictationState {
            mode,
            target_app,
            target_pid,
            session,
            preview_handle,
        }) = taken
        else {
            return Ok(false);
        };
        if let Some(handle) = preview_handle {
            handle.abort();
        }
        let capture = session.stop_and_finish().await;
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
        });
        Ok(true)
    }

    /// Stops active Voice Typing, transcribes + polishes with custom vocabulary,
    /// pastes at cursor when in `system` mode, and stores a `DictationEntry`.
    pub async fn stop_dictation(&self) -> Result<DictationEntry> {
        let taken = {
            *self.dictation_started_at.lock() = None;
            self.active_dictation.lock().take()
        };
        let Some(ActiveDictationState {
            mode,
            target_app,
            target_pid,
            session,
            preview_handle,
        }) = taken
        else {
            anyhow::bail!("Keine aktive Diktat-Aufnahme gefunden.");
        };
        if let Some(handle) = preview_handle {
            handle.abort();
        }

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode: mode.clone(),
            status: "Transkribiert & bereinigt…".into(),
            text: None,
            target_app: Some(target_app.clone()),
        });

        let capture = session.stop_and_finish().await;
        let profile = self.storage.get_user_profile()?;
        let vocab = self.storage.list_vocabulary()?;
        let ai_settings = self.storage.get_ai_settings()?;
        let vocab_prompt = build_stt_vocabulary_prompt(&profile, &vocab, &[]);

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
            });
            anyhow::bail!(err_msg);
        };

        let cleaned_text = if raw_text.trim().is_empty() {
            String::new()
        } else {
            self.ai
                .polish_dictation_text(&self.storage, &raw_text, &target_app)
                .await
                .unwrap_or_else(|_| raw_text.clone())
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

        let entry = DictationEntry {
            id: format!("dict_{}", uuid::Uuid::new_v4().simple()),
            raw_text,
            cleaned_text: cleaned_text.clone(),
            target_app: target_app.clone(),
            duration_ms: capture.duration_ms,
            pasted,
            created_at: Utc::now(),
        };
        if !entry.cleaned_text.is_empty() {
            self.storage.insert_dictation_entry(&entry)?;
        }

        let status_label = if cleaned_text.is_empty() {
            "Keine Sprache erkannt".to_string()
        } else if pasted {
            format!("In {target_app} eingefügt")
        } else if mode == "system" {
            "Bedienungshilfen für Auto-Einfügen prüfen · Text im Diktat-Verlauf".to_string()
        } else {
            "Transkribiert".to_string()
        };

        self.events.publish(BacktextEvent::VoiceTypingStateChanged {
            active: false,
            mode,
            status: status_label,
            text: Some(cleaned_text),
            target_app: Some(target_app),
        });

        Ok(entry)
    }

    pub async fn toggle_voice_typing(&self, mode: &str) -> Result<Value> {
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
            self.start_dictation(mode).await?;
            Ok(serde_json::json!({
                "active": true
            }))
        }
    }

    pub fn is_dictation_active(&self) -> bool {
        self.active_dictation.lock().is_some()
    }

    /// Starts Push-to-Talk dictation on key press (no-op if already recording).
    pub async fn start_voice_typing_hold(&self, mode: &str) -> Result<bool> {
        if self.is_dictation_active() {
            return Ok(false);
        }
        self.start_dictation(mode).await
    }

    /// Finishes Push-to-Talk dictation on key release (cancels silently if held < 160ms).
    pub async fn finish_voice_typing_hold(&self) -> Result<()> {
        if !self.is_dictation_active() {
            return Ok(());
        }
        let elapsed_ms = self
            .dictation_started_at
            .lock()
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(500);
        if elapsed_ms < 160 {
            let _ = self.cancel_dictation().await;
            return Ok(());
        }
        let _ = self.stop_dictation().await?;
        Ok(())
    }
}
