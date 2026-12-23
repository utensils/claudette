//! Week / Day layout, agenda, status and filter tests. Times are built from
//! local wall-clock values in mid-January (no DST change in common zones),
//! so they hold in any timezone.

use chrono::{Local, NaiveDate, TimeZone};
use claudette::scheduling::{ScheduledTask, ScheduledTaskKind};
use egui::{Rect, pos2, vec2};

use super::*;

fn at(d: u32, h: u32, m: u32) -> i64 {
    Local
        .with_ymd_and_hms(2027, 1, d, h, m, 0)
        .single()
        .unwrap()
        .timestamp_millis()
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, d).unwrap()
}

fn task(id: &str, kind: ScheduledTaskKind, cron: Option<&str>, recurring: bool) -> TaskView {
    TaskView {
        task: ScheduledTask {
            id: id.into(),
            chat_session_id: Some("cs".into()),
            workspace_id: Some("ws".into()),
            repository_id: "repo".into(),
            create_new_session: false,
            create_new_workspace: false,
            kind,
            name: Some(format!("{id} name")),
            prompt: "do it\nmore".into(),
            reason: None,
            fire_at: None,
            cron_expr: cron.map(str::to_string),
            recurring,
            enabled: true,
            created_at: "2027-01-01T00:00:00Z".into(),
            updated_at: "2027-01-01T00:00:00Z".into(),
            last_fired_at: None,
            next_fire_at: None,
            failure_count: 0,
            last_failed_at: None,
            last_error: None,
            disabled_reason: None,
            backend_id: None,
            model: None,
        },
        human_schedule: cron.map(claudette::scheduling::cron_to_human),
        last_run: None,
        has_runs: false,
    }
}

fn proj(id: &str, fires: Vec<i64>) -> Projection {
    Projection {
        task_id: id.into(),
        fires,
        truncated: false,
        paused: false,
    }
}

fn run(id: &str, task: &str, at: i64, ok: bool) -> CalRun {
    CalRun {
        id: id.into(),
        task_id: task.into(),
        at,
        ok,
    }
}

/// 11 Jan 2027 is a Monday.
fn week() -> Vec<NaiveDate> {
    view_range(day(11), 7).0
}

#[test]
fn week_layout_places_chips_by_day_minute_and_lane() {
    let tasks = vec![
        task("daily", ScheduledTaskKind::Cron, Some("0 9 * * *"), true),
        task("wake", ScheduledTaskKind::Wakeup, None, false),
        task("other", ScheduledTaskKind::Cron, Some("30 9 * * *"), true),
    ];
    let cal = ParsedCalendar {
        from: at(11, 0, 0),
        to: at(18, 0, 0),
        projections: vec![
            proj("daily", vec![at(12, 9, 0), at(13, 9, 0)]),
            proj("wake", vec![at(12, 9, 20)]),
            proj("other", vec![at(12, 9, 30), at(13, 11, 0)]),
        ],
        runs: vec![run("r1", "daily", at(11, 9, 0), false)],
    };
    let status = vec![TaskStatus::Active; 3];
    let layout = layout_week(&cal, &week(), &tasks, &[true, true, true], &status);
    assert!(layout.bands.is_empty(), "daily loops are chips, not bands");

    // Monday: the failed run of the daily loop.
    assert_eq!(layout.items[0].len(), 1);
    let failed = &layout.items[0][0];
    assert_eq!(failed.key, SlotKey::Run("r1".into()));
    assert_eq!(failed.state, FireState::Failed);
    assert_eq!(failed.minute, 9 * 60);

    // Tuesday: 09:00, 09:20 and 09:30 overlap (50-minute chips) → 3 lanes.
    let tue = &layout.items[1];
    assert_eq!(
        tue.iter()
            .map(|c| (c.minute, c.lane, c.lanes))
            .collect::<Vec<_>>(),
        vec![(540, 0, 3), (560, 1, 3), (570, 2, 3)]
    );
    assert!(tue[1].one_shot && !tue[0].one_shot);
    assert_eq!(tue[0].key, SlotKey::Fire("daily".into(), at(12, 9, 0)));

    // Wednesday: 09:00 and 11:00 don't overlap → one lane each.
    let wed = &layout.items[2];
    assert_eq!(
        wed.iter()
            .map(|c| (c.minute, c.lane, c.lanes))
            .collect::<Vec<_>>(),
        vec![(540, 0, 1), (660, 0, 1)]
    );

    // Geometry: a 140px column at x=184; three lanes are 46.67px each.
    let grid = Rect::from_min_size(pos2(44.0, 50.0), vec2(980.0, GRID_PX));
    let col = column_rect(grid, 1, 7);
    assert_eq!(col.left(), 184.0);
    assert_eq!(col.width(), 140.0);
    let r = chip_rect(col, tue[1].minute, tue[1].lane, tue[1].lanes);
    assert!((r.left() - (184.0 + 140.0 / 3.0 + 3.0)).abs() < 0.01);
    assert!((r.width() - (140.0 / 3.0 - 6.0)).abs() < 0.01);
    // 09:20 → 9⅓ hours × 22px − 1px margin.
    assert!((r.top() - (50.0 + 560.0 / 60.0 * HOUR_PX - 1.0)).abs() < 0.01);
    assert!((r.height() - CHIP_H).abs() < 0.01);

    // Hidden tasks drop out.
    let filtered = layout_week(&cal, &week(), &tasks, &[true, false, true], &status);
    assert_eq!(filtered.items[1].len(), 2);
}

#[test]
fn busy_loops_become_bands_covering_their_days() {
    let tasks = vec![task(
        "ci",
        ScheduledTaskKind::Cron,
        Some("*/15 * * * *"),
        true,
    )];
    // Every 15 minutes on Tue and Wed only.
    let fires: Vec<i64> = (0..8)
        .map(|i| at(12, 10, 0) + i * 15 * MINUTE_MS)
        .chain((0..4).map(|i| at(13, 10, 0) + i * 15 * MINUTE_MS))
        .collect();
    let cal = ParsedCalendar {
        projections: vec![proj("ci", fires)],
        ..ParsedCalendar::default()
    };
    let layout = layout_week(&cal, &week(), &tasks, &[true], &[TaskStatus::Running]);
    assert!(layout.items.iter().all(Vec::is_empty));
    assert_eq!(layout.bands.len(), 1);
    let band = &layout.bands[0];
    assert_eq!(band.per_day, vec![0, 8, 4, 0, 0, 0, 0]);
    assert!(band.running);
    assert_eq!(
        band_days(band),
        vec![false, true, true, false, false, false, false]
    );
    let truncated = Band {
        truncated: true,
        ..band.clone()
    };
    assert_eq!(
        band_days(&truncated),
        vec![false, true, true, true, true, true, true]
    );
}

#[test]
fn day_layout_one_lane_per_task_soonest_first() {
    let tasks = vec![
        task("late", ScheduledTaskKind::Cron, Some("0 18 * * *"), true),
        task("early", ScheduledTaskKind::Cron, Some("0 * * * *"), true),
        task("hidden", ScheduledTaskKind::Cron, Some("0 1 * * *"), true),
    ];
    let mut paused = proj("late", vec![at(11, 18, 0), at(12, 18, 0)]);
    paused.paused = true;
    let cal = ParsedCalendar {
        projections: vec![
            paused,
            proj("early", vec![at(11, 10, 0), at(11, 11, 0)]),
            proj("hidden", vec![at(11, 1, 0)]),
        ],
        runs: vec![run("r", "early", at(11, 9, 0), true)],
        ..ParsedCalendar::default()
    };
    let lanes = layout_day(&cal, day(11), &tasks, &[true, true, false]);
    assert_eq!(lanes.len(), 2);
    assert_eq!(lanes[0].task, 1, "the 09:00 run makes `early` first");
    assert_eq!(lanes[0].fires, vec![at(11, 10, 0), at(11, 11, 0)]);
    assert_eq!(lanes[0].runs, vec![(at(11, 9, 0), true)]);
    assert_eq!(lanes[1].task, 0);
    assert_eq!(
        lanes[1].fires,
        vec![at(11, 18, 0)],
        "next day's fire excluded"
    );
    assert!(lanes[1].paused);

    // Marks sit at the minute's share of the track (240px head, 20px margins).
    let track = Rect::from_min_size(pos2(260.0, 0.0), vec2(720.0, 44.0));
    assert_eq!(track_x(track, 0), 260.0);
    assert_eq!(track_x(track, 12 * 60), 620.0);
    assert_eq!(track_x(track, 18 * 60), 800.0);
}

#[test]
fn week_card_opens_toward_the_room() {
    let grid = Rect::from_min_size(pos2(44.0, 100.0), vec2(700.0, GRID_PX));
    let first = column_rect(grid, 0, 7);
    let p = week_card_pos(grid, first, 0, 7, 9 * 60);
    assert_eq!(p.x, first.right() + 6.0);
    assert_eq!(p.y, 100.0 + 9.0 * HOUR_PX - 6.0);
    let last = column_rect(grid, 6, 7);
    let p = week_card_pos(grid, last, 6, 7, 23 * 60 + 30);
    assert_eq!(p.x, last.left() - 6.0 - CARD_W);
    assert_eq!(p.y, 100.0 + GRID_PX - CARD_PX, "clamped inside the grid");
}

#[test]
fn agenda_groups_by_day_and_folds_repeating_loops() {
    let tasks = vec![
        task("ci", ScheduledTaskKind::Cron, Some("*/30 * * * *"), true),
        task("wake", ScheduledTaskKind::Wakeup, None, false),
        task("daily", ScheduledTaskKind::Cron, Some("0 9 * * *"), true),
    ];
    let ci: Vec<i64> = (0..6).map(|i| at(11, 10, 0) + i * 30 * MINUTE_MS).collect();
    let cal = ParsedCalendar {
        projections: vec![
            proj("ci", ci),
            proj("wake", vec![at(11, 15, 0)]),
            proj("daily", vec![at(11, 9, 0), at(12, 9, 0), at(13, 9, 0)]),
        ],
        ..ParsedCalendar::default()
    };
    let now = at(11, 10, 45);
    let a = build_agenda(&cal, &tasks, &[true; 3], now, 24);
    assert_eq!(a.repeating.len(), 1);
    assert_eq!(a.repeating[0].at, at(11, 11, 0));
    assert_eq!(
        a.repeating[0].more, 3,
        "11:30, 12:00 and 12:30 still to come"
    );
    assert_eq!(
        a.groups
            .iter()
            .map(|(d, rows)| (*d, rows.iter().map(|r| (r.task, r.at)).collect::<Vec<_>>()))
            .collect::<Vec<_>>(),
        vec![
            (day(11), vec![(1, at(11, 15, 0))]),
            (day(12), vec![(2, at(12, 9, 0))]),
            (day(13), vec![(2, at(13, 9, 0))]),
        ]
    );
    let capped = build_agenda(&cal, &tasks, &[true; 3], now, 2);
    assert_eq!(capped.groups.iter().map(|g| g.1.len()).sum::<usize>(), 2);
    assert_eq!(
        agenda_key(SchedView::Week, "ci", 5, true),
        SlotKey::Band("ci".into())
    );
    assert_eq!(
        agenda_key(SchedView::Day, "ci", 5, false),
        SlotKey::Lane("ci".into())
    );
}

#[test]
fn status_summary_and_filters() {
    let mut paused = task("p", ScheduledTaskKind::Cron, Some("0 9 * * *"), true);
    paused.task.enabled = false;
    paused.task.disabled_reason = Some(PAUSED_BY_USER_REASON.into());
    let mut failing = task("f", ScheduledTaskKind::Wakeup, None, false);
    failing.task.failure_count = 2;
    failing.task.last_error = Some("boom".into());
    failing.task.next_fire_at = Some("2027-01-12T09:00:00Z".into());
    let mut done = task("d", ScheduledTaskKind::Wakeup, None, false);
    done.task.enabled = false;
    done.task.last_fired_at = Some("2027-01-10T09:00:00Z".into());
    let mut active = task("a", ScheduledTaskKind::Cron, Some("0 * * * *"), true);
    active.task.next_fire_at = Some("2027-01-11T09:00:00Z".into());
    let tasks = vec![paused, failing, done, active];
    let status: Vec<TaskStatus> = tasks.iter().map(|v| task_status(&v.task, false)).collect();
    assert_eq!(
        status,
        vec![
            TaskStatus::Paused,
            TaskStatus::Failing,
            TaskStatus::Done,
            TaskStatus::Active
        ]
    );
    assert_eq!(task_status(&tasks[3].task, true), TaskStatus::Running);
    let s = summarize(&tasks, &status);
    assert_eq!(
        (s.looping, s.scheduled, s.attention, s.paused),
        (1, 1, 1, 1)
    );
    assert_eq!(s.next_up, Some(3));

    assert!(can_resume(&tasks[0].task));
    assert!(!can_resume(&tasks[2].task), "a fired wakeup can't resume");
    assert!(can_edit(&tasks[0]) && !can_edit(&tasks[2]));

    let f = |i: usize, filter, q: &str| matches_filter(&tasks[i], status[i], filter, q, None);
    assert!(f(3, StatusFilter::Active, ""));
    assert!(!f(0, StatusFilter::Active, ""));
    assert!(f(1, StatusFilter::Attention, ""));
    assert!(f(0, StatusFilter::Paused, ""));
    assert!(
        f(3, StatusFilter::All, "EVERY HOUR"),
        "matches the human schedule"
    );
    assert!(!f(3, StatusFilter::All, "nope"));
    assert!(!matches_filter(
        &tasks[3],
        status[3],
        StatusFilter::All,
        "",
        Some("elsewhere")
    ));

    let mut idx: Vec<usize> = (0..tasks.len()).collect();
    sort_soonest(&tasks, &mut idx);
    assert_eq!(&idx[..2], &[3, 1]);
    assert_eq!(task_title(&tasks[0].task), "p name");
    let mut unnamed = tasks[0].task.clone();
    unnamed.name = None;
    assert_eq!(task_title(&unnamed), "do it");
}

#[test]
fn countdown_and_ago_formats() {
    let now = 1_000_000_000_000;
    let s = 1000;
    assert_eq!(format_countdown(None, now), "—");
    assert_eq!(format_countdown(Some(now - s), now), "0s");
    assert_eq!(format_countdown(Some(now + 45 * s), now), "45s");
    assert_eq!(format_countdown(Some(now + 725 * s), now), "12m 5s");
    assert_eq!(
        format_countdown(Some(now + 3 * 3600 * s + 60 * s), now),
        "3h 1m"
    );
    assert_eq!(
        format_countdown(Some(now + 3 * 86_400 * s + 4 * 3600 * s), now),
        "3d 4h"
    );
    assert_eq!(format_ago(Some(now - 5 * s), now), "5s");
    assert_eq!(format_ago(Some(now - 300 * s), now), "5m");
    assert_eq!(format_ago(Some(now - 130 * 60 * s), now), "2h 10m");
    assert_eq!(format_ago(Some(now - 120 * 60 * s), now), "2h");
    assert_eq!(format_ago(Some(now - 3 * 86_400 * s), now), "3d");
}

#[test]
fn view_range_and_width() {
    let (days, from, to) = view_range(day(11), 3);
    assert_eq!(days, vec![day(11), day(12), day(13)]);
    assert_eq!(from, at(11, 0, 0));
    assert_eq!(to, at(14, 0, 0));
    assert_eq!(day_index(&days, at(12, 23, 59)), Some(1));
    assert_eq!(day_index(&days, at(14, 0, 0)), None);
    assert_eq!(minute_of_day(at(12, 9, 30)), 570);
    assert_eq!(week_days_for_width(900.0), 3);
    assert_eq!(week_days_for_width(1400.0), 7);
    assert_eq!(week_days_for_width(0.0), 7);
}
