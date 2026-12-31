//! Regression tests for automatic meeting-end detection and strict calendar matching.
//!
//! These pin down the behaviour fixed in v1.8.2:
//! - recordings must end once the call app goes away, even when the screen is locked / the
//!   user is idle (auto-start disabled) or another app keeps the microphone open;
//! - auto-started recordings may only attach to a calendar event whose start time lies within
//!   `[-10 min, +15 min]` of now, that is still running and that is not an all-day / >6h blocker.

use super::*;
use chrono::{Duration, TimeZone};

fn fixed_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap()
}

fn event(id: &str, title: &str, start: DateTime<Utc>, end: DateTime<Utc>) -> CalendarMeetingEvent {
    CalendarMeetingEvent {
        event_id: id.into(),
        title: title.into(),
        starts_at: start,
        ends_at: end,
        conference_url: None,
        attendees: vec![],
        description: None,
        location: None,
    }
}

fn signal(
    mic: bool,
    app: Option<&str>,
    title: Option<&str>,
    call_controls: bool,
) -> AudioEnvironmentSignal {
    AudioEnvironmentSignal {
        microphone_in_use: mic,
        system_audio_active: mic,
        detected_meeting_app: app.map(str::to_string),
        detected_meeting_title: title.map(str::to_string),
        has_call_controls_ui: call_controls,
    }
}

fn teams_call() -> AudioEnvironmentSignal {
    signal(true, Some("Microsoft Teams"), Some("Microsoft Teams"), true)
}

fn quiet() -> AudioEnvironmentSignal {
    signal(false, None, None, false)
}

/// Drives a fresh detector through Candidate -> StartMeeting with a Teams signal and marks it active.
fn detector_with_active_teams_call(t0: DateTime<Utc>) -> MeetingDetector {
    let mut det = MeetingDetector::default();
    assert!(matches!(
        det.evaluate_tick(t0, &teams_call(), &[], true),
        DetectorTransition::CandidateDetected { .. }
    ));
    assert!(matches!(
        det.evaluate_tick(t0 + Duration::seconds(3), &teams_call(), &[], true),
        DetectorTransition::StartMeeting { .. }
    ));
    det.mark_active("mtg".into(), t0 + Duration::seconds(3));
    det
}

// -----------------------------------------------------------------------------
// scheduled_meeting_matches_time
// -----------------------------------------------------------------------------

#[test]
fn time_window_boundaries_are_inclusive_and_strict() {
    let now = fixed_now();
    let thirty_min = |start: DateTime<Utc>| Some(start + Duration::minutes(30));

    // Exactly 10 min before start: allowed. One second earlier: rejected.
    let s = now + Duration::minutes(10);
    assert!(scheduled_meeting_matches_time(now, s, thirty_min(s)));
    let s = now + Duration::minutes(10) + Duration::seconds(1);
    assert!(!scheduled_meeting_matches_time(now, s, thirty_min(s)));

    // Exactly 15 min after start: allowed. One second later: rejected.
    let s = now - Duration::minutes(15);
    assert!(scheduled_meeting_matches_time(now, s, thirty_min(s)));
    let s = now - Duration::minutes(15) - Duration::seconds(1);
    assert!(!scheduled_meeting_matches_time(now, s, thirty_min(s)));

    // Exactly at start.
    assert!(scheduled_meeting_matches_time(now, now, thirty_min(now)));
}

#[test]
fn time_window_rejects_meetings_that_have_ended() {
    let now = fixed_now();
    let start = now - Duration::minutes(5);
    // `ends_at == now` counts as ended.
    assert!(!scheduled_meeting_matches_time(now, start, Some(now)));
    // Still running by one second.
    assert!(scheduled_meeting_matches_time(
        now,
        start,
        Some(now + Duration::seconds(1))
    ));
}

#[test]
fn time_window_missing_end_is_treated_as_one_hour_meeting() {
    let now = fixed_now();
    assert!(scheduled_meeting_matches_time(
        now,
        now - Duration::minutes(10),
        None
    ));
    assert!(scheduled_meeting_matches_time(
        now,
        now + Duration::minutes(5),
        None
    ));
    // Missing end does not widen the start tolerance.
    assert!(!scheduled_meeting_matches_time(
        now,
        now - Duration::minutes(20),
        None
    ));
}

#[test]
fn time_window_rejects_blockers_and_invalid_durations() {
    let now = fixed_now();
    let start = now - Duration::minutes(5);

    // Exactly 6h is still a (long) meeting; anything longer is a blocker.
    assert!(scheduled_meeting_matches_time(
        now,
        start,
        Some(start + Duration::hours(6))
    ));
    assert!(!scheduled_meeting_matches_time(
        now,
        start,
        Some(start + Duration::hours(6) + Duration::seconds(1))
    ));
    // All-day event.
    assert!(!scheduled_meeting_matches_time(
        now,
        start,
        Some(start + Duration::hours(24))
    ));
    // Zero-length and inverted events.
    assert!(!scheduled_meeting_matches_time(now, now, Some(now)));
    assert!(!scheduled_meeting_matches_time(
        now,
        now,
        Some(now - Duration::minutes(30))
    ));
}

#[test]
fn time_window_rejects_same_clock_time_on_other_days() {
    let now = fixed_now();
    for days in [-7, -1, 1, 7] {
        let start = now + Duration::days(days);
        assert!(
            !scheduled_meeting_matches_time(now, start, Some(start + Duration::minutes(30))),
            "event {days} day(s) away must not match"
        );
    }
}

// -----------------------------------------------------------------------------
// title_has_meaningful_overlap
// -----------------------------------------------------------------------------

#[test]
fn title_overlap_ignores_app_names_and_short_tokens() {
    // Only conferencing noise words: never a meaningful overlap.
    assert!(!title_has_meaningful_overlap(
        "Microsoft Teams",
        "Microsoft Teams Besprechung"
    ));
    assert!(!title_has_meaningful_overlap("Zoom Meeting", "Zoom Call"));
    assert!(!title_has_meaningful_overlap("", "Sprint Review"));
    // Tokens shorter than 3 chars are ignored.
    assert!(!title_has_meaningful_overlap("QA | Zoom", "QA Review"));

    // Real overlap, case-insensitive and through separators.
    assert!(title_has_meaningful_overlap(
        "Quick Check | Microsoft Teams",
        "quick check"
    ));
    assert!(title_has_meaningful_overlap("Übergabe Kunde", "Übergabe"));
}

// -----------------------------------------------------------------------------
// select_best_matching_calendar_event
// -----------------------------------------------------------------------------

#[test]
fn best_match_is_none_without_events_in_window() {
    let now = fixed_now();
    assert!(select_best_matching_calendar_event(now, &[], Some("Weekly Sync")).is_none());

    let events = vec![
        event(
            "evt_tomorrow",
            "Weekly Sync",
            now + Duration::days(1),
            now + Duration::days(1) + Duration::minutes(30),
        ),
        event(
            "evt_ended",
            "Weekly Sync",
            now - Duration::minutes(40),
            now - Duration::minutes(10),
        ),
        event(
            "evt_blocker",
            "Weekly Sync Fokuszeit",
            now - Duration::minutes(2),
            now + Duration::hours(8),
        ),
    ];
    // Even an exact title match must not pull in out-of-window events.
    assert!(select_best_matching_calendar_event(now, &events, Some("Weekly Sync")).is_none());
}

#[test]
fn best_match_prefers_title_overlap_over_closer_start() {
    let now = fixed_now();
    let events = vec![
        event(
            "evt_close",
            "Sprint Review",
            now,
            now + Duration::minutes(30),
        ),
        event(
            "evt_title",
            "Kunde Müller Abstimmung",
            now + Duration::minutes(9),
            now + Duration::minutes(39),
        ),
    ];
    let best = select_best_matching_calendar_event(now, &events, Some("Müller | Microsoft Teams"))
        .unwrap();
    assert_eq!(best.event_id, "evt_title");
}

#[test]
fn best_match_falls_back_to_closest_start_by_absolute_distance() {
    let now = fixed_now();
    let events = vec![
        event(
            "evt_started_4m_ago",
            "A",
            now - Duration::minutes(4),
            now + Duration::minutes(26),
        ),
        event(
            "evt_starts_in_2m",
            "B",
            now + Duration::minutes(2),
            now + Duration::minutes(32),
        ),
        event(
            "evt_started_12m_ago",
            "C",
            now - Duration::minutes(12),
            now + Duration::minutes(18),
        ),
    ];
    for hint in [
        None,
        Some(""),
        Some("Microsoft Teams"),
        Some("unrelated words"),
    ] {
        let best = select_best_matching_calendar_event(now, &events, hint).unwrap();
        assert_eq!(best.event_id, "evt_starts_in_2m", "hint {hint:?}");
    }
}

// -----------------------------------------------------------------------------
// MeetingDetector: calendar attachment on auto-start
// -----------------------------------------------------------------------------

#[test]
fn auto_start_attaches_calendar_event_inside_window() {
    let now = fixed_now();
    let events = vec![event(
        "evt_review",
        "Sprint Review",
        now + Duration::minutes(5),
        now + Duration::minutes(50),
    )];
    let mut det = MeetingDetector::default();
    det.evaluate_tick(now, &teams_call(), &events, true);
    match det.evaluate_tick(now + Duration::seconds(3), &teams_call(), &events, true) {
        DetectorTransition::StartMeeting {
            title,
            calendar_event_id,
            app,
            ..
        } => {
            assert_eq!(title, "Sprint Review");
            assert_eq!(calendar_event_id.as_deref(), Some("evt_review"));
            assert_eq!(app, "Microsoft Teams");
        }
        other => panic!("expected StartMeeting, got {other:?}"),
    }
}

#[test]
fn auto_start_ignores_out_of_window_events_and_keeps_detected_title() {
    let now = fixed_now();
    let events = vec![
        // Same clock time tomorrow.
        event(
            "evt_tomorrow",
            "Weekly Sync",
            now + Duration::days(1),
            now + Duration::days(1) + Duration::minutes(30),
        ),
        // All-day "Homeoffice" blocker whose start is inside the tolerance window.
        event(
            "evt_homeoffice",
            "Homeoffice",
            now - Duration::minutes(2),
            now + Duration::hours(8),
        ),
        // Starts in 30 minutes: too early.
        event(
            "evt_later",
            "Weekly Sync",
            now + Duration::minutes(30),
            now + Duration::minutes(60),
        ),
    ];
    let sig = signal(true, Some("Zoom"), Some("Kundencall Alpha"), false);
    let mut det = MeetingDetector::default();
    det.evaluate_tick(now, &sig, &events, true);
    match det.evaluate_tick(now + Duration::seconds(3), &sig, &events, true) {
        DetectorTransition::StartMeeting {
            title,
            calendar_event_id,
            ..
        } => {
            assert_eq!(title, "Kundencall Alpha");
            assert_eq!(calendar_event_id, None);
        }
        other => panic!("expected StartMeeting, got {other:?}"),
    }
}

#[test]
fn calendar_event_alone_never_starts_a_recording() {
    let now = fixed_now();
    let events = vec![event("evt", "Standup", now, now + Duration::minutes(15))];
    let mut det = MeetingDetector::default();
    for s in 0..10 {
        assert_eq!(
            det.evaluate_tick(now + Duration::seconds(s), &quiet(), &events, true),
            DetectorTransition::None
        );
    }
    assert_eq!(det.phase, DetectorPhase::Idle);
}

// -----------------------------------------------------------------------------
// MeetingDetector: meeting-end detection
// -----------------------------------------------------------------------------

#[test]
fn end_detection_runs_even_when_auto_start_is_disabled() {
    // The daemon passes `auto_record = false` while the screen is locked. Before v1.8.2 the whole
    // detector was skipped when locked/idle, so recordings ran on after the call ended.
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);

    let hang_up = t0 + Duration::seconds(60);
    assert_eq!(
        det.evaluate_tick(hang_up, &quiet(), &[], false),
        DetectorTransition::None
    );
    assert!(matches!(det.phase, DetectorPhase::GraceCooldown { .. }));
    assert_eq!(
        det.evaluate_tick(hang_up + Duration::seconds(30), &quiet(), &[], false),
        DetectorTransition::EndMeeting {
            meeting_id: "mtg".into()
        }
    );
}

#[test]
fn grace_cooldown_ends_exactly_at_threshold() {
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);
    let quiet_since = t0 + Duration::seconds(60);

    det.evaluate_tick(quiet_since, &quiet(), &[], true);
    assert_eq!(
        det.evaluate_tick(quiet_since + Duration::seconds(29), &quiet(), &[], true),
        DetectorTransition::None
    );
    assert_eq!(
        det.evaluate_tick(quiet_since + Duration::seconds(30), &quiet(), &[], true),
        DetectorTransition::EndMeeting {
            meeting_id: "mtg".into()
        }
    );
}

#[test]
fn reconnect_during_grace_resets_the_cooldown_clock() {
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);

    let drop1 = t0 + Duration::seconds(60);
    det.evaluate_tick(drop1, &quiet(), &[], true);
    // Teams reconnects 20s later.
    det.evaluate_tick(drop1 + Duration::seconds(20), &teams_call(), &[], true);
    assert!(matches!(det.phase, DetectorPhase::Active { .. }));

    // Second drop: the 30s grace counts from the new quiet moment, not the first one.
    let drop2 = drop1 + Duration::seconds(24);
    det.evaluate_tick(drop2, &quiet(), &[], true);
    assert_eq!(
        det.evaluate_tick(drop2 + Duration::seconds(20), &quiet(), &[], true),
        DetectorTransition::None
    );
    assert_eq!(
        det.evaluate_tick(drop2 + Duration::seconds(30), &quiet(), &[], true),
        DetectorTransition::EndMeeting {
            meeting_id: "mtg".into()
        }
    );
}

#[test]
fn call_controls_with_mic_keep_meeting_alive_without_app_name() {
    // Once a meeting app was seen, a mic-only signal is not enough to keep recording (another app
    // may hold the mic), but mic + visible call controls is.
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);
    let controls_only = signal(true, None, None, true);
    for s in [10, 40, 80, 120] {
        assert_eq!(
            det.evaluate_tick(t0 + Duration::seconds(s), &controls_only, &[], true),
            DetectorTransition::None
        );
        assert!(
            matches!(det.phase, DetectorPhase::Active { .. }),
            "at +{s}s"
        );
    }
}

#[test]
fn mic_held_by_another_app_does_not_block_end_after_app_seen() {
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);
    let other_app_mic = signal(true, None, None, false);

    let hang_up = t0 + Duration::seconds(60);
    det.evaluate_tick(hang_up, &other_app_mic, &[], true);
    assert!(matches!(det.phase, DetectorPhase::GraceCooldown { .. }));
    assert_eq!(
        det.evaluate_tick(hang_up + Duration::seconds(30), &other_app_mic, &[], true),
        DetectorTransition::EndMeeting {
            meeting_id: "mtg".into()
        }
    );
}

#[test]
fn end_resets_state_so_next_call_starts_cleanly() {
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);
    let hang_up = t0 + Duration::seconds(60);
    det.evaluate_tick(hang_up, &quiet(), &[], true);
    assert!(matches!(
        det.evaluate_tick(hang_up + Duration::seconds(30), &quiet(), &[], true),
        DetectorTransition::EndMeeting { .. }
    ));
    assert_eq!(det.phase, DetectorPhase::Idle);
    assert!(!det.auto_end_armed);
    assert!(!det.observed_meeting_app);

    // A new call is detected again from Idle.
    let next = hang_up + Duration::seconds(120);
    assert!(matches!(
        det.evaluate_tick(next, &teams_call(), &[], true),
        DetectorTransition::CandidateDetected { .. }
    ));
}

/// Regression: a manual stop only held for 90 s, after which the same call was recorded again.
#[test]
fn declined_call_is_never_recorded_again_while_it_is_running() {
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);
    let stop = t0 + Duration::seconds(30);
    det.mark_call_declined();
    assert!(!det.observed_meeting_app);
    assert!(!det.auto_end_armed);

    for secs in (4..=2 * 3600).step_by(4) {
        assert_eq!(
            det.evaluate_tick(stop + Duration::seconds(secs), &teams_call(), &[], true),
            DetectorTransition::None,
            "restarted {secs}s after the user declined"
        );
        assert_eq!(det.phase, DetectorPhase::Idle);
    }
}

#[test]
fn next_call_is_detected_after_declined_call_ended() {
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);
    det.mark_call_declined();

    // A dropout shorter than the grace period is still the declined call.
    let drop = t0 + Duration::seconds(60);
    det.evaluate_tick(drop, &quiet(), &[], true);
    det.evaluate_tick(drop + Duration::seconds(29), &quiet(), &[], true);
    for secs in [30, 40] {
        assert_eq!(
            det.evaluate_tick(drop + Duration::seconds(secs), &teams_call(), &[], true),
            DetectorTransition::None
        );
    }

    // Another app that merely keeps the microphone open does not prolong the declined call.
    let mic_only = signal(true, None, None, false);
    let hang_up = t0 + Duration::seconds(300);
    det.evaluate_tick(hang_up, &mic_only, &[], true);
    det.evaluate_tick(hang_up + Duration::seconds(30), &mic_only, &[], true);
    assert!(matches!(
        det.evaluate_tick(hang_up + Duration::seconds(34), &teams_call(), &[], true),
        DetectorTransition::CandidateDetected { .. }
    ));
}

#[test]
fn manual_start_lifts_the_declined_state() {
    let t0 = fixed_now();
    let mut det = detector_with_active_teams_call(t0);
    det.mark_call_declined();
    det.mark_active("mtg_manual".into(), t0 + Duration::seconds(40));
    assert!(det.declined_call.is_none());
}

#[test]
fn manual_meeting_without_call_is_never_auto_ended() {
    let t0 = fixed_now();
    let mut det = MeetingDetector::default();
    det.mark_active("mtg_manual".into(), t0);
    for m in [1, 10, 60, 180] {
        assert_eq!(
            det.evaluate_tick(t0 + Duration::minutes(m), &quiet(), &[], false),
            DetectorTransition::None
        );
    }
    assert!(matches!(det.phase, DetectorPhase::Active { .. }));
}
