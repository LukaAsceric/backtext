//! Live answer help: the answer card (shortcut) and the cheat sheet overlay.
//!
//! Both run side by side on the same recording. Answers exist in memory only. While the user
//! shares a screen, or when that is unknown, neither overlay is visible.
use super::*;
use backtext_ai::live_assist::build_live_answer_request;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

const ANSWER_RUN: &str = "live_assist:answer";
/// Longest wait for the last words to be transcribed before answering with what is there.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(6);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(45);
const SHARE_POLL: Duration = Duration::from_secs(2);
const STREAM_THROTTLE: Duration = Duration::from_millis(80);

pub(super) type FlushWaiters = Arc<Mutex<Vec<oneshot::Sender<()>>>>;

#[derive(Default)]
pub(super) struct LiveAssistRuntime {
    answer: LiveAssistState,
    sheet: CheatSheetOverlayState,
    /// The user opened the cheat sheet. It can still be hidden because of a screen share.
    sheet_wanted: bool,
    share_watch_running: bool,
    recorder: Option<(String, mpsc::UnboundedSender<()>, FlushWaiters)>,
}

impl AppController {
    pub fn live_assist_state(&self) -> (LiveAssistState, CheatSheetOverlayState) {
        let rt = self.live_assist.lock();
        (rt.answer.clone(), rt.sheet.clone())
    }

    fn recording_meeting_id(&self) -> Option<String> {
        match &*self.capture_status.lock() {
            CaptureStatus::RecordingMeeting { meeting_id, .. } => Some(meeting_id.clone()),
            _ => None,
        }
    }

    /// Called when a recorder starts. The recorder wakes the returned waiters on `FlushDone`.
    pub(super) fn set_recorder_flush(
        &self,
        meeting_id: &str,
        sender: Option<mpsc::UnboundedSender<()>>,
    ) -> FlushWaiters {
        let waiters = FlushWaiters::default();
        self.live_assist.lock().recorder =
            sender.map(|tx| (meeting_id.to_string(), tx, waiters.clone()));
        waiters
    }

    /// Transcribes everything said so far. Returns early when the recorder cannot do that.
    async fn flush_recorder(&self, meeting_id: &str) {
        let done = {
            let rt = self.live_assist.lock();
            let Some((_, tx, waiters)) = rt.recorder.as_ref().filter(|r| r.0 == meeting_id) else {
                return;
            };
            let (done_tx, done_rx) = oneshot::channel();
            waiters.lock().push(done_tx);
            if tx.send(()).is_err() {
                return;
            }
            done_rx
        };
        let _ = tokio::time::timeout(FLUSH_TIMEOUT, done).await;
    }

    /// `Some(reason)` when the overlays must stay hidden.
    async fn share_block(&self) -> Option<ScreenShareState> {
        let hide = self
            .storage
            .get_live_assist_settings()
            .map(|s| s.hide_while_sharing)
            .unwrap_or(true);
        if !hide {
            return None;
        }
        let state = self.sensors.screen_share_state().await;
        (state != ScreenShareState::NotSharing).then_some(state)
    }

    fn update_answer(&self, run_id: u64, change: impl FnOnce(&mut LiveAssistState)) {
        let state = {
            let mut rt = self.live_assist.lock();
            if rt.answer.run_id != run_id {
                return;
            }
            change(&mut rt.answer);
            rt.answer.clone()
        };
        self.events
            .publish(BacktextEvent::LiveAssistUpdated(Box::new(state)));
    }

    /// Answers the last question of the running meeting. A second press replaces the first.
    /// `force_ai` skips the cheat sheet and answers again from the transcript as it is.
    pub fn start_live_assist(&self, force_ai: bool) {
        let pressed_at = Instant::now();
        let (guard, mut cancelled) = self.register_ai_run(ANSWER_RUN);
        let run_id = self.next_ai_run_id.fetch_add(1, Ordering::SeqCst);
        let meeting_id = self.recording_meeting_id();
        {
            let mut rt = self.live_assist.lock();
            rt.answer = LiveAssistState {
                run_id,
                visible: rt.answer.visible,
                meeting_id: meeting_id.clone(),
                phase: LiveAssistPhase::Listening,
                ..Default::default()
            };
        }
        let ctrl = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let work = ctrl.run_live_assist(run_id, meeting_id, force_ai, pressed_at);
            let result = tokio::select! {
                biased;
                _ = Self::wait_for_ai_cancel(&mut cancelled) => return,
                r = tokio::time::timeout(ANSWER_TIMEOUT, work) => r,
            };
            let error = match result {
                Ok(Ok(())) => return,
                Ok(Err(err)) => err.to_string(),
                Err(_) => "Die KI hat nicht rechtzeitig geantwortet.".into(),
            };
            ctrl.update_answer(run_id, |s| {
                s.phase = LiveAssistPhase::Error;
                s.error = Some(error);
            });
        });
    }

    async fn run_live_assist(
        &self,
        run_id: u64,
        meeting_id: Option<String>,
        force_ai: bool,
        pressed_at: Instant,
    ) -> Result<()> {
        // Ask the recorder at once, the share check must not delay the transcript.
        let flush = async {
            if let (Some(id), false) = (&meeting_id, force_ai) {
                self.flush_recorder(id).await;
            }
        };
        let show = async {
            let blocked = self.share_block().await;
            self.update_answer(run_id, |s| {
                s.visible = blocked.is_none();
                s.blocked = blocked;
                if blocked.is_some() {
                    s.phase = LiveAssistPhase::Idle;
                }
            });
            if blocked.is_some() {
                beep();
                return false;
            }
            self.watch_screen_share();
            true
        };
        tokio::pin!(flush);
        let mut flushed = false;
        let allowed = {
            tokio::pin!(show);
            loop {
                tokio::select! {
                    ok = &mut show => break ok,
                    _ = &mut flush, if !flushed => flushed = true,
                }
            }
        };
        if !allowed {
            return Ok(());
        }
        let meeting_id = meeting_id
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Starte zuerst die Aufnahme des Meetings."))?;
        if !flushed {
            flush.await;
        }

        let storage = self.storage.clone();
        let prepared = tokio::task::spawn_blocking(move || -> Result<_> {
            let detail = storage
                .get_meeting_detail(&meeting_id)?
                .ok_or_else(|| anyhow::anyhow!("Meeting nicht gefunden."))?;
            let sheet = storage.get_cheat_sheet(&meeting_id)?.approved();
            let heard = last_heard(
                &recent_dialogue(&detail.transcript, DIALOGUE_WINDOW_MS),
                300,
            );
            if heard.is_empty() {
                return Ok(None);
            }
            if !force_ai {
                if let Some((entry, MatchStrength::Sure)) = match_cheat_sheet(&sheet, &heard) {
                    return Ok(Some((Some(entry.clone()), None, sheet)));
                }
            }
            let offered: &[CheatSheetEntry] = if force_ai { &[] } else { &sheet };
            let request = build_live_answer_request(&storage, &detail, offered)?;
            Ok(Some((None, Some(request), sheet)))
        })
        .await??;

        let Some((verified, request, sheet)) = prepared else {
            self.update_answer(run_id, |s| s.phase = LiveAssistPhase::NoQuestion);
            return Ok(());
        };
        let Some(request) = request else {
            self.show_verified(run_id, verified, pressed_at);
            return Ok(());
        };
        self.update_answer(run_id, |s| {
            s.phase = LiveAssistPhase::Answering;
            s.sources = request.sources.clone();
        });

        // A bus of its own keeps the answer out of the chat and its history.
        let bus = EventBus::new(1024);
        let mut deltas = bus.subscribe();
        let answer = self.ai.stream_live_answer(&self.storage, &bus, &request);
        tokio::pin!(answer);
        let mut text = String::new();
        let mut last_publish: Option<Instant> = None;
        let full = loop {
            tokio::select! {
                result = &mut answer => break result?,
                Ok(ev) = deltas.recv() => {
                    if let BacktextEvent::ChatStreamDelta { delta, .. } = ev {
                        text.push_str(&delta);
                        let shown = displayable_answer(&text);
                        if !shown.is_empty()
                            && last_publish.is_none_or(|at| at.elapsed() >= STREAM_THROTTLE)
                        {
                            last_publish = Some(Instant::now());
                            self.update_answer(run_id, |s| {
                                s.text = shown.to_string();
                                s.first_text_ms.get_or_insert(pressed_at.elapsed().as_millis() as u64);
                            });
                        }
                    }
                }
            }
        };
        if let Some(entry) =
            parse_verified_id(&full).and_then(|id| sheet.iter().find(|e| e.id == id))
        {
            self.show_verified(run_id, Some(entry.clone()), pressed_at);
        } else if displayable_answer(&full).is_empty() {
            self.update_answer(run_id, |s| s.phase = LiveAssistPhase::NoQuestion);
        } else {
            self.update_answer(run_id, |s| {
                s.text = displayable_answer(&full).to_string();
                s.phase = LiveAssistPhase::Done;
                s.first_text_ms
                    .get_or_insert(pressed_at.elapsed().as_millis() as u64);
            });
        }
        Ok(())
    }

    fn show_verified(&self, run_id: u64, entry: Option<CheatSheetEntry>, pressed_at: Instant) {
        self.update_answer(run_id, |s| {
            s.verified = entry;
            s.phase = LiveAssistPhase::Done;
            s.first_text_ms = Some(pressed_at.elapsed().as_millis() as u64);
        });
    }

    pub fn close_live_answer(&self) {
        self.cancel_ai_run("live_assist", Some("answer"));
        let state = {
            let mut rt = self.live_assist.lock();
            rt.answer = LiveAssistState::default();
            rt.answer.clone()
        };
        self.events
            .publish(BacktextEvent::LiveAssistUpdated(Box::new(state)));
    }

    /// Opens or closes the cheat sheet. Without an id it belongs to the running recording.
    pub fn toggle_cheat_sheet_overlay(&self, meeting_id: Option<&str>) {
        let meeting_id = meeting_id
            .map(str::to_string)
            .or_else(|| self.recording_meeting_id());
        let opened = {
            let mut rt = self.live_assist.lock();
            let close =
                rt.sheet_wanted && (meeting_id.is_none() || rt.sheet.meeting_id == meeting_id);
            if close {
                rt.sheet_wanted = false;
                rt.sheet = CheatSheetOverlayState::default();
            } else if let Some(id) = meeting_id {
                rt.sheet_wanted = true;
                rt.sheet = CheatSheetOverlayState {
                    entries: self
                        .storage
                        .get_cheat_sheet(&id)
                        .unwrap_or_default()
                        .approved(),
                    meeting_id: Some(id),
                    ..Default::default()
                };
            }
            rt.sheet_wanted && !close
        };
        if !opened {
            self.publish_sheet();
            return;
        }
        let ctrl = self.clone();
        tokio::spawn(async move {
            let blocked = ctrl.share_block().await;
            ctrl.apply_share_block(blocked);
            if blocked.is_some() {
                beep();
            }
            ctrl.watch_screen_share();
        });
    }

    fn publish_sheet(&self) {
        let state = self.live_assist.lock().sheet.clone();
        self.events
            .publish(BacktextEvent::CheatSheetOverlayUpdated(Box::new(state)));
    }

    /// Hides or shows the cheat sheet. An open answer is closed for good when sharing starts.
    fn apply_share_block(&self, blocked: Option<ScreenShareState>) {
        let (sheet_changed, close_answer) = {
            let mut rt = self.live_assist.lock();
            let visible = rt.sheet_wanted && blocked.is_none();
            let reason = blocked.filter(|_| rt.sheet_wanted);
            let changed = rt.sheet.visible != visible || rt.sheet.blocked != reason;
            rt.sheet.visible = visible;
            rt.sheet.blocked = reason;
            (changed, blocked.is_some() && rt.answer.visible)
        };
        if sheet_changed {
            self.publish_sheet();
        }
        if close_answer {
            self.close_live_answer();
        }
    }

    /// Keeps checking for a screen share while an overlay is open, and stops with the last one.
    fn watch_screen_share(&self) {
        {
            let mut rt = self.live_assist.lock();
            if rt.share_watch_running {
                return;
            }
            rt.share_watch_running = true;
        }
        let ctrl = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SHARE_POLL).await;
                {
                    let mut rt = ctrl.live_assist.lock();
                    if !rt.sheet_wanted && !rt.answer.visible {
                        rt.share_watch_running = false;
                        return;
                    }
                }
                let blocked = ctrl.share_block().await;
                ctrl.apply_share_block(blocked);
            }
        });
    }

    /// Highlights the checked entry that fits what was just said.
    pub(super) fn match_live_cheat_sheet(&self, segment: &TranscriptSegment) {
        {
            let mut rt = self.live_assist.lock();
            if !rt.sheet_wanted || rt.sheet.meeting_id.as_deref() != Some(&segment.meeting_id) {
                return;
            }
            let heard = last_heard(&[segment], 300);
            let Some((entry, _)) = match_cheat_sheet(&rt.sheet.entries, &heard) else {
                return;
            };
            let id = Some(entry.id.clone());
            if rt.sheet.matched_id == id {
                return;
            }
            rt.sheet.matched_id = id;
        }
        self.publish_sheet();
    }

    /// The meeting ended: nothing may stay on the screen.
    pub(super) fn close_live_assist_overlays(&self, meeting_id: &str) {
        let (answer, sheet) = {
            let mut rt = self.live_assist.lock();
            let is_this = |id: &Option<String>| id.as_deref() == Some(meeting_id);
            let answer = is_this(&rt.answer.meeting_id);
            let sheet = rt.sheet_wanted && is_this(&rt.sheet.meeting_id);
            if sheet {
                rt.sheet_wanted = false;
                rt.sheet = CheatSheetOverlayState::default();
            }
            if rt.recorder.as_ref().is_some_and(|r| r.0 == meeting_id) {
                rt.recorder = None;
            }
            (answer, sheet)
        };
        if sheet {
            self.publish_sheet();
        }
        if answer {
            self.close_live_answer();
        }
    }

    /// Saves the sheet and updates an open overlay.
    pub fn save_cheat_sheet(&self, sheet: CheatSheet) -> Result<CheatSheet> {
        let saved = self.storage.save_cheat_sheet(sheet)?;
        let open = {
            let mut rt = self.live_assist.lock();
            let open = rt.sheet_wanted && rt.sheet.meeting_id.as_ref() == Some(&saved.meeting_id);
            if open {
                rt.sheet.entries = saved.approved();
            }
            open
        };
        if open {
            self.publish_sheet();
        }
        Ok(saved)
    }

    /// Adds AI suggestions below the existing entries. They appear live only once approved.
    pub async fn generate_cheat_sheet(&self, meeting_id: &str) -> Result<CheatSheet> {
        let (_guard, mut cancelled) = self.register_ai_run(&format!("cheat_sheet:{meeting_id}"));
        let suggestions = tokio::select! {
            biased;
            _ = Self::wait_for_ai_cancel(&mut cancelled) => return self.storage.get_cheat_sheet(meeting_id),
            result = self.ai.suggest_cheat_sheet(&self.storage, meeting_id) => result?,
        };
        // Read again: the user may have edited entries while the AI was working.
        let mut sheet = self.storage.get_cheat_sheet(meeting_id)?;
        sheet.entries.extend(suggestions);
        sheet.generated_at = Some(Utc::now());
        self.save_cheat_sheet(sheet)
    }
}

/// The only feedback while the overlays must stay hidden.
fn beep() {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "AudioToolbox", kind = "framework")]
        extern "C" {
            fn AudioServicesPlayAlertSound(sound_id: u32);
        }
        const USER_PREFERRED_ALERT: u32 = 0x1000;
        // SAFETY: thread-safe system call without pointers; the constant is a documented sound id.
        unsafe { AudioServicesPlayAlertSound(USER_PREFERRED_ALERT) };
    }
}

#[cfg(test)]
#[path = "live_assist_tests.rs"]
mod tests;
