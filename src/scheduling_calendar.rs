//! Calendar projection for the Loops and schedules page: where each task
//! fires inside a time range, plus the runs already recorded there.
//!
//! The scheduler itself only ever stores a task's *next* fire. The calendar
//! needs every fire in a range, so this walks the task's cron expression
//! forward from that stored next fire. Starting from `next_fire_at` (rather
//! than from "now") keeps the calendar in step with the countdown the page
//! shows, including an overdue fire that hasn't been dispatched yet.

use chrono::{DateTime, Duration, Local, Timelike, Utc};
use serde::Serialize;

use crate::scheduling::{
    PAUSED_BY_USER_REASON, ScheduledTask, ScheduledTaskKind, ScheduledTaskRun, next_cron_run_utc,
    parse_cron_expression,
};

/// Most fires projected for one task in one range. A week of a 5-minute
/// loop fits; an every-minute loop is cut off and flagged `truncated`.
pub const MAX_FIRES_PER_TASK: usize = 2016;

/// Longest range the calendar may ask for, to bound the minute walk.
pub const MAX_RANGE_DAYS: i64 = 31;

/// Where one task fires inside the requested range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskProjection {
    pub task_id: String,
    /// RFC 3339 UTC instants, ascending, each inside `[from, to)`.
    pub fires: Vec<String>,
    /// More fires fall in the range than [`MAX_FIRES_PER_TASK`].
    pub truncated: bool,
    /// The user paused the task: these are where it *would* fire.
    pub paused: bool,
}

/// Everything the calendar draws for a range.
#[derive(Debug, Clone, Serialize)]
pub struct ScheduleCalendar {
    pub from: String,
    pub to: String,
    /// Only tasks with at least one fire in range.
    pub projections: Vec<TaskProjection>,
    /// Recorded runs inside the range, oldest first. History is capped per
    /// task, so a busy loop's older runs may be missing.
    pub runs: Vec<ScheduledTaskRun>,
}

/// Parse and validate a calendar range.
pub fn parse_range(from: &str, to: &str) -> Result<(DateTime<Utc>, DateTime<Utc>), String> {
    let parse = |v: &str| {
        DateTime::parse_from_rfc3339(v)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| format!("invalid time {v:?}: {e}"))
    };
    let (from, to) = (parse(from)?, parse(to)?);
    if to <= from {
        return Err("range end must be after its start".to_string());
    }
    if to - from > Duration::days(MAX_RANGE_DAYS) {
        return Err(format!("range is longer than {MAX_RANGE_DAYS} days"));
    }
    Ok((from, to))
}

/// Build the calendar for `[from, to)` from the task list and the runs
/// already filtered to that range.
pub fn build_calendar(
    tasks: &[ScheduledTask],
    mut runs: Vec<ScheduledTaskRun>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) -> ScheduleCalendar {
    runs.sort_by(|a, b| a.fired_at.cmp(&b.fired_at));
    ScheduleCalendar {
        from: from.to_rfc3339(),
        to: to.to_rfc3339(),
        projections: tasks
            .iter()
            .map(|task| project_fires(task, from, to, now))
            .filter(|p| !p.fires.is_empty())
            .collect(),
        runs,
    }
}

/// Where `task` fires inside `[from, to)`. Never earlier than its next fire:
/// the past is what [`ScheduleCalendar::runs`] records.
pub fn project_fires(
    task: &ScheduledTask,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) -> TaskProjection {
    let paused = !task.enabled && task.disabled_reason.as_deref() == Some(PAUSED_BY_USER_REASON);
    let mut out = TaskProjection {
        task_id: task.id.clone(),
        fires: Vec::new(),
        truncated: false,
        paused,
    };
    // Done one-shots and tasks switched off by an error have no future.
    if !task.enabled && !paused {
        return out;
    }

    let first = match first_fire(task, now) {
        Some(dt) => dt,
        None => return out,
    };
    let in_range = |dt: DateTime<Utc>| dt >= from && dt < to;

    let repeats = task.kind == ScheduledTaskKind::Cron && task.recurring;
    if !repeats {
        if in_range(first) {
            out.fires.push(first.to_rfc3339());
        }
        return out;
    }

    let Some(fields) = task.cron_expr.as_deref().and_then(parse_cron_expression) else {
        return out;
    };
    if in_range(first) {
        out.fires.push(first.to_rfc3339());
    }
    // Walk whole minutes after the first fire. Matching happens on local
    // wall-clock time (cron is local); stepping in UTC means a skipped
    // spring-forward hour simply never matches.
    let Some(mut cursor) = floor_minute(first.max(from - Duration::minutes(1))) else {
        return out;
    };
    cursor += Duration::minutes(1);
    while cursor < to {
        if cursor > first && cursor >= from && fields.matches(&cursor.with_timezone(&Local)) {
            if out.fires.len() == MAX_FIRES_PER_TASK {
                out.truncated = true;
                break;
            }
            out.fires.push(cursor.to_rfc3339());
        }
        cursor += Duration::minutes(1);
    }
    out
}

/// The task's next fire: the stored one while armed, or for a paused task,
/// when it would fire if resumed now.
fn first_fire(task: &ScheduledTask, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let parse = |v: &str| {
        DateTime::parse_from_rfc3339(v)
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
    };
    if task.enabled {
        return task.next_fire_at.as_deref().and_then(parse);
    }
    match task.kind {
        ScheduledTaskKind::Cron => task
            .cron_expr
            .as_deref()
            .and_then(|expr| next_cron_run_utc(expr, now)),
        // A paused wakeup keeps its fire time and fires at once if that
        // passed; one that already fired has nothing to resume.
        ScheduledTaskKind::Wakeup => {
            if task.last_fired_at.is_some() {
                return None;
            }
            task.fire_at
                .as_deref()
                .and_then(parse)
                .map(|dt| dt.max(now))
        }
    }
}

fn floor_minute(dt: DateTime<Utc>) -> Option<DateTime<Utc>> {
    dt.with_second(0)?.with_nanosecond(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduling::{CronFields, ScheduledTaskKind};
    use chrono::{Datelike, TimeZone};

    fn task(kind: ScheduledTaskKind, cron: Option<&str>, recurring: bool) -> ScheduledTask {
        ScheduledTask {
            id: "t1".into(),
            chat_session_id: None,
            workspace_id: Some("ws".into()),
            repository_id: "repo".into(),
            create_new_session: true,
            create_new_workspace: false,
            kind,
            name: None,
            prompt: "p".into(),
            reason: None,
            fire_at: None,
            cron_expr: cron.map(str::to_string),
            recurring,
            enabled: true,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            last_fired_at: None,
            next_fire_at: None,
            failure_count: 0,
            last_failed_at: None,
            last_error: None,
            disabled_reason: None,
            backend_id: None,
            model: None,
        }
    }

    /// A local wall-clock time, so tests hold in any timezone.
    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Local
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .unwrap()
            .with_timezone(&Utc)
    }

    fn cron_task(expr: &str, next: DateTime<Utc>) -> ScheduledTask {
        let mut t = task(ScheduledTaskKind::Cron, Some(expr), true);
        t.next_fire_at = Some(next.to_rfc3339());
        t
    }

    fn local_hm(v: &str) -> (u32, u32, u32) {
        let dt = DateTime::parse_from_rfc3339(v)
            .unwrap()
            .with_timezone(&Local);
        (dt.day(), dt.hour(), dt.minute())
    }

    // Mid-January: no DST change in either hemisphere's usual zones.
    const Y: i32 = 2027;
    const M: u32 = 1;

    #[test]
    fn weekday_cron_fires_once_per_weekday() {
        // 11 Jan 2027 is a Monday.
        let now = local(Y, M, 11, 8, 0);
        let t = cron_task("0 9 * * 1-5", local(Y, M, 11, 9, 0));
        let p = project_fires(&t, local(Y, M, 11, 0, 0), local(Y, M, 18, 0, 0), now);
        let fires: Vec<_> = p.fires.iter().map(|f| local_hm(f)).collect();
        assert_eq!(
            fires,
            vec![(11, 9, 0), (12, 9, 0), (13, 9, 0), (14, 9, 0), (15, 9, 0)]
        );
        assert!(!p.truncated && !p.paused);
    }

    #[test]
    fn starts_at_stored_next_fire_even_when_overdue() {
        let now = local(Y, M, 11, 9, 30);
        // Due at 09:00 but not dispatched yet (workspace asleep, app closed).
        let t = cron_task("0 * * * *", local(Y, M, 11, 9, 0));
        let p = project_fires(&t, local(Y, M, 11, 0, 0), local(Y, M, 11, 12, 0), now);
        let fires: Vec<_> = p.fires.iter().map(|f| local_hm(f)).collect();
        assert_eq!(fires, vec![(11, 9, 0), (11, 10, 0), (11, 11, 0)]);
    }

    #[test]
    fn never_projects_before_next_fire() {
        let now = local(Y, M, 11, 14, 20);
        let t = cron_task("0 9 * * *", local(Y, M, 12, 9, 0));
        let p = project_fires(&t, local(Y, M, 11, 0, 0), local(Y, M, 13, 0, 0), now);
        let fires: Vec<_> = p.fires.iter().map(|f| local_hm(f)).collect();
        assert_eq!(fires, vec![(12, 9, 0)]);
    }

    #[test]
    fn range_end_is_exclusive_and_start_inclusive() {
        let now = local(Y, M, 11, 0, 0);
        let t = cron_task("0 9 * * *", local(Y, M, 11, 9, 0));
        let p = project_fires(&t, local(Y, M, 11, 9, 0), local(Y, M, 12, 9, 0), now);
        assert_eq!(p.fires.len(), 1);
        assert_eq!(local_hm(&p.fires[0]), (11, 9, 0));
    }

    #[test]
    fn every_minute_is_capped_and_flagged() {
        let now = local(Y, M, 11, 0, 0);
        let t = cron_task("* * * * *", local(Y, M, 11, 0, 1));
        let p = project_fires(&t, local(Y, M, 11, 0, 0), local(Y, M, 18, 0, 0), now);
        assert_eq!(p.fires.len(), MAX_FIRES_PER_TASK);
        assert!(p.truncated);
    }

    #[test]
    fn wakeup_and_one_shot_cron_fire_once() {
        let now = local(Y, M, 11, 8, 0);
        let mut w = task(ScheduledTaskKind::Wakeup, None, false);
        w.fire_at = Some(local(Y, M, 11, 16, 0).to_rfc3339());
        w.next_fire_at = w.fire_at.clone();
        let p = project_fires(&w, local(Y, M, 11, 0, 0), local(Y, M, 18, 0, 0), now);
        assert_eq!(p.fires.len(), 1);

        let mut c = task(ScheduledTaskKind::Cron, Some("0 9 * * *"), false);
        c.next_fire_at = Some(local(Y, M, 11, 9, 0).to_rfc3339());
        let p = project_fires(&c, local(Y, M, 11, 0, 0), local(Y, M, 18, 0, 0), now);
        assert_eq!(p.fires.len(), 1);
    }

    #[test]
    fn paused_cron_is_projected_and_flagged() {
        let now = local(Y, M, 11, 8, 0);
        let mut t = task(ScheduledTaskKind::Cron, Some("30 2 * * *"), true);
        t.enabled = false;
        t.disabled_reason = Some(PAUSED_BY_USER_REASON.into());
        let p = project_fires(&t, local(Y, M, 11, 0, 0), local(Y, M, 14, 0, 0), now);
        let fires: Vec<_> = p.fires.iter().map(|f| local_hm(f)).collect();
        assert_eq!(fires, vec![(12, 2, 30), (13, 2, 30)]);
        assert!(p.paused);
    }

    #[test]
    fn error_disabled_and_done_tasks_are_not_projected() {
        let now = local(Y, M, 11, 8, 0);
        let mut t = task(ScheduledTaskKind::Cron, Some("0 * * * *"), true);
        t.enabled = false;
        t.disabled_reason = Some("workspace archived".into());
        assert!(
            project_fires(&t, local(Y, M, 11, 0, 0), local(Y, M, 12, 0, 0), now)
                .fires
                .is_empty()
        );

        let mut w = task(ScheduledTaskKind::Wakeup, None, false);
        w.enabled = false;
        w.fire_at = Some(local(Y, M, 11, 7, 0).to_rfc3339());
        w.last_fired_at = w.fire_at.clone();
        assert!(
            project_fires(&w, local(Y, M, 11, 0, 0), local(Y, M, 12, 0, 0), now)
                .fires
                .is_empty()
        );
    }

    #[test]
    fn projection_agrees_with_the_scheduler() {
        // Each projected fire after the first is what the scheduler would
        // store as next_fire_at after firing the one before it.
        let now = local(Y, M, 11, 0, 0);
        let expr = "*/20 8-10 * * 1,3";
        let first = next_cron_run_utc(expr, now).unwrap();
        let t = cron_task(expr, first);
        let p = project_fires(&t, now, local(Y, M, 25, 0, 0), now);
        for pair in p.fires.windows(2) {
            let a = DateTime::parse_from_rfc3339(&pair[0])
                .unwrap()
                .with_timezone(&Utc);
            let b = DateTime::parse_from_rfc3339(&pair[1])
                .unwrap()
                .with_timezone(&Utc);
            assert_eq!(next_cron_run_utc(expr, a), Some(b));
        }
        assert_eq!(p.fires.len(), 2 * 2 * 9);
    }

    #[test]
    fn calendar_drops_tasks_without_fires_and_sorts_runs() {
        let now = local(Y, M, 11, 8, 0);
        let mut done = task(ScheduledTaskKind::Wakeup, None, false);
        done.id = "done".into();
        done.enabled = false;
        done.last_fired_at = Some(now.to_rfc3339());
        let live = cron_task("0 9 * * *", local(Y, M, 11, 9, 0));
        let run = |id: &str, at: DateTime<Utc>| ScheduledTaskRun {
            id: id.into(),
            task_id: "done".into(),
            workspace_id: Some("ws".into()),
            chat_session_id: None,
            source: "scheduled".into(),
            fired_at: at.to_rfc3339(),
            error: None,
        };
        let cal = build_calendar(
            &[done, live],
            vec![
                run("b", local(Y, M, 11, 7, 0)),
                run("a", local(Y, M, 11, 6, 0)),
            ],
            local(Y, M, 11, 0, 0),
            local(Y, M, 12, 0, 0),
            now,
        );
        assert_eq!(cal.projections.len(), 1);
        assert_eq!(cal.projections[0].task_id, "t1");
        assert_eq!(
            cal.runs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
    }

    #[test]
    fn range_validation() {
        assert!(parse_range("2027-01-11T00:00:00Z", "2027-01-18T00:00:00Z").is_ok());
        assert!(parse_range("2027-01-18T00:00:00Z", "2027-01-11T00:00:00Z").is_err());
        assert!(parse_range("2027-01-01T00:00:00Z", "2027-03-01T00:00:00Z").is_err());
        assert!(parse_range("yesterday", "2027-01-18T00:00:00Z").is_err());
    }

    #[test]
    fn matcher_agrees_with_parsed_fields() {
        let f: CronFields = parse_cron_expression("15 9 * * 1").unwrap();
        // 11 Jan 2027 is a Monday, 12 Jan a Tuesday.
        assert!(f.matches(&Local.with_ymd_and_hms(2027, 1, 11, 9, 15, 0).unwrap()));
        assert!(!f.matches(&Local.with_ymd_and_hms(2027, 1, 12, 9, 15, 0).unwrap()));
    }
}
