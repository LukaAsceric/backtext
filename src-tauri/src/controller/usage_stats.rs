//! Anonymous user count: at most one request per month, without any identifier.
//! The server derives the country from the connection and stores only counters
//! (see `usage-worker/`).

use super::AppController;
use anyhow::Result;
use backtext_core::UsageStatsState;
use chrono::Utc;
use serde::Serialize;
use std::time::Duration;

/// Set at build time for releases. Builds without it never count and hide notice and switch.
fn configured_endpoint() -> Option<&'static str> {
    option_env!("BACKTEXT_USAGE_ENDPOINT")
        .map(str::trim)
        .filter(|url| url.starts_with("https://"))
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct UsageStatsInfo {
    available: bool,
    enabled: bool,
    notice_shown: bool,
}

/// The complete content of a request.
#[derive(Debug, PartialEq, Eq, Serialize)]
struct UsagePing {
    month: String,
    new: bool,
}

fn due_ping(state: &UsageStatsState, month: &str) -> Option<UsagePing> {
    let due =
        state.enabled && state.notice_shown && state.last_counted_month.as_deref() != Some(month);
    due.then(|| UsagePing {
        month: month.to_string(),
        new: !state.install_counted,
    })
}

impl AppController {
    pub(super) fn usage_stats_info(&self) -> Result<UsageStatsInfo> {
        Ok(to_info(self.storage.get_usage_stats_state()?))
    }

    /// Also used to confirm the notice: whoever sets the switch has seen what it is about.
    pub(super) fn set_usage_stats_enabled(&self, enabled: bool) -> Result<UsageStatsInfo> {
        let state = self.storage.update_usage_stats_state(|s| {
            s.enabled = enabled;
            s.notice_shown = true;
        })?;
        Ok(to_info(state))
    }

    pub(crate) async fn send_usage_ping_if_due(&self) {
        if let Some(endpoint) = configured_endpoint() {
            // Offline or server down: the next hourly check simply tries again.
            let _ = self.send_usage_ping_to(endpoint).await;
        }
    }

    async fn send_usage_ping_to(&self, endpoint: &str) -> Result<()> {
        let month = Utc::now().format("%Y-%m").to_string();
        let Some(ping) = due_ping(&self.storage.get_usage_stats_state()?, &month) else {
            return Ok(());
        };
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?
            .post(endpoint)
            .json(&ping)
            .send()
            .await?
            .error_for_status()?;
        self.storage.update_usage_stats_state(|s| {
            s.install_counted = true;
            s.last_counted_month = Some(month);
        })?;
        Ok(())
    }
}

fn to_info(state: UsageStatsState) -> UsageStatsInfo {
    UsageStatsInfo {
        available: configured_endpoint().is_some(),
        enabled: state.enabled,
        notice_shown: state.notice_shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::State, http::StatusCode, routing::post, Router};
    use parking_lot::Mutex;
    use std::sync::Arc;

    #[test]
    fn counts_only_after_the_notice_and_once_per_month() {
        let mut state = UsageStatsState::default();
        assert_eq!(due_ping(&state, "2027-01"), None);

        state.notice_shown = true;
        let first = due_ping(&state, "2027-01").unwrap();
        assert_eq!(
            serde_json::to_string(&first).unwrap(),
            r#"{"month":"2027-01","new":true}"#
        );

        state.install_counted = true;
        state.last_counted_month = Some("2027-01".into());
        assert_eq!(due_ping(&state, "2027-01"), None);
        assert!(!due_ping(&state, "2027-02").unwrap().new);

        state.enabled = false;
        assert_eq!(due_ping(&state, "2027-02"), None);
    }

    type Seen = Arc<Mutex<(Vec<String>, StatusCode)>>;

    #[tokio::test]
    async fn retries_after_a_failure_and_respects_the_switch() {
        let seen: Seen = Arc::new(Mutex::new((Vec::new(), StatusCode::SERVICE_UNAVAILABLE)));
        let app = Router::new()
            .route(
                "/ping",
                post(|State(seen): State<Seen>, body: String| async move {
                    let mut seen = seen.lock();
                    seen.0.push(body);
                    seen.1
                }),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/ping", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = std::env::temp_dir().join(format!("bt_us_{}", uuid::Uuid::new_v4().simple()));
        let ctrl = AppController::open_at(dir.join("backtext.db")).unwrap();

        ctrl.send_usage_ping_to(&url).await.unwrap();
        ctrl.set_usage_stats_enabled(false).unwrap();
        ctrl.send_usage_ping_to(&url).await.unwrap();
        assert!(seen.lock().0.is_empty());

        ctrl.set_usage_stats_enabled(true).unwrap();
        assert!(ctrl.send_usage_ping_to(&url).await.is_err());
        seen.lock().1 = StatusCode::NO_CONTENT;
        ctrl.send_usage_ping_to(&url).await.unwrap();
        ctrl.send_usage_ping_to(&url).await.unwrap();

        // One failed attempt, one success, nothing after that; both still say "new".
        let bodies = seen.lock().0.clone();
        assert_eq!(bodies.len(), 2);
        assert!(bodies.iter().all(|b| b.contains(r#""new":true"#)));
        assert!(
            ctrl.storage
                .get_usage_stats_state()
                .unwrap()
                .install_counted
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
