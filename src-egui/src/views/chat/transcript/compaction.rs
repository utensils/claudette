//! The divider a context compaction leaves in the timeline and the summary
//! the agent went on from.

use egui::{Frame, Galley, Id, Margin, Rect, Response, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

use crate::backend::turn::notes::{COMPACTION, SUMMARY};
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::{icons, primitives::radius, text_search};

#[derive(Debug, PartialEq, Eq)]
struct Compaction<'a> {
    trigger: &'a str,
    before: u64,
    after: u64,
    millis: u64,
}

fn parse(content: &str) -> Option<Compaction<'_>> {
    let mut parts = content.strip_prefix(COMPACTION)?.split(':');
    let trigger = parts.next()?;
    let mut number = || parts.next()?.trim().parse().ok();
    Some(Compaction {
        trigger,
        before: number()?,
        after: number()?,
        millis: number()?,
    })
}

/// Draws `content` if it is one of the two stored rows.
pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, id: &str, content: &str) -> bool {
    if let Some(c) = parse(content) {
        divider(ui, t, &c);
    } else if let Some(body) = content.strip_prefix(SUMMARY) {
        summary(ui, t, id, body);
    } else {
        return false;
    }
    true
}

pub(super) fn owns(content: &str) -> bool {
    content.starts_with(SUMMARY) || parse(content).is_some()
}

/// A hairline either side of an icon and up to two pieces of text.
fn rule(
    ui: &mut Ui,
    t: &ThemeTokens,
    icon: &str,
    label: &str,
    extra: &str,
    sense: Sense,
) -> Response {
    let c = &t.c;
    let font = mono(11., Weight::Regular);
    let layout = |ui: &Ui, s: &str, fg| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), fg);
    let label = layout(ui, label, c.text_dim);
    let extra: Option<Arc<Galley>> = (!extra.is_empty()).then(|| layout(ui, extra, c.text_faint));
    let content = 14. + 6. + label.size().x + extra.as_ref().map_or(0., |g| 6. + g.size().x);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 16.), sense);
    let left = (rect.center().x - content / 2.).max(rect.left()).round();
    let line = Stroke::new(1., c.divider);
    let y = rect.center().y;
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if left - 8. > rect.left() {
        p.hline(rect.left()..=left - 8., y, line);
        p.hline(left + content + 8.0..=rect.right(), y, line);
    }
    let glyph = Rect::from_center_size(pos2(left + 7., y), Vec2::splat(14.));
    icons::paint(&p, glyph, icon, c.text_dim);
    let mut x = left + 20.;
    for (galley, fg) in [(Some(label), c.text_dim), (extra, c.text_faint)] {
        if let Some(galley) = galley {
            let w = galley.size().x;
            p.galley(pos2(x, y - galley.size().y / 2.), galley, fg);
            x += w + 6.;
        }
    }
    resp
}

fn divider(ui: &mut Ui, t: &ThemeTokens, c: &Compaction) {
    let trigger = tr(
        "chat",
        match c.trigger {
            "manual" => "compaction_trigger_manual",
            "auto" | "threshold" => "compaction_trigger_automatic",
            "overflow" => "compaction_trigger_overflow",
            "codex" => "compaction_trigger_codex",
            _ => "compaction_trigger_unknown",
        },
    );
    // Codex reports that it compacted, not what it saved.
    let known = c.before + c.after + c.millis > 0;
    let count = |n: u64| crate::format::format_count(n as f64);
    let arrow = match known {
        true => format!("{} → {}", count(c.before), count(c.after)),
        false => String::new(),
    };
    ui.add_space(12.);
    let resp = rule(
        ui,
        t,
        "cut",
        tr("chat", "compaction_label"),
        &arrow,
        Sense::hover(),
    );
    ui.add_space(12.);
    resp.on_hover_ui(|ui| {
        let tip = if known {
            let secs = (c.millis + 500) / 1000;
            let duration = if secs < 60 {
                tf("chat", "compaction_duration_seconds", &[("seconds", &secs)])
            } else {
                let (m, s) = (secs / 60, secs % 60);
                let args: [(&str, &dyn std::fmt::Display); 2] = [("minutes", &m), ("seconds", &s)];
                tf("chat", "compaction_duration_minutes", &args)
            };
            let line = |key, n| tf("chat", key, &[("tokens", &crate::format::group_digits(n))]);
            [
                tf(
                    "chat",
                    "compaction_title_with_duration",
                    &[("trigger", &trigger), ("duration", &duration)],
                ),
                String::new(),
                line("compaction_tokens_before", c.before),
                line("compaction_tokens_after", c.after),
                line("compaction_tokens_freed", c.before.saturating_sub(c.after)),
            ]
            .join("\n")
        } else {
            tf("chat", "compaction_title", &[("trigger", &trigger)])
        };
        ui.label(tip);
    });
}

fn summary(ui: &mut Ui, t: &ThemeTokens, id: &str, body: &str) {
    let key = Id::unique(("compaction-summary", id));
    let found = text_search::reveal(body);
    let open = found || ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let label = tr("chat", "pre_compaction_summary");
    ui.add_space(12.);
    let icon = if open {
        "chevron-down"
    } else {
        "chevron-right"
    };
    let resp = rule(ui, t, icon, label, "", Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), resp.rect, 4., t);
    }
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        && !found
    {
        super::hold::hold(ui);
        ui.data_mut(|d| d.insert_temp(key, !open));
    }
    if open {
        ui.add_space(8.);
        Frame::NONE
            .fill(t.c.chat_system_bg)
            .stroke(Stroke::new(1., t.c.divider))
            .corner_radius(radius(6.))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                text_search::plain(ui, body, sans(12., Weight::Regular), t.c.text_dim, 18.);
            });
    }
    ui.add_space(12.);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_stored_rows_and_leaves_others_alone() {
        assert_eq!(
            parse("COMPACTION:auto:1000:200:5"),
            Some(Compaction {
                trigger: "auto",
                before: 1000,
                after: 200,
                millis: 5
            })
        );
        assert!(parse("COMPACTION:auto").is_none());
        assert!(owns("SYNTHETIC_SUMMARY:\nEarlier"));
        assert!(!owns("Agent stopped"));
        assert!(crate::ui::icons::exists("cut"));
    }
}
