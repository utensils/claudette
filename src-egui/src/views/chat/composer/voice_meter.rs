//! The input level and recording time beside the mic (`VoiceMeter`).
use super::*;
use crate::backend::voice::controller::Indicator;

/// Seconds a bar takes to reach a new level: macOS can deliver audio only
/// ten times a second.
const EASE: f32 = 0.1;
/// Bar height when the system asks for reduced motion.
const STILL: f32 = 8.;

fn time(secs: u64) -> String {
    match secs {
        0 => "0s".into(),
        secs => crate::views::chat::transcript::elapsed(secs as i64 * 1000),
    }
}

/// Draws the pill ending at `right` while `cs` records. Returns its left edge.
pub(super) fn show(
    ui: &mut Ui,
    s: &AppState,
    t: &ThemeTokens,
    cs: &str,
    bar: Rect,
    right: f32,
) -> Option<f32> {
    if s.voice.indicator(cs) != Indicator::Listening {
        return None;
    }
    let meter = s.voice.meter.as_ref()?;
    let text = time(meter.started.elapsed().as_secs());
    let label =
        ui.painter()
            .layout_no_wrap(text.clone(), sans(11., Weight::Regular), t.c.text_muted);
    let r = Rect::from_min_size(
        pos2(right - 38. - label.size().x, bar.center().y - 14.),
        vec2(38. + label.size().x, 28.),
    );
    let id = ui.scope_id().with("composer-voice-meter");
    ui.interact(r, id, Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &text));
    // With reduced motion the bars sit still at mid height (`VoiceMeter`).
    let (center, outer) = if crate::theme::motion::still(ui.ctx()) {
        (STILL, STILL)
    } else {
        let (center, outer) = meter.bars();
        (
            ui.ctx().animate_value_with_time(id.with(0), center, EASE),
            ui.ctx().animate_value_with_time(id.with(1), outer, EASE),
        )
    };
    let p = ui.painter();
    p.rect(
        r,
        radius(t.radii.md),
        t.c.hover_bg_subtle,
        Stroke::new(1., t.c.divider),
        StrokeKind::Inside,
    );
    for (i, h) in [outer, center, outer].into_iter().enumerate() {
        let x = r.left() + 8. + i as f32 * 5.;
        p.rect_filled(
            Rect::from_center_size(pos2(x + 1.5, r.center().y), vec2(3., h)),
            radius(2.),
            t.c.accent_primary,
        );
    }
    p.galley(
        pos2(r.left() + 30., r.center().y - label.size().y / 2.),
        label,
        t.c.text_muted,
    );
    Some(r.left())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::voice::{self, VoiceAction, VoiceUpdate};

    /// Heights of the bars and the texts one settled frame draws.
    fn draw(s: &AppState, cs: &str) -> (Vec<f32>, Vec<String>) {
        draw_with(s, cs, false)
    }

    fn draw_with(s: &AppState, cs: &str, still: bool) -> (Vec<f32>, Vec<String>) {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        crate::theme::motion::set(&ctx, still);
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let bar = Rect::from_min_size(pos2(0., 0.), vec2(600., 44.));
            show(ui, s, &t, cs, bar, 500.);
        });
        out.textures_delta.clear();
        let (mut bars, mut texts) = (Vec::new(), Vec::new());
        for shape in out.shapes {
            match shape.shape {
                egui::Shape::Rect(r) if r.rect.width() == 3. => bars.push(r.rect.height()),
                egui::Shape::Text(g) => texts.push(g.galley.text().to_owned()),
                _ => {}
            }
        }
        (bars, texts)
    }

    #[test]
    fn the_meter_follows_the_voice_only_while_that_chat_records() {
        let mut s = AppState::default();
        let click = || VoiceAction::Toggle {
            chat_session_id: "a".into(),
            caret: None,
        };
        let level = |level| VoiceUpdate::Level {
            generation: 1,
            level,
        };
        voice::apply(&mut s, click());
        voice::apply_update(&mut s, level(0.4));
        assert_eq!(draw(&s, "a"), (vec![], vec![]), "still starting");
        voice::apply_update(&mut s, VoiceUpdate::Started { generation: 1 });
        assert_eq!(draw(&s, "a"), (vec![4.; 3], vec!["0s".to_owned()]));
        for _ in 0..60 {
            voice::apply_update(&mut s, level(0.4));
        }
        assert_eq!(draw(&s, "a").0, [12.5, 14., 12.5]);
        assert_eq!(draw_with(&s, "a", true).0, [8.; 3], "reduced motion");
        assert_eq!(draw(&s, "b"), (vec![], vec![]));
        voice::apply_update(
            &mut s,
            VoiceUpdate::Level {
                generation: 0,
                level: 0.,
            },
        );
        assert_eq!(draw(&s, "a").0[1], 14., "another session's level");
        voice::apply(&mut s, click());
        assert_eq!(draw(&s, "a"), (vec![], vec![]), "stopped");
    }

    #[test]
    fn recording_time_starts_at_zero() {
        assert_eq!(time(0), "0s");
        assert_eq!(time(65), "1m 5s");
    }
}
