//! Recipes that run on a schedule: editing the list, the due check of the daemon and the runs.

use super::*;
use chrono::{DateTime, Local, TimeZone};
use tokio::task::JoinHandle;

#[cfg(test)]
mod tests;

const SINGLE_MEETING: &str = "Recipes für ein einzelnes Meeting lassen sich nicht planen.";
const SCOPE_DAYS: i64 = 7;
const SCOPE_MEETINGS: usize = 12;
const NO_RECENT_MEETINGS: &str = "Keine Meetings in den letzten 7 Tagen.";
const INTERRUPTED: &str = "Durch Neustart unterbrochen";
const NO_AI_MODEL: &str = "Kein KI-Modell erreichbar. Geplante Recipes brauchen ein KI-Modell.";

impl AppController {
    pub fn recipe_schedule_views(&self) -> Result<Vec<RecipeScheduleView>> {
        let now = Local::now();
        Ok(self
            .storage
            .list_recipe_schedules()?
            .into_iter()
            .map(|schedule| {
                let next_run_at = schedule
                    .enabled
                    .then(|| next_planned_moment(&schedule, now))
                    .flatten()
                    .map(|moment| moment.with_timezone(&Utc));
                RecipeScheduleView {
                    schedule,
                    next_run_at,
                }
            })
            .collect())
    }

    pub fn save_recipe_schedule(
        &self,
        input: RecipeScheduleInput,
    ) -> Result<Vec<RecipeScheduleView>> {
        if parse_schedule_time(&input.time).is_none() {
            anyhow::bail!("Bitte eine Uhrzeit im Format HH:MM angeben.");
        }
        let mut weekdays = input.weekdays;
        weekdays.sort_unstable();
        weekdays.dedup();
        if weekdays.is_empty() || weekdays.iter().any(|d| !(1..=7).contains(d)) {
            anyhow::bail!("Bitte mindestens einen Wochentag wählen.");
        }
        let recipe = self
            .storage
            .list_recipes()?
            .into_iter()
            .find(|r| r.id == input.recipe_id)
            .ok_or_else(|| anyhow::anyhow!("Recipe nicht gefunden."))?;
        if recipe.scope == RecipeScope::SingleMeeting {
            anyhow::bail!(SINGLE_MEETING);
        }

        let now = Utc::now();
        self.storage.update_recipe_schedules(|list| {
            match input.id.as_deref().filter(|id| !id.is_empty()) {
                Some(id) => {
                    let s = list
                        .iter_mut()
                        .find(|s| s.id == id)
                        .ok_or_else(|| anyhow::anyhow!("Zeitplan nicht gefunden."))?;
                    // A changed plan must not start a run for a moment that already passed.
                    if s.time != input.time || s.weekdays != weekdays || s.enabled != input.enabled
                    {
                        s.created_at = now;
                    }
                    s.recipe_id = recipe.id;
                    s.time = input.time;
                    s.weekdays = weekdays;
                    s.enabled = input.enabled;
                }
                None => {
                    if list.len() >= MAX_RECIPE_SCHEDULES {
                        anyhow::bail!("Höchstens {MAX_RECIPE_SCHEDULES} Zeitpläne sind möglich.");
                    }
                    list.push(RecipeSchedule {
                        id: format!("sch_{}", uuid::Uuid::new_v4().simple()),
                        recipe_id: recipe.id,
                        time: input.time,
                        weekdays,
                        enabled: input.enabled,
                        created_at: now,
                        last_run_at: None,
                        last_status: None,
                        last_error: None,
                        last_thread_id: None,
                    });
                }
            }
            Ok(())
        })?;
        self.recipe_schedule_views()
    }

    pub fn delete_recipe_schedule(&self, id: &str) -> Result<Vec<RecipeScheduleView>> {
        self.storage.update_recipe_schedules(|list| {
            list.retain(|s| s.id != id);
            Ok(())
        })?;
        self.recipe_schedule_views()
    }

    /// Runs a schedule immediately, without touching the planned runs.
    pub fn run_recipe_schedule_now(&self, id: &str) -> Result<(String, JoinHandle<()>)> {
        let today = Local::now().date_naive();
        let single = self.single_meeting_recipe_ids()?;
        let claimed = self.storage.update_recipe_schedules(|list| {
            let s = list
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or_else(|| anyhow::anyhow!("Zeitplan nicht gefunden."))?;
            if is_running(s) {
                anyhow::bail!("Dieser Zeitplan läuft bereits.");
            }
            if single.contains(&s.recipe_id) {
                anyhow::bail!(SINGLE_MEETING);
            }
            Ok(claim(s, today))
        })?;
        let thread_id = claimed.thread_id.clone();
        Ok((thread_id, self.spawn_recipe_schedule_run(claimed)))
    }

    /// Starts every due run in the background and returns right away.
    pub fn check_due_recipe_schedules<Tz: TimeZone>(
        &self,
        now: DateTime<Tz>,
    ) -> Result<Vec<JoinHandle<()>>> {
        let single = self.single_meeting_recipe_ids()?;
        let claimed = self.storage.update_recipe_schedules(|list| {
            Ok(list
                .iter_mut()
                .filter(|s| !is_running(s) && !single.contains(&s.recipe_id))
                .filter(|s| is_schedule_due(s, now.clone()))
                .map(|s| {
                    // Saved before the run starts: one run per planned moment, even after a crash.
                    s.last_run_at = Some(now.with_timezone(&Utc));
                    claim(s, now.date_naive())
                })
                .collect::<Vec<_>>())
        })?;
        Ok(claimed
            .into_iter()
            .map(|run| self.spawn_recipe_schedule_run(run))
            .collect())
    }

    fn single_meeting_recipe_ids(&self) -> Result<Vec<String>> {
        Ok(self
            .storage
            .list_recipes()?
            .into_iter()
            .filter(|r| r.scope == RecipeScope::SingleMeeting)
            .map(|r| r.id)
            .collect())
    }

    /// The completed meetings of the last week, newest first. `None` when there are none.
    fn recent_meetings_scope(&self) -> Result<Option<ChatScope>> {
        let since = Utc::now() - chrono::Duration::days(SCOPE_DAYS);
        let meeting_ids: Vec<String> = self
            .storage
            .list_meetings()?
            .into_iter()
            .filter(|m| m.status == MeetingStatus::Completed && m.started_at >= since)
            .take(SCOPE_MEETINGS)
            .map(|m| m.id)
            .collect();
        Ok((!meeting_ids.is_empty()).then_some(ChatScope {
            meeting_ids,
            folder_id: None,
            person_id: None,
        }))
    }

    /// At app start nothing is running, whatever the stored status says.
    pub fn recover_interrupted_recipe_schedules(&self) -> Result<()> {
        self.storage.update_recipe_schedules(|list| {
            for s in list.iter_mut().filter(|s| is_running(s)) {
                s.last_status = Some(SCHEDULE_STATUS_ERROR.into());
                s.last_error = Some(INTERRUPTED.into());
            }
            Ok(())
        })
    }

    fn spawn_recipe_schedule_run(&self, run: ClaimedRun) -> JoinHandle<()> {
        self.publish_recipe_schedule_updated(&run.schedule_id);
        let controller = self.clone();
        tokio::spawn(async move {
            let outcome = controller.execute_recipe_schedule(&run).await;
            controller.finish_recipe_schedule_run(&run, outcome);
        })
    }

    async fn execute_recipe_schedule(&self, run: &ClaimedRun) -> Result<ChatMessage> {
        let recipe = self
            .storage
            .list_recipes()?
            .into_iter()
            .find(|r| r.id == run.recipe_id)
            .ok_or_else(|| anyhow::anyhow!("Recipe nicht gefunden."))?;
        let scope = match recipe.scope {
            RecipeScope::SingleMeeting => anyhow::bail!(SINGLE_MEETING),
            // Without a scope the chat would answer from an older meeting.
            RecipeScope::MultiMeeting => Some(
                self.recent_meetings_scope()?
                    .ok_or_else(|| anyhow::anyhow!(NO_RECENT_MEETINGS))?,
            ),
            RecipeScope::AmbientWorkspace => None,
        };
        // Same key as a manual chat, so the stop button of this chat cancels the run.
        let (_ai_guard, mut cancel_rx) = self.register_ai_run(&format!("chat:{}", run.thread_id));
        let chat_fut = self.ai.run_chat_or_recipe_with_thread_outcome(
            &self.storage,
            Some(&self.events),
            None,
            &recipe.slug,
            Some(&recipe.slug),
            scope,
            Some(&run.thread_id),
            true,
        );
        let (reply, fallback) = tokio::select! {
            biased;
            _ = Self::wait_for_ai_cancel(&mut cancel_rx) => {
                anyhow::bail!("{}", super::AI_RUN_CANCELLED_ERR)
            }
            res = chat_fut => res?,
        };
        // A chat shows the offline answer with a hint; for a scheduled run it is a failure.
        if let Some(fallback) = fallback {
            anyhow::bail!(
                "{}",
                fallback.provider_error.as_deref().unwrap_or(NO_AI_MODEL)
            );
        }
        Ok(reply)
    }

    fn finish_recipe_schedule_run(&self, run: &ClaimedRun, outcome: Result<ChatMessage>) {
        let cancelled = matches!(&outcome, Err(e) if e.to_string() == super::AI_RUN_CANCELLED_ERR);
        if outcome.is_err() {
            // Clears the streaming state of an open chat.
            self.events.publish(BacktextEvent::ChatStreamDelta {
                thread_id: run.thread_id.clone(),
                message_id: String::new(),
                delta: String::new(),
                done: true,
            });
        }
        let error = outcome.as_ref().err().map(|e| {
            if cancelled {
                "Abgebrochen".to_string()
            } else {
                e.to_string().chars().take(300).collect()
            }
        });
        let stored = self.storage.update_recipe_schedules(|list| {
            if let Some(s) = list.iter_mut().find(|s| s.id == run.schedule_id) {
                let status = if error.is_some() {
                    SCHEDULE_STATUS_ERROR
                } else {
                    SCHEDULE_STATUS_OK
                };
                s.last_status = Some(status.into());
                s.last_error = error.clone();
            }
            Ok(())
        });
        if let Err(e) = stored {
            tracing::warn!("Could not store the result of a scheduled recipe: {e}");
        }
        self.publish_recipe_schedule_updated(&run.schedule_id);
        if !cancelled {
            self.notify_recipe_schedule_result(run, outcome);
        }
    }

    fn notify_recipe_schedule_result(&self, run: &ClaimedRun, outcome: Result<ChatMessage>) {
        let german = self
            .storage
            .get_user_profile()
            .map(|p| p.ui_language == Language::De)
            .unwrap_or(true);
        let title = self
            .storage
            .list_recipes()
            .ok()
            .and_then(|list| list.into_iter().find(|r| r.id == run.recipe_id))
            .map(|r| if german { r.name_de } else { r.name_en })
            .unwrap_or_else(|| if german { "Zeitplan" } else { "Schedule" }.into());
        let body = match outcome {
            Ok(answer) => notification_excerpt(&answer.content, 140),
            Err(e) => {
                let prefix = if german {
                    "Lauf fehlgeschlagen"
                } else {
                    "Run failed"
                };
                notification_excerpt(&format!("{prefix}: {e}"), 140)
            }
        };
        self.events
            .publish(BacktextEvent::NativeNotificationRequested {
                title,
                body,
                meeting_id: None,
                open_route: Some(format!("chat:{}", run.thread_id)),
            });
    }

    fn publish_recipe_schedule_updated(&self, schedule_id: &str) {
        self.events.publish(BacktextEvent::RecipeScheduleUpdated {
            schedule_id: schedule_id.to_string(),
        });
    }
}

struct ClaimedRun {
    schedule_id: String,
    recipe_id: String,
    thread_id: String,
}

fn is_running(s: &RecipeSchedule) -> bool {
    s.last_status.as_deref() == Some(SCHEDULE_STATUS_RUNNING)
}

/// Marks a schedule as running on its own chat thread of that day.
fn claim(s: &mut RecipeSchedule, day: chrono::NaiveDate) -> ClaimedRun {
    let thread_id = format!("schedule:{}:{}", s.id, day.format("%Y-%m-%d"));
    s.last_status = Some(SCHEDULE_STATUS_RUNNING.into());
    s.last_error = None;
    s.last_thread_id = Some(thread_id.clone());
    ClaimedRun {
        schedule_id: s.id.clone(),
        recipe_id: s.recipe_id.clone(),
        thread_id,
    }
}
