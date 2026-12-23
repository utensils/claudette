use super::*;

fn saved(x: i32, y: i32, w: u32, h: u32) -> SavedWindowState {
    SavedWindowState {
        x,
        y,
        width: w,
        height: h,
        maximized: false,
        logical_x: None,
        logical_y: None,
        logical_width: None,
        logical_height: None,
        scale_factor: None,
        monitor_x: None,
        monitor_y: None,
        monitor_width: None,
        monitor_height: None,
    }
}

fn screen(x: f64, y: f64, w: f64, h: f64) -> Screen {
    Screen {
        x,
        y,
        width: w,
        height: h,
        scale: 2.0,
    }
}

fn observed(x: f64, y: f64, w: f64, h: f64) -> Observed {
    Observed {
        bounds: Bounds {
            x,
            y,
            width: w,
            height: h,
        },
        scale: 2.0,
        maximized: false,
        fullscreen: false,
        minimized: false,
        screen: Some(screen(0.0, 0.0, 1512.0, 982.0)),
    }
}

#[test]
fn parses_the_stored_shape_and_ignores_tiny_or_corrupt_state() {
    // Exactly what earlier releases wrote.
    let raw = r#"{"x":200,"y":100,"width":2400,"height":1600,"maximized":true,
        "logical_x":100.0,"logical_y":50.0,"logical_width":1200.0,"logical_height":800.0,
        "scale_factor":2.0,"monitor_x":0,"monitor_y":0,"monitor_width":3024,"monitor_height":1964}"#;
    let s = parse(raw).expect("valid state");
    assert!(s.maximized);
    assert_eq!(s.logical_width, Some(1200.0));
    // An older release wrote only the physical fields.
    let old = parse(r#"{"x":10,"y":20,"width":1000,"height":700}"#).expect("legacy state");
    assert!(!old.maximized);
    assert_eq!(old.scale_factor, None);
    assert_eq!(parse(r#"{"x":0,"y":0,"width":300,"height":200}"#), None);
    assert_eq!(parse("not json"), None);
}

#[test]
fn serializes_with_the_stored_field_names() {
    let mut s = saved(1, 2, 1200, 800);
    let json = serde_json::to_value(s).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"x":1,"y":2,"width":1200,"height":800,"maximized":false})
    );
    s.logical_x = Some(0.5);
    s.monitor_width = Some(3024);
    let json = serde_json::to_value(s).unwrap();
    assert_eq!(json["logical_x"], 0.5);
    assert_eq!(json["monitor_width"], 3024);
}

#[test]
fn logical_bounds_prefer_logical_fields_then_divide_by_scale() {
    let mut s = saved(400, 200, 2400, 1600);
    s.scale_factor = Some(2.0);
    assert_eq!(
        logical_bounds(&s),
        Bounds {
            x: 200.0,
            y: 100.0,
            width: 1200.0,
            height: 800.0
        }
    );
    s.logical_x = Some(150.0);
    s.logical_width = Some(1000.0);
    let b = logical_bounds(&s);
    assert_eq!((b.x, b.width), (150.0, 1000.0));
}

#[test]
fn restore_keeps_an_on_screen_window_where_it_was() {
    let mut s = saved(200, 100, 1200, 800);
    s.maximized = true;
    let r = restore(&s, &[screen(0.0, 0.0, 1920.0, 1080.0)]);
    assert_eq!(
        r.bounds,
        Bounds {
            x: 200.0,
            y: 100.0,
            width: 1200.0,
            height: 800.0
        }
    );
    assert!(r.maximized);
}

#[test]
fn restore_pulls_a_window_from_a_disconnected_monitor_back_on_screen() {
    // Saved on a second monitor to the right that is gone now.
    let s = saved(2500, 300, 1200, 800);
    let r = restore(&s, &[screen(0.0, 0.0, 1512.0, 982.0)]);
    assert_eq!(r.bounds.x, 1512.0 - 1200.0);
    assert_eq!(r.bounds.y, 982.0 - 800.0);
    assert_eq!((r.bounds.width, r.bounds.height), (1200.0, 800.0));
}

#[test]
fn restore_shrinks_a_window_larger_than_the_screen() {
    let s = saved(-50, -20, 3000, 2000);
    let r = restore(&s, &[screen(0.0, 0.0, 1440.0, 900.0)]);
    assert_eq!(
        r.bounds,
        Bounds {
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0
        }
    );
}

#[test]
fn restore_prefers_the_saved_monitor_by_size() {
    let mut s = saved(3000, 100, 1200, 800);
    s.scale_factor = Some(1.0);
    (s.monitor_x, s.monitor_y, s.monitor_width, s.monitor_height) =
        (Some(1920), Some(0), Some(2560), Some(1440));
    // The 2560 monitor is now to the left of the laptop screen.
    let screens = [
        screen(0.0, 0.0, 1512.0, 982.0),
        screen(-2560.0, 0.0, 2560.0, 1440.0),
    ];
    let r = restore(&s, &screens);
    assert!(r.bounds.x >= -2560.0 && r.bounds.x + r.bounds.width <= 0.0);
}

#[test]
fn restore_without_known_screens_uses_the_saved_monitor() {
    let mut s = saved(5000, 5000, 1200, 800);
    (s.monitor_x, s.monitor_y, s.monitor_width, s.monitor_height) =
        (Some(0), Some(0), Some(1920), Some(1080));
    let r = restore(&s, &[]);
    assert_eq!((r.bounds.x, r.bounds.y), (720.0, 280.0));
    // Nothing at all to go on: the bounds stand.
    let bare = saved(5000, 5000, 1200, 800);
    assert_eq!(restore(&bare, &[]).bounds.x, 5000.0);
}

#[test]
fn build_next_records_normal_bounds_and_keeps_them_when_maximized() {
    let o = observed(100.0, 50.0, 1200.0, 800.0);
    let normal = build_next(None, &o);
    assert_eq!((normal.x, normal.y), (200, 100));
    assert_eq!((normal.width, normal.height), (2400, 1600));
    assert_eq!(normal.logical_width, Some(1200.0));
    assert_eq!(normal.monitor_width, Some(3024));
    assert!(!normal.maximized);

    let mut max = observed(0.0, 0.0, 1512.0, 982.0);
    max.maximized = true;
    let next = build_next(Some(normal), &max);
    assert!(next.maximized);
    assert_eq!(next.logical_width, Some(1200.0));
    assert_eq!(next.x, 200);

    // Fullscreen keeps the bounds and is not saved as maximized.
    max.fullscreen = true;
    assert!(!build_next(Some(normal), &max).maximized);

    // Maximized the first time: the 1200×800 default under it.
    max.fullscreen = false;
    let first = build_next(None, &max);
    assert!(first.maximized);
    assert_eq!(first.logical_width, Some(1200.0));
    assert_eq!(first.logical_height, Some(800.0));
    // In the middle of the screen, not in the corner the maximized one has.
    assert_eq!(
        (first.logical_x, first.logical_y),
        (Some(156.0), Some(91.0))
    );
}

#[test]
fn only_a_new_install_opens_maximized() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    assert_eq!(load(&path), Start::First);
    let db = claudette::db::Database::open(&path).unwrap();
    db.set_app_setting(KEY, "not json").unwrap();
    assert_eq!(load(&path), Start::Default);
    let state = serde_json::to_string(&saved(200, 100, 1200, 800)).unwrap();
    db.set_app_setting(KEY, &state).unwrap();
    assert!(matches!(load(&path), Start::Restored(r) if !r.maximized));
}

#[test]
fn tracker_ignores_launch_and_debounces_changes() {
    let mut t = Tracker::default();
    let t0 = t.started;
    // Restore jitter during launch is not saved.
    assert_eq!(
        t.frame(t0, Some(observed(0.0, 0.0, 1200.0, 800.0)), None).0,
        None
    );
    assert_eq!(
        t.frame(
            t0 + Duration::from_millis(100),
            Some(observed(5.0, 0.0, 1200.0, 800.0)),
            None
        ),
        (None, None)
    );
    // A move after launch waits for the debounce.
    let moved = t0 + SETTLE + Duration::from_millis(10);
    let (json, wait) = t.frame(moved, Some(observed(40.0, 30.0, 1200.0, 800.0)), None);
    assert_eq!(json, None);
    assert_eq!(wait, Some(SAVE_DEBOUNCE));
    let (json, _) = t.frame(
        moved + Duration::from_millis(100),
        Some(observed(40.0, 30.0, 1200.0, 800.0)),
        None,
    );
    assert_eq!(json, None);
    let (json, wait) = t.frame(
        moved + SAVE_DEBOUNCE,
        Some(observed(40.0, 30.0, 1200.0, 800.0)),
        None,
    );
    let saved = parse(&json.expect("saved after the debounce")).unwrap();
    assert_eq!((saved.logical_x, saved.logical_y), (Some(40.0), Some(30.0)));
    assert_eq!(wait, None);
    // Nothing more until it changes again; nothing pending on exit.
    let later = moved + SAVE_DEBOUNCE * 4;
    assert_eq!(
        t.frame(later, Some(observed(40.0, 30.0, 1200.0, 800.0)), None),
        (None, None)
    );
    assert_eq!(t.flush(None), None);
}

#[test]
fn tracker_flushes_a_pending_change_and_skips_minimized() {
    let mut t = Tracker::default();
    let t0 = t.started;
    t.frame(t0, Some(observed(0.0, 0.0, 1200.0, 800.0)), None);
    let mut min = observed(0.0, 0.0, 1200.0, 800.0);
    min.minimized = true;
    assert_eq!(t.frame(t0 + SETTLE * 2, Some(min), None), (None, None));
    t.frame(
        t0 + SETTLE * 2,
        Some(observed(9.0, 0.0, 1000.0, 700.0)),
        None,
    );
    let json = t.flush(None).expect("pending change written on exit");
    assert_eq!(parse(&json).unwrap().logical_width, Some(1000.0));
}
