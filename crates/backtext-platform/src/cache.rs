use crate::traits::{ActiveWindowObservation, PermissionStatus};
use std::time::{Duration, Instant};

/// Cached static macOS permissions (`microphone_granted`, `calendar_granted`) so background
/// ticks never spawn a helper subprocess just to re-check TCC states that rarely change.
#[derive(Debug, Clone)]
pub struct CachedStaticPermissions {
    pub microphone_granted: bool,
    pub calendar_granted: bool,
    pub refreshed_at: Instant,
}

impl CachedStaticPermissions {
    pub fn is_fresh(&self, now: Instant, ttl: Duration) -> bool {
        now.saturating_duration_since(self.refreshed_at) < ttl
    }

    pub fn combine(
        &self,
        platform: &str,
        screen_capture_granted: bool,
        accessibility_granted: bool,
        idle_seconds: u64,
        screen_locked: bool,
    ) -> PermissionStatus {
        PermissionStatus {
            platform: platform.to_string(),
            screen_capture_granted,
            microphone_granted: self.microphone_granted,
            accessibility_granted,
            calendar_granted: self.calendar_granted,
            idle_seconds,
            screen_locked,
        }
    }
}

/// Steady-state cache for ambient active-window observations.
///
/// Whenever the frontmost `(pid, bundle_id, window_title)` is unchanged and either the user has
/// been idle (`idle_seconds >= idle_reuse_secs`) or the previous deep AX/AppleScript read is still
/// within `steady_refresh_interval`, reusing the cached observation avoids cold-spawning
/// `backtext-macos-sensor active-window`, traversing hundreds of AX nodes, and running `osascript`.
#[derive(Debug, Clone)]
pub struct ActiveWindowObservationCache {
    pub pid: i32,
    pub bundle_id: String,
    pub window_title: String,
    pub observation: ActiveWindowObservation,
    pub captured_at: Instant,
}

/// Lightweight in-process identity snapshot of the frontmost macOS window used to decide
/// whether a cached deep AX/AppleScript observation can be safely reused.
#[derive(Debug, Clone, Copy)]
pub struct FrontmostWindowProbe<'a> {
    pub now: Instant,
    pub pid: i32,
    pub bundle_id: &'a str,
    pub quick_title: &'a str,
    pub idle_seconds: u64,
}

impl ActiveWindowObservationCache {
    pub fn should_reuse(
        &self,
        probe: &FrontmostWindowProbe<'_>,
        steady_refresh_interval: Duration,
        idle_reuse_secs: u64,
    ) -> bool {
        if self.pid != probe.pid || !self.bundle_id.eq_ignore_ascii_case(probe.bundle_id) {
            return false;
        }
        let clean_title = probe.quick_title.trim();
        if clean_title.is_empty() || self.window_title.trim().is_empty() {
            // Without an in-process title we cannot tell if the user switched browser tabs;
            // only reuse while the user is genuinely idle.
            return probe.idle_seconds >= idle_reuse_secs.saturating_add(4);
        }
        if self.window_title.trim() != clean_title {
            return false;
        }
        if probe.idle_seconds >= idle_reuse_secs {
            return true;
        }
        probe.now.saturating_duration_since(self.captured_at) < steady_refresh_interval
    }
}

/// Returns `true` when the frontmost application is backtext itself and should skip
/// deep AX/AppleScript/subprocess inspection completely.
pub fn is_self_app_identity(bundle_id: &str, app_name: &str) -> bool {
    bundle_id.trim().eq_ignore_ascii_case("ai.backtext.desktop")
        || app_name.trim().eq_ignore_ascii_case("backtext")
}

/// Picks the app a dictation is meant for.
///
/// `frontmost` comes from the app's own main run loop and is always current. The long-lived
/// `dictation-daemon` has no run loop, so its `NSWorkspace.frontmostApplication` stays frozen at
/// the first app it ever saw; its answer is only a fallback.
pub fn resolve_dictation_target(
    frontmost: Option<(i32, String)>,
    reported_app: Option<String>,
    reported_pid: Option<i32>,
) -> (Option<String>, Option<i32>) {
    match frontmost {
        Some((pid, name)) if pid > 0 => {
            let name = name.trim().to_string();
            let name = if !name.is_empty() {
                Some(name)
            } else if reported_pid == Some(pid) {
                reported_app
            } else {
                None
            };
            (name, Some(pid))
        }
        _ => (reported_app, reported_pid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backtext_core::ExtractionMethod;

    fn sample_obs(pid: u32, bundle: &str, title: &str) -> ActiveWindowObservation {
        ActiveWindowObservation {
            window_id: pid,
            app_bundle_id: bundle.into(),
            app_name: "Chrome".into(),
            window_title: title.into(),
            browser_url: Some("https://example.com".into()),
            visible_text: "Sample content".into(),
            extraction_method: ExtractionMethod::Accessibility,
            dhash_u64: 0x1234,
            is_private_browsing: false,
            is_secure_field_focused: false,
            detected_screen_share_presenter: None,
            detected_active_speaker_tile: None,
        }
    }

    #[test]
    fn dictation_target_prefers_live_frontmost_over_stale_daemon_report() {
        let stale = || (Some("macshot".to_string()), Some(77));
        let (app, pid) = stale();
        assert_eq!(
            resolve_dictation_target(Some((42, "Claude".into())), app, pid),
            (Some("Claude".into()), Some(42))
        );
        let (app, pid) = stale();
        assert_eq!(
            resolve_dictation_target(Some((42, " ".into())), app, pid),
            (None, Some(42))
        );
        let (app, pid) = stale();
        assert_eq!(resolve_dictation_target(None, app, pid), stale());
    }

    #[test]
    fn static_permissions_cache_respects_ttl_and_live_fields() {
        let t0 = Instant::now();
        let cached = CachedStaticPermissions {
            microphone_granted: true,
            calendar_granted: false,
            refreshed_at: t0,
        };
        assert!(cached.is_fresh(t0 + Duration::from_secs(60), Duration::from_secs(300)));
        assert!(!cached.is_fresh(t0 + Duration::from_secs(300), Duration::from_secs(300)));

        let combined = cached.combine("macos", true, false, 42, true);
        assert_eq!(combined.platform, "macos");
        assert!(combined.screen_capture_granted);
        assert!(combined.microphone_granted);
        assert!(!combined.accessibility_granted);
        assert!(!combined.calendar_granted);
        assert_eq!(combined.idle_seconds, 42);
        assert!(combined.screen_locked);
    }

    #[test]
    fn active_window_cache_reuses_same_window_and_invalidates_on_switch_or_title_change() {
        let t0 = Instant::now();
        let cache = ActiveWindowObservationCache {
            pid: 500,
            bundle_id: "com.google.Chrome".into(),
            window_title: "Inbox — Outlook".into(),
            observation: sample_obs(500, "com.google.Chrome", "Inbox — Outlook"),
            captured_at: t0,
        };

        // Within steady refresh window -> reuse
        assert!(cache.should_reuse(
            &FrontmostWindowProbe {
                now: t0 + Duration::from_secs(8),
                pid: 500,
                bundle_id: "com.google.Chrome",
                quick_title: "Inbox — Outlook",
                idle_seconds: 0,
            },
            Duration::from_secs(16),
            8
        ));

        // Past steady refresh window while active -> refresh
        assert!(!cache.should_reuse(
            &FrontmostWindowProbe {
                now: t0 + Duration::from_secs(16),
                pid: 500,
                bundle_id: "com.google.Chrome",
                quick_title: "Inbox — Outlook",
                idle_seconds: 0,
            },
            Duration::from_secs(16),
            8
        ));

        // Past steady refresh window while user is idle >= 8s -> reuse without spawning
        assert!(cache.should_reuse(
            &FrontmostWindowProbe {
                now: t0 + Duration::from_secs(45),
                pid: 500,
                bundle_id: "com.google.Chrome",
                quick_title: "Inbox — Outlook",
                idle_seconds: 10,
            },
            Duration::from_secs(16),
            8
        ));

        // Tab/window title changed -> immediately refresh
        assert!(!cache.should_reuse(
            &FrontmostWindowProbe {
                now: t0 + Duration::from_secs(4),
                pid: 500,
                bundle_id: "com.google.Chrome",
                quick_title: "Calendar — Outlook",
                idle_seconds: 0,
            },
            Duration::from_secs(16),
            8
        ));

        // App PID changed -> immediately refresh
        assert!(!cache.should_reuse(
            &FrontmostWindowProbe {
                now: t0 + Duration::from_secs(4),
                pid: 501,
                bundle_id: "com.google.Chrome",
                quick_title: "Inbox — Outlook",
                idle_seconds: 20,
            },
            Duration::from_secs(16),
            8
        ));

        // Empty quick title -> only reuse when user is clearly idle (>= 12s)
        assert!(!cache.should_reuse(
            &FrontmostWindowProbe {
                now: t0 + Duration::from_secs(4),
                pid: 500,
                bundle_id: "com.google.Chrome",
                quick_title: "",
                idle_seconds: 0,
            },
            Duration::from_secs(16),
            8
        ));
        assert!(cache.should_reuse(
            &FrontmostWindowProbe {
                now: t0 + Duration::from_secs(4),
                pid: 500,
                bundle_id: "com.google.Chrome",
                quick_title: "",
                idle_seconds: 12,
            },
            Duration::from_secs(16),
            8
        ));
    }

    #[test]
    fn detects_self_app_identity_case_insensitively() {
        assert!(is_self_app_identity("ai.backtext.desktop", "Anything"));
        assert!(is_self_app_identity("com.unknown", "Backtext"));
        assert!(!is_self_app_identity("com.google.Chrome", "Google Chrome"));
    }
}
