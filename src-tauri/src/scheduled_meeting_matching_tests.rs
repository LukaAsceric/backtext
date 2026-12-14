//! Regression tests for attaching auto-started recordings to scheduled meetings (v1.8.2 strict
//! date & time matching): `AppController::find_matching_scheduled_meeting` and the daemon's merge
//! of stored scheduled meetings into the calendar events fed to the meeting detector.

use crate::controller::AppController;
use crate::daemon_loop::merge_scheduled_meetings_into_calendar_events;
use backtext_core::*;
use backtext_platform::CalendarMeetingEvent;
use chrono::{DateTime, Duration, Utc};

struct TempController {
    ctrl: AppController,
    dir: std::path::PathBuf,
}

impl Drop for TempController {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_controller() -> TempController {
    let dir = std::env::temp_dir().join(format!(
        "bt_sched_regress_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    TempController {
        ctrl: AppController::open_at(dir.join("backtext.db")).unwrap(),
        dir,
    }
}

fn schedule(
    ctrl: &AppController,
    event_id: &str,
    title: &str,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
) -> Meeting {
    ctrl.storage
        .upsert_calendar_event_meeting(
            event_id,
            title,
            starts_at,
            ends_at,
            "Microsoft Teams (Kalender)",
            &[],
        )
        .unwrap();
    ctrl.storage
        .list_meetings()
        .unwrap()
        .into_iter()
        .find(|m| m.calendar_event_id.as_deref() == Some(event_id))
        .unwrap()
}

// -----------------------------------------------------------------------------
// AppController::find_matching_scheduled_meeting
// -----------------------------------------------------------------------------

#[test]
fn matching_calendar_event_id_wins_over_title_and_closer_start() {
    let t = temp_controller();
    let now = Utc::now();
    schedule(
        &t.ctrl,
        "evt_a",
        "Weekly Sync",
        now,
        Some(now + Duration::minutes(30)),
    );
    schedule(
        &t.ctrl,
        "evt_b",
        "Kundentermin",
        now + Duration::minutes(8),
        Some(now + Duration::minutes(38)),
    );

    let m = t
        .ctrl
        .find_matching_scheduled_meeting(now, Some("evt_b"), Some("Weekly Sync"))
        .unwrap();
    assert_eq!(m.calendar_event_id.as_deref(), Some("evt_b"));
}

#[test]
fn title_containment_wins_over_closer_start_without_calendar_id() {
    let t = temp_controller();
    let now = Utc::now();
    schedule(
        &t.ctrl,
        "evt_standup",
        "Standup",
        now + Duration::minutes(1),
        Some(now + Duration::minutes(16)),
    );
    schedule(
        &t.ctrl,
        "evt_kunde",
        "Kundentermin Alpha",
        now - Duration::minutes(12),
        Some(now + Duration::minutes(48)),
    );

    let m = t
        .ctrl
        .find_matching_scheduled_meeting(now, None, Some("Kundentermin Alpha | Microsoft Teams"))
        .unwrap();
    assert_eq!(m.calendar_event_id.as_deref(), Some("evt_kunde"));

    // Without a usable title hint the closest start wins.
    let m = t
        .ctrl
        .find_matching_scheduled_meeting(now, Some("  "), Some("Microsoft Teams"))
        .unwrap();
    assert_eq!(m.calendar_event_id.as_deref(), Some("evt_standup"));
}

#[test]
fn already_recorded_or_started_meetings_are_never_reused() {
    let t = temp_controller();
    let now = Utc::now();

    // Has transcript segments already.
    let recorded = schedule(
        &t.ctrl,
        "evt_recorded",
        "Weekly Sync",
        now,
        Some(now + Duration::minutes(30)),
    );
    t.ctrl
        .storage
        .insert_transcript_segment(&TranscriptSegment {
            id: "seg_1".into(),
            meeting_id: recorded.id.clone(),
            speaker_label: "SELF".into(),
            speaker_name: "Ich".into(),
            person_id: None,
            channel: AudioChannel::Microphone,
            start_ms: 0,
            end_ms: 1_000,
            text: "Hallo zusammen".into(),
            confidence: 0.9,
        })
        .unwrap();

    // Status already moved past Scheduled.
    let mut live = schedule(
        &t.ctrl,
        "evt_live",
        "Weekly Sync",
        now + Duration::minutes(2),
        Some(now + Duration::minutes(32)),
    );
    live.status = MeetingStatus::Live;
    t.ctrl.storage.save_meeting(&live).unwrap();

    assert!(t
        .ctrl
        .find_matching_scheduled_meeting(now, Some("evt_recorded"), Some("Weekly Sync"))
        .is_none());
    assert!(t
        .ctrl
        .find_matching_scheduled_meeting(now, Some("evt_live"), Some("Weekly Sync"))
        .is_none());
}

#[test]
fn all_day_blockers_are_skipped_and_missing_end_defaults_to_one_hour() {
    let t = temp_controller();
    let now = Utc::now();
    schedule(
        &t.ctrl,
        "evt_homeoffice",
        "Homeoffice",
        now - Duration::minutes(3),
        Some(now + Duration::hours(8)),
    );
    assert!(t
        .ctrl
        .find_matching_scheduled_meeting(now, Some("evt_homeoffice"), Some("Homeoffice"))
        .is_none());

    schedule(
        &t.ctrl,
        "evt_open_end",
        "Jour fixe",
        now - Duration::minutes(5),
        None,
    );
    let m = t
        .ctrl
        .find_matching_scheduled_meeting(now, None, None)
        .unwrap();
    assert_eq!(m.calendar_event_id.as_deref(), Some("evt_open_end"));
}

// -----------------------------------------------------------------------------
// daemon_loop::merge_scheduled_meetings_into_calendar_events
// -----------------------------------------------------------------------------

#[test]
fn merge_adds_only_unrecorded_scheduled_meetings_without_duplicates() {
    let t = temp_controller();
    let now = Utc::now();
    let base = schedule(
        &t.ctrl,
        "evt_dup",
        "Aus Speicher",
        now,
        Some(now + Duration::minutes(30)),
    );

    let mut recorded = base.clone();
    recorded.id = "mtg_recorded".into();
    recorded.calendar_event_id = Some("evt_recorded".into());
    recorded.transcript_count = 3;

    let mut completed = base.clone();
    completed.id = "mtg_completed".into();
    completed.calendar_event_id = Some("evt_completed".into());
    completed.status = MeetingStatus::Completed;

    let mut no_cal_id = base.clone();
    no_cal_id.id = "mtg_manual".into();
    no_cal_id.calendar_event_id = None;
    no_cal_id.title = "Manuell geplant".into();
    no_cal_id.started_at = now + Duration::minutes(5);
    no_cal_id.ended_at = None;

    let eventkit = CalendarMeetingEvent {
        event_id: "evt_dup".into(),
        title: "Aus EventKit".into(),
        starts_at: now,
        ends_at: now + Duration::minutes(30),
        conference_url: Some("https://teams.example/join".into()),
        attendees: vec![],
        description: None,
        location: None,
    };
    let mut events = vec![eventkit];

    merge_scheduled_meetings_into_calendar_events(
        &mut events,
        vec![base, recorded, completed, no_cal_id],
    );

    let ids: Vec<&str> = events.iter().map(|e| e.event_id.as_str()).collect();
    assert_eq!(ids, vec!["evt_dup", "scheduled::mtg_manual"]);
    // The live EventKit entry is kept as-is, not replaced by the stored copy.
    assert_eq!(events[0].title, "Aus EventKit");
    assert!(events[0].conference_url.is_some());
    // Missing end time becomes a one-hour meeting.
    assert_eq!(events[1].title, "Manuell geplant");
    assert_eq!(
        events[1].ends_at - events[1].starts_at,
        Duration::minutes(60)
    );
}
