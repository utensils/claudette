use super::*;
use crate::os::fixtures::{repository, workspace};
use claudette::model::WorkspaceStatus;
use egui::{Pos2, Rect, Vec2, vec2};

fn fixture(n: usize) -> AppState {
    let mut s = AppState::default();
    s.repos.push(repository("r", "Test", 0));
    for i in 0..n {
        let mut w = workspace(&format!("w{i}"), "r", &format!("sample-{i}"));
        w.status = WorkspaceStatus::Archived;
        w.worktree_path = None;
        w.created_at = "2026-02-01 09:05:07".into();
        s.workspaces.push(w);
    }
    open(&mut s, None);
    ready(&mut s);
    s
}

fn ready(s: &mut AppState) {
    let m = s.cleanup.as_ref().unwrap();
    let sizes = m.rows.iter().map(|r| (r.id.clone(), 0)).collect();
    apply(s, Update::Scan(m.scan_token, Ok(sizes)));
}

#[derive(Default)]
struct Harness {
    ctx: egui::Context,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        let h = Self::default();
        h.ctx.set_fonts(crate::theme::fonts::definitions());
        h
    }
    fn frame(
        &mut self,
        s: &mut AppState,
        size: Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let tokens = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_LIGHT);
        self.ctx
            .global_style_mut(|style| crate::theme::visuals::apply(style, &tokens));
        self.time += 0.08;
        let mut out = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                time: Some(self.time),
                ..Default::default()
            },
            |ui| show(ui.ctx(), &tokens, s),
        );
        out.textures_delta.clear();
        out
    }
    fn settle(&mut self, s: &mut AppState, size: Vec2) -> egui::FullOutput {
        for _ in 0..4 {
            self.frame(s, size, vec![]);
        }
        self.frame(s, size, vec![])
    }
}

fn visible(out: &egui::FullOutput, target: &str) -> Option<Rect> {
    out.shapes.iter().find_map(|shape| {
        if let egui::Shape::Text(t) = &shape.shape
            && t.galley.text().starts_with(target)
        {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            if shape.clip_rect.expand(1.).contains_rect(r) {
                return Some(r);
            }
        }
        None
    })
}

#[test]
fn opening_another_project_starts_at_the_warning_after_a_scroll() {
    let mut s = fixture(12);
    let mut h = Harness::new();
    let size = vec2(500., 380.);
    let initial = h.settle(&mut s, size);
    let warning = tr("bulk_cleanup_warning");
    let top = visible(&initial, warning).unwrap().top();
    h.frame(
        &mut s,
        size,
        vec![
            egui::Event::PointerMoved(egui::pos2(250., 180.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -500.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            },
        ],
    );
    let scrolled = h.settle(&mut s, size);
    assert!(visible(&scrolled, warning).is_none());
    for key in ["Cancel", "Delete selected"] {
        assert!(visible(&scrolled, key).is_some(), "{key} unavailable");
    }
    s.cleanup = None;
    h.frame(&mut s, size, vec![]);
    open(&mut s, Some("r".into()));
    ready(&mut s);
    let reopened = h.settle(&mut s, size);
    let warning = visible(&reopened, warning).expect("must see the warning again");
    assert!((warning.top() - top).abs() <= 1.);
}

#[test]
fn full_size_selection_count_is_opposite_select_all() {
    let mut s = fixture(6);
    let out = Harness::new().settle(&mut s, vec2(1200., 960.));
    let select = visible(&out, tr("bulk_cleanup_select_all")).unwrap();
    let counter = visible(&out, "0 of 6").unwrap();
    assert!((select.center().y - counter.center().y).abs() <= 1.);
    assert!(counter.right() > 870.);
}

#[test]
fn age_limits_preserve_checked_items_but_only_submit_visible_confirmed_archives() {
    let mut s = fixture(5);
    let mut m = s.cleanup.take().unwrap();
    let now = timestamp("2026-07-01T10:12:44Z").unwrap();
    assert_eq!(timestamp("2026-07-01 10:12:44"), Some(now));
    assert_eq!(timestamp(&now.to_string()), Some(now));
    m.now = now;
    for row in &mut m.rows {
        m.selected.insert(row.id.clone());
    }
    m.rows[0].created = Some(now - 30 * 86_400 - 1);
    m.rows[1].created = Some(now - 30 * 86_400);
    m.rows[2].created = None;
    m.sizes.as_mut().unwrap().remove("w3");
    m.rows[4].created = Some(now - 80 * 86_400);
    s.outbox.clear();
    m.refresh(&mut s);
    assert_eq!(m.requested, ["w0", "w1", "w2", "w4"]);
    let first = m.estimate_token;
    m.days = 30;
    m.refresh(&mut s);
    assert_eq!(m.requested, ["w0", "w4"]);
    let second = m.estimate_token;
    assert_ne!(first, second);
    s.cleanup = Some(m);
    apply(&mut s, Update::Estimate(second, Ok(100)));
    apply(&mut s, Update::Estimate(first, Ok(700)));
    let mut m = s.cleanup.take().unwrap();
    assert_eq!(m.estimate, Some(100));
    m.days = 365;
    assert!(m.selection().is_empty());
    m.start(&mut s);
    assert!(m.run.is_none());
    m.days = 0;
    assert_eq!(m.selection(), ["w0", "w1", "w2", "w4"]);
    m.days = 30;
    m.start(&mut s);
    m.start(&mut s);
    assert_eq!(
        s.outbox
            .iter()
            .filter(|c| matches!(c, Command::Cleanup(Request::Delete { .. })))
            .count(),
        1
    );
    m.cancel();
    let Command::Cleanup(Request::Delete { ids, cancel, .. }) = s.outbox.last().unwrap() else {
        panic!("missing delete command")
    };
    assert_eq!(ids, &["w0", "w4"]);
    assert!(cancel.load(Ordering::Relaxed));
}

#[test]
fn cleanup_partial_failure_only_selects_failed_rows_for_retry() {
    use crate::backend::cleanup::Failure;
    let mut s = fixture(3);
    let mut m = s.cleanup.take().unwrap();
    m.selected = m.rows.iter().map(|r| r.id.clone()).collect();
    m.start(&mut s);
    let token = m.run.as_ref().unwrap().token;
    s.workspaces.remove(0);
    s.cleanup = Some(m);
    apply(
        &mut s,
        Update::Progress(token, "w0".into(), Outcome::Deleted),
    );
    assert_eq!(s.cleanup.as_ref().unwrap().rows.len(), 3);
    apply(
        &mut s,
        Update::Finished(
            token,
            Ok(Report {
                deleted: vec!["w0".into()],
                failed: vec![Failure {
                    id: "w1".into(),
                    error: "test failure".into(),
                }],
                cancelled: vec!["w2".into()],
            }),
        ),
    );
    ready(&mut s);
    let m = s.cleanup.as_ref().unwrap();
    assert!(m.run.is_none());
    assert_eq!(m.selection(), ["w1"]);
    assert_eq!(m.errors["w1"], "test failure");
}

#[test]
fn cancel_stays_in_place_when_a_subset_starts_and_cancels_the_live_run() {
    let mut s = fixture(8);
    let mut h = Harness::new();
    let size = vec2(1050., 930.);
    s.cleanup.as_mut().unwrap().selected.insert("w2".into());
    let out = h.settle(&mut s, size);
    let cancel = visible(&out, "Cancel").unwrap().center();
    let delete = visible(&out, "Delete selected (1)").unwrap().center();
    let click = |pos: egui::Pos2, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for pressed in [true, false] {
        h.frame(
            &mut s,
            size,
            vec![egui::Event::PointerMoved(delete), click(delete, pressed)],
        );
    }
    let busy = h.settle(&mut s, size);
    let active = s
        .cleanup
        .as_ref()
        .unwrap()
        .run
        .as_ref()
        .unwrap()
        .cancel
        .clone();
    let current = visible(&busy, "Cancel").unwrap().center();
    assert!(
        current.distance(cancel) < 1.,
        "Cancel moved from {cancel:?} to {current:?}"
    );
    assert!(!active.load(Ordering::Relaxed));
    for pressed in [true, false] {
        h.frame(
            &mut s,
            size,
            vec![egui::Event::PointerMoved(cancel), click(cancel, pressed)],
        );
    }
    assert!(active.load(Ordering::Relaxed));
}

#[test]
fn six_archive_run_at_full_window_does_not_expand_the_dialog() {
    let mut s = fixture(6);
    s.repos.push(repository("other", "Second", 1));
    for w in &mut s.workspaces[3..] {
        w.repository_id = "other".into();
    }
    s.cleanup = None;
    open(&mut s, None);
    ready(&mut s);
    let mut h = Harness::new();
    let size = vec2(1728., 1010.);
    let m = s.cleanup.as_mut().unwrap();
    m.selected = m.rows.iter().map(|row| row.id.clone()).collect();
    let before = h.settle(&mut s, size);
    let pos = visible(&before, "Cancel").unwrap().center();
    let mut m = s.cleanup.take().unwrap();
    m.start(&mut s);
    s.cleanup = Some(m);
    for _ in 0..5 {
        let next = h.frame(&mut s, size, vec![]);
        let after = visible(&next, "Cancel").unwrap().center();
        assert!(after.distance(pos) < 1., "before {pos:?}, after {after:?}");
    }
}
