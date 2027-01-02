//! Time logic for recipes that run on a schedule. Everything here is pure; the time zone
//! comes in with `now`.

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// A missed run is still caught up this long after its planned moment.
pub const SCHEDULE_CATCH_UP_HOURS: i64 = 4;
pub const MAX_RECIPE_SCHEDULES: usize = 20;

pub const SCHEDULE_STATUS_OK: &str = "ok";
pub const SCHEDULE_STATUS_ERROR: &str = "error";
pub const SCHEDULE_STATUS_RUNNING: &str = "running";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecipeSchedule {
    pub id: String,
    pub recipe_id: String,
    /// Local time of day, `HH:MM`.
    pub time: String,
    /// 1 = Monday … 7 = Sunday.
    pub weekdays: Vec<u8>,
    pub enabled: bool,
    /// Runs planned before this moment never start; reset when the plan changes.
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub last_run_at: Option<DateTime<Utc>>,
    /// "ok" | "error" | "running"
    #[serde(default)]
    pub last_status: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_thread_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RecipeScheduleInput {
    #[serde(default)]
    pub id: Option<String>,
    pub recipe_id: String,
    pub time: String,
    pub weekdays: Vec<u8>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipeScheduleView {
    #[serde(flatten)]
    pub schedule: RecipeSchedule,
    pub next_run_at: Option<DateTime<Utc>>,
}

/// Strict `HH:MM`.
pub fn parse_schedule_time(time: &str) -> Option<NaiveTime> {
    let (h, m) = time.split_once(':')?;
    let two_digits = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !two_digits(h) || !two_digits(m) {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}

/// The planned moment on one calendar day, if that day is selected. A time skipped by a
/// DST change moves to the next valid minute; a repeated time counts once (the earlier one).
fn planned_on<Tz: TimeZone>(
    s: &RecipeSchedule,
    date: NaiveDate,
    time: NaiveTime,
    tz: &Tz,
) -> Option<DateTime<Tz>> {
    let weekday = date.weekday().number_from_monday() as u8;
    if !s.weekdays.contains(&weekday) {
        return None;
    }
    let local = date.and_time(time);
    // No DST gap is longer than a few hours.
    (0..=180).find_map(|minutes| {
        match tz.from_local_datetime(&(local + Duration::minutes(minutes))) {
            LocalResult::Single(moment) => Some(moment),
            LocalResult::Ambiguous(a, b) => Some(a.min(b)),
            LocalResult::None => None,
        }
    })
}

/// The most recent planned moment at or before `now`.
pub fn latest_planned_moment<Tz: TimeZone>(
    s: &RecipeSchedule,
    now: DateTime<Tz>,
) -> Option<DateTime<Tz>> {
    let time = parse_schedule_time(&s.time)?;
    let (tz, today) = (now.timezone(), now.date_naive());
    (0..=7)
        .filter_map(|days| planned_on(s, today - Duration::days(days), time, &tz))
        .find(|moment| *moment <= now)
}

/// The first planned moment after `now`.
pub fn next_planned_moment<Tz: TimeZone>(
    s: &RecipeSchedule,
    now: DateTime<Tz>,
) -> Option<DateTime<Tz>> {
    let time = parse_schedule_time(&s.time)?;
    let (tz, today) = (now.timezone(), now.date_naive());
    (0..=7)
        .filter_map(|days| planned_on(s, today + Duration::days(days), time, &tz))
        .find(|moment| *moment > now)
}

/// Due: the latest planned moment is recent enough to catch up and newer than both the last
/// run and the last change of the plan.
pub fn is_schedule_due<Tz: TimeZone>(s: &RecipeSchedule, now: DateTime<Tz>) -> bool {
    if !s.enabled {
        return false;
    }
    let Some(moment) = latest_planned_moment(s, now.clone()) else {
        return false;
    };
    let moment = moment.with_timezone(&Utc);
    now.with_timezone(&Utc) - moment <= Duration::hours(SCHEDULE_CATCH_UP_HOURS)
        && moment > s.created_at
        && s.last_run_at.is_none_or(|last| moment > last)
}

/// First `max_chars` characters of a Markdown answer as one line of plain text.
pub fn notification_excerpt(markdown: &str, max_chars: usize) -> String {
    let mut words: Vec<String> = Vec::new();
    for line in markdown.lines() {
        let line = line.trim_start_matches(|c: char| c == '#' || c == '>' || c.is_whitespace());
        // Table rules and horizontal lines carry no text.
        if line
            .chars()
            .all(|c| matches!(c, '-' | '|' | ':' | '=' | '_') || c.is_whitespace())
        {
            continue;
        }
        let line = line.strip_prefix("- ").unwrap_or(line);
        words.extend(
            strip_link_targets(line)
                .replace(['*', '`', '~', '[', ']'], "")
                .replace('|', " ")
                .split_whitespace()
                .map(str::to_string),
        );
        if words.iter().map(String::len).sum::<usize>() > max_chars * 4 {
            break;
        }
    }
    words.join(" ").chars().take(max_chars).collect()
}

/// `[text](target)` keeps only `[text]`.
fn strip_link_targets(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find("](") {
        let Some(len) = rest[start + 2..].find(')') else {
            break;
        };
        out.push_str(&rest[..=start]);
        rest = &rest[start + 3 + len..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, NaiveDateTime, Offset};

    fn tz() -> FixedOffset {
        FixedOffset::east_opt(3600).unwrap()
    }

    /// `2027-01-04` is a Monday.
    fn at(day: u32, h: u32, m: u32, s: u32) -> DateTime<FixedOffset> {
        tz().with_ymd_and_hms(2027, 1, day, h, m, s).unwrap()
    }

    fn schedule(time: &str, weekdays: &[u8]) -> RecipeSchedule {
        RecipeSchedule {
            id: "s1".into(),
            recipe_id: "r1".into(),
            time: time.into(),
            weekdays: weekdays.to_vec(),
            enabled: true,
            created_at: at(1, 0, 0, 0).with_timezone(&Utc),
            last_run_at: None,
            last_status: None,
            last_error: None,
            last_thread_id: None,
        }
    }

    #[test]
    fn weekday_morning_schedule_is_due_once_and_catches_up_for_four_hours() {
        let mut s = schedule("08:00", &[1, 2, 3, 4, 5]);
        assert!(is_schedule_due(&s, at(4, 8, 0, 10)));
        assert!(!is_schedule_due(&s, at(4, 7, 59, 0)));
        assert!(is_schedule_due(&s, at(4, 11, 59, 0)));
        assert!(!is_schedule_due(&s, at(4, 12, 1, 0)));
        assert!(!is_schedule_due(&s, at(9, 8, 0, 10)), "Saturday");
        s.last_run_at = Some(at(4, 8, 0, 5).with_timezone(&Utc));
        assert!(!is_schedule_due(&s, at(4, 8, 0, 40)));
        assert!(is_schedule_due(&s, at(5, 8, 0, 10)));
        s.enabled = false;
        assert!(!is_schedule_due(&s, at(6, 8, 0, 10)));
    }

    #[test]
    fn a_moment_before_creation_never_runs() {
        let mut s = schedule("08:00", &[1, 2, 3, 4, 5]);
        s.created_at = at(4, 9, 0, 0).with_timezone(&Utc);
        assert!(!is_schedule_due(&s, at(4, 9, 0, 30)));
        assert!(is_schedule_due(&s, at(5, 8, 0, 30)));
    }

    #[test]
    fn catch_up_window_crosses_midnight_into_an_unselected_day() {
        let s = schedule("23:30", &[1]);
        assert!(is_schedule_due(&s, at(5, 1, 0, 0)));
        assert!(!is_schedule_due(&s, at(5, 3, 31, 0)));
    }

    #[test]
    fn next_moment_skips_unselected_days() {
        let s = schedule("08:00", &[1, 5]);
        assert_eq!(
            next_planned_moment(&s, at(4, 8, 0, 0)),
            Some(at(8, 8, 0, 0))
        );
        assert_eq!(
            next_planned_moment(&s, at(4, 7, 0, 0)),
            Some(at(4, 8, 0, 0))
        );
        // Only one weekday: a full week ahead and back.
        let s = schedule("08:00", &[1]);
        assert_eq!(
            next_planned_moment(&s, at(4, 8, 0, 0)),
            Some(at(11, 8, 0, 0))
        );
        assert_eq!(
            latest_planned_moment(&s, at(11, 7, 0, 0)),
            Some(at(4, 8, 0, 0))
        );
    }

    #[test]
    fn unusable_plans_have_no_moment() {
        for s in [
            schedule("24:00", &[1]),
            schedule("8", &[1]),
            schedule("8:00", &[1]),
            schedule("08:60", &[1]),
            schedule("+8:00", &[1]),
            schedule("08:00", &[]),
        ] {
            assert_eq!(latest_planned_moment(&s, at(4, 9, 0, 0)), None, "{s:?}");
            assert_eq!(next_planned_moment(&s, at(4, 9, 0, 0)), None, "{s:?}");
        }
    }

    /// A zone at +01:00 that jumps to +02:00 on 2027-03-28 02:00 local and back on
    /// 2027-10-31 03:00 local.
    #[derive(Clone, Copy, Debug)]
    struct DstZone;

    #[derive(Clone, Copy, Debug)]
    struct DstOffset(FixedOffset);

    impl Offset for DstOffset {
        fn fix(&self) -> FixedOffset {
            self.0
        }
    }

    impl DstZone {
        fn winter() -> DstOffset {
            DstOffset(FixedOffset::east_opt(3600).unwrap())
        }
        fn summer() -> DstOffset {
            DstOffset(FixedOffset::east_opt(7200).unwrap())
        }
        fn naive(month: u32, day: u32, h: u32) -> NaiveDateTime {
            NaiveDate::from_ymd_opt(2027, month, day)
                .unwrap()
                .and_hms_opt(h, 0, 0)
                .unwrap()
        }
    }

    impl TimeZone for DstZone {
        type Offset = DstOffset;
        fn from_offset(_: &DstOffset) -> Self {
            DstZone
        }
        fn offset_from_local_date(&self, d: &NaiveDate) -> LocalResult<DstOffset> {
            self.offset_from_local_datetime(&d.and_time(NaiveTime::MIN))
        }
        fn offset_from_local_datetime(&self, l: &NaiveDateTime) -> LocalResult<DstOffset> {
            if *l >= Self::naive(3, 28, 2) && *l < Self::naive(3, 28, 3) {
                LocalResult::None
            } else if *l >= Self::naive(10, 31, 2) && *l < Self::naive(10, 31, 3) {
                LocalResult::Ambiguous(Self::summer(), Self::winter())
            } else if *l >= Self::naive(3, 28, 3) && *l < Self::naive(10, 31, 2) {
                LocalResult::Single(Self::summer())
            } else {
                LocalResult::Single(Self::winter())
            }
        }
        fn offset_from_utc_date(&self, d: &NaiveDate) -> DstOffset {
            self.offset_from_utc_datetime(&d.and_time(NaiveTime::MIN))
        }
        fn offset_from_utc_datetime(&self, u: &NaiveDateTime) -> DstOffset {
            if *u >= Self::naive(3, 28, 1) && *u < Self::naive(10, 31, 1) {
                Self::summer()
            } else {
                Self::winter()
            }
        }
    }

    fn utc(month: u32, day: u32, h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, month, day, h, m, 0).unwrap()
    }

    #[test]
    fn skipped_local_time_runs_at_the_next_valid_minute() {
        let s = schedule("02:30", &[7]);
        // 03:00 summer time is 01:00 UTC.
        let moment = latest_planned_moment(&s, utc(3, 28, 2, 0).with_timezone(&DstZone)).unwrap();
        assert_eq!(moment.with_timezone(&Utc), utc(3, 28, 1, 0));
        assert!(!is_schedule_due(
            &s,
            utc(3, 28, 0, 59).with_timezone(&DstZone)
        ));
        assert!(is_schedule_due(
            &s,
            utc(3, 28, 1, 0).with_timezone(&DstZone)
        ));
    }

    #[test]
    fn repeated_local_time_runs_once() {
        let mut s = schedule("02:30", &[7]);
        // First 02:30 (summer) is 00:30 UTC, the second one 01:30 UTC.
        assert!(is_schedule_due(
            &s,
            utc(10, 31, 0, 30).with_timezone(&DstZone)
        ));
        s.last_run_at = Some(utc(10, 31, 0, 30));
        assert!(!is_schedule_due(
            &s,
            utc(10, 31, 1, 30).with_timezone(&DstZone)
        ));
    }

    #[test]
    fn excerpt_is_plain_text_and_cuts_between_characters() {
        let md = "## Überblick\n\n- **Anna** schickt das [Angebot](https://x.test/a)\n> `code` |x|";
        assert_eq!(
            notification_excerpt(md, 140),
            "Überblick Anna schickt das Angebot code x"
        );
        assert_eq!(notification_excerpt("äöü👍👍", 4), "äöü👍");
        assert_eq!(
            notification_excerpt("|---|---|\n| snake_case |", 140),
            "snake_case"
        );
    }
}
