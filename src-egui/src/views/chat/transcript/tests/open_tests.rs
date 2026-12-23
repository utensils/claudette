//! A long chat shows its end at once and measures the rest over the next
//! frames, without anything on screen moving.

use super::*;
use crate::state::{LiveSegment, LiveTurn};

impl Harness {
    /// Where the rows on screen are, relative to the top of the view.
    fn on_screen(&self) -> Vec<(u64, f32)> {
        self.with_layout(|l| {
            let top = l.last_top.unwrap();
            let bottom = top + 700.;
            l.visible(top, bottom)
                .map(|i| (l.rows[i].key, l.tops[i] - top))
                .collect()
        })
    }

    fn left(&self) -> usize {
        self.with_layout(|l| {
            let tail = |i: usize| matches!(l.rows[i].kind, RowKind::Tail | RowKind::Prompts);
            l.unmeasured().filter(|(i, _)| !tail(*i)).count()
        })
    }
}

/// The same rows in the same places, to the pixel they are drawn at.
fn same(a: &[(u64, f32)], b: &[(u64, f32)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 0.5)
}

/// The text a frame painted, and where.
fn painted(out: &egui::FullOutput) -> Vec<(String, egui::Pos2)> {
    let text = |s: &egui::epaint::ClippedShape| match &s.shape {
        egui::Shape::Text(t)
            if s.clip_rect.contains(t.pos) && !t.galley.text().contains("widget ID") =>
        {
            Some((t.galley.text().to_owned(), t.pos))
        }
        _ => None,
    };
    out.shapes.iter().filter_map(text).collect()
}

#[test]
fn the_end_shows_at_once_and_stays_put_while_the_rest_is_measured() {
    let mut h = Harness::new(chat(700));
    let first = painted(&h.frame(Vec::new()));
    let shown = h.on_screen();
    assert!(shown.len() > 1 && first.len() > shown.len());
    assert!(h.left() > 0, "the whole chat took one frame");
    assert!(h.with_layout(|l| l.at_bottom));
    let mut frames = 0;
    while h.left() > 0 {
        let now = painted(&h.frame(Vec::new()));
        assert_eq!(now, first, "after {frames} frames");
        frames += 1;
        assert!(frames < 5000);
    }
    h.settle();
    assert_eq!(painted(&h.frame(Vec::new())), first);
    assert!(same(&h.on_screen(), &shown));
}

#[test]
fn the_scroll_bar_starts_about_where_it_ends() {
    let mut h = Harness::new(chat(700));
    h.frame(Vec::new());
    let guessed = h.with_layout(|l| l.total());
    h.settle();
    let measured = h.with_layout(|l| l.total());
    assert!(
        (guessed / measured - 1.).abs() < 0.2,
        "{guessed} for {measured}"
    );
}

#[test]
fn scrolling_up_while_the_rest_is_measured_keeps_the_view() {
    let mut h = Harness::new(chat(700));
    h.frame(Vec::new());
    h.frame(wheel(900.));
    // The wheel is smoothed over a few frames.
    for _ in 0..40 {
        h.frame(Vec::new());
    }
    assert!(h.left() > 0);
    assert!(!h.with_layout(|l| l.at_bottom));
    let (key, y) = h.on_screen()[0];
    while h.left() > 0 {
        h.frame(Vec::new());
        let now = h.on_screen()[0];
        assert_eq!(now.0, key);
        assert!((now.1 - y).abs() < 0.6, "{y} -> {}", now.1);
    }
}

#[test]
fn jumping_to_the_end_while_the_rest_is_measured_lands_there() {
    let mut h = Harness::new(chat(700));
    h.frame(Vec::new());
    let end = h.on_screen();
    h.frame(wheel(2000.));
    for _ in 0..20 {
        h.frame(Vec::new());
    }
    assert!(!h.with_layout(|l| l.at_bottom));
    h.ctx
        .data_mut(|d| d.insert_temp(Id::unique(("jump-bottom", "cs")), true));
    h.frame(Vec::new());
    h.frame(Vec::new());
    assert!(h.with_layout(|l| l.at_bottom));
    assert!(same(&h.on_screen(), &end));
    h.settle();
    assert!(same(&h.on_screen(), &end));
}

#[test]
fn a_reply_that_streams_while_the_chat_opens_is_followed() {
    let mut h = Harness::new(chat(700));
    let mut live = LiveTurn::new("w".into());
    live.segments.push(LiveSegment::Text(String::new()));
    h.s.live.insert("cs".into(), live);
    for i in 0..60 {
        let live = h.s.live.get_mut("cs").unwrap();
        let Some(LiveSegment::Text(text)) = live.segments.last_mut() else {
            unreachable!()
        };
        text.push_str(&format!("Line {i} of the reply.\n\n"));
        h.frame(Vec::new());
        assert!(h.with_layout(|l| l.at_bottom), "frame {i}");
    }
    let tail = h.with_layout(|l| {
        let i = l.rows.iter().position(|r| r.kind == RowKind::Tail).unwrap();
        l.rows[i].key
    });
    assert!(h.on_screen().iter().any(|(key, _)| *key == tail));
}

#[test]
fn search_finds_what_is_not_measured_yet() {
    let mut messages = chat(700);
    messages[41].content.push_str(" needle");
    let mut h = Harness::new(messages);
    h.frame(Vec::new());
    h.s.agents.find.entry("w".into()).or_default().open();
    for _ in 0..3 {
        h.frame(Vec::new());
    }
    h.frame(vec![egui::Event::Text("needle".into())]);
    for _ in 0..2000 {
        h.frame(Vec::new());
        if !h.s.agents.find["w"].pending && h.left() == 0 {
            break;
        }
    }
    assert_eq!(h.s.agents.find["w"].total, 1);
    let key = h.with_layout(|l| {
        let is = |r: &&Row| matches!(r.kind, RowKind::Message { msg: 41, .. });
        l.rows.iter().find(is).unwrap().key
    });
    let shown = h.on_screen();
    assert!(shown.iter().any(|(k, _)| *k == key), "{shown:?}");
}

/// A trackpad pulls the chat past its end, then turns back.
#[test]
fn a_chat_pulled_past_its_end_does_not_jump_back() {
    let pad = |phase, dy| {
        vec![
            egui::Event::PointerMoved(pos2(450.0, 350.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, dy),
                phase,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Trackpad,
            },
        ]
    };
    let mut h = Harness::new(chat(40));
    h.settle();
    h.frame(pad(egui::TouchPhase::Start, 0.));
    let mut at = Vec::new();
    for dy in [-60., -60., -60., 0., 5., 5., 5.] {
        let texts = painted(&h.frame(pad(egui::TouchPhase::Move, dy)));
        let row = texts.iter().find(|(t, _)| t.contains("question 38"));
        at.push(row.unwrap().1.y);
    }
    assert!(at[3] < at[0], "pulled past the end: {at:?}");
    assert!((at[4] - at[3]).abs() < 10., "5 points back: {at:?}");
}

#[test]
fn a_scroll_bar_held_still_keeps_the_view_still() {
    let mut h = Harness::new(chat(700));
    h.frame(Vec::new());
    h.frame(Vec::new());
    let x = 896.;
    let button = |y: f32, pressed: bool| egui::Event::PointerButton {
        pos: pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let to = |y: f32| vec![egui::Event::PointerMoved(pos2(x, y))];
    h.frame(to(690.));
    h.frame(vec![button(690., true)]);
    h.frame(to(500.));
    h.frame(to(350.));
    h.frame(Vec::new());
    let (left, held) = (h.left(), h.on_screen()[1]);
    assert!(left > 0, "some rows have no height yet");
    for _ in 0..100 {
        h.frame(Vec::new());
        let y = h.with_layout(|l| {
            let i = l.index_of(held.0).unwrap();
            l.tops[i] - l.last_top.unwrap()
        });
        assert!((y - held.1).abs() < 2., "{} to {y}", held.1);
    }
    h.frame(vec![button(350., false)]);
    h.settle();
    assert_eq!(h.left(), 0, "the rest is measured once it is let go");
}

#[test]
fn a_chat_that_is_scrolled_up_goes_idle_where_it_is() {
    let mut h = Harness::new(chat(700));
    h.frame(Vec::new());
    h.frame(wheel(900.));
    h.settle();
    assert_eq!(h.left(), 0);
    assert!(!h.with_layout(|l| l.at_bottom));
    let shown = h.on_screen();
    for frame in 0..100 {
        let out = h.frame(Vec::new());
        let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert_eq!(delay, std::time::Duration::MAX, "frame {frame}");
        assert_eq!(h.on_screen(), shown, "frame {frame}");
    }
}

/// The reply grew while nobody saw it, so its last known height is too small.
#[test]
fn one_click_goes_to_the_end_of_a_reply_that_streams_and_follows_it() {
    let mut h = Harness::new(chat(700));
    let mut live = LiveTurn::new("w".into());
    live.segments.push(LiveSegment::Text(String::new()));
    h.s.live.insert("cs".into(), live);
    h.frame(Vec::new());
    h.frame(Vec::new());
    // From the top of the view to the end of the last row.
    let below = |h: &Harness| h.with_layout(|l| l.total() - l.last_top.unwrap());
    let end = below(&h);
    let at = pos2(450., 681.);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for i in 0..120 {
        let live = h.s.live.get_mut("cs").unwrap();
        let Some(LiveSegment::Text(text)) = live.segments.last_mut() else {
            unreachable!()
        };
        text.push_str(&format!("Line {i} of the reply.\n\n"));
        h.frame(match i {
            0 => wheel(2500.),
            57 => vec![egui::Event::PointerMoved(at)],
            58 => vec![button(true)],
            59 => vec![button(false)],
            _ => Vec::new(),
        });
        let short = below(&h) - end;
        match i {
            0..30 => {}
            30..60 => assert!(short > 1000., "left the end: {short}"),
            60 => assert!(short.abs() < 1., "one click is {short} short"),
            // What a frame adds is scrolled to in the next one.
            _ => assert!(short < 100., "line {i} is {short} below"),
        }
        assert!(i < 60 || h.with_layout(|l| l.at_bottom), "line {i}");
    }
    h.s.live.clear();
    h.settle();
    assert!(h.with_layout(|l| l.at_bottom));
}

/// The wheel still glides from its last turn when the pill is clicked.
#[test]
fn a_jump_to_the_end_ends_a_turn_of_the_wheel() {
    let at = pos2(450., 681.);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for wait in [5, 8, 12] {
        let mut h = Harness::new(chat(700));
        for _ in 0..150 {
            h.frame(Vec::new());
        }
        h.frame(wheel(2500.));
        h.frame(vec![egui::Event::PointerMoved(at)]);
        for _ in 0..wait {
            h.frame(Vec::new());
        }
        h.frame(vec![button(true)]);
        let before = h.with_layout(|l| l.offset);
        h.frame(vec![button(false)]);
        if wait == 5 {
            assert!(h.with_layout(|l| l.offset) < before, "it glides");
        }
        for frame in 0..40 {
            h.frame(Vec::new());
            assert!(h.with_layout(|l| l.at_bottom), "{wait}: frame {frame}");
        }
        // The next turn is a new one.
        h.frame(wheel(300.));
        h.settle();
        let up = h.with_layout(|l| l.end - l.offset);
        assert!((up - 300.).abs() < 2., "{up}");
    }
}
