//! A subagent row has chevron, state, title and inline figures on row one.
//! Row two shares its left edge with the title.
use super::model::CardData;
use super::{ThemeTokens, Ui, icons, radius};
use crate::backend::turn::progress::model_family;
use crate::i18n::tf;
use crate::theme::fonts::Type;
use crate::ui::agent_status;
use crate::ui::primitives::truncated;
use crate::ui::text_search;
use egui::{Color32, Rect, Response, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

pub(in crate::views::chat) fn label(id: &str) -> String {
    // A bare alias gives no reliable version. Keep provider names intact.
    let raw = id.trim();
    let lower = raw.to_ascii_lowercase();
    let canonical = lower
        .strip_suffix(']')
        .and_then(|s| s.rsplit_once('['))
        .map_or(lower.as_str(), |(name, _)| name);
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let id = canonical
        .rsplit_once('-')
        .filter(|(_, date)| date.len() == 8 && numeric(date))
        .map_or(canonical, |(name, _)| name);
    let Some(family) = model_family(id) else {
        return raw.into();
    };
    let mut title = family.to_string();
    title[..1].make_ascii_uppercase();
    if id == family {
        return title;
    }
    let Some(rest) = id
        .strip_prefix("claude-")
        .and_then(|s| s.strip_prefix(family))
        .and_then(|s| s.strip_prefix('-'))
    else {
        return raw.into();
    };
    if numeric(rest) {
        return format!("{title} {rest}");
    }
    if let Some((major, minor)) = rest.split_once('-')
        && numeric(major)
        && numeric(minor)
    {
        return format!("{title} {major}.{minor}");
    }
    raw.into()
}

pub(in crate::views) fn chip(
    ui: &Ui,
    t: &ThemeTokens,
    slot: Rect,
    model: &str,
    inherited: bool,
) -> f32 {
    let c = &t.c;
    let color = if inherited {
        c.text_muted
    } else {
        c.text_primary
    };
    let swatch = match model_family(model) {
        Some("opus") => c.accent_tertiary,
        Some("sonnet") => c.badge_plan,
        Some("haiku") => crate::theme::mix(c.badge_done, c.text_muted, 0.6),
        Some("fable") => crate::theme::mix(c.accent_warning, c.text_muted, 0.45),
        _ => c.text_muted,
    };
    let text = truncated(
        ui,
        &label(model),
        Type::Micro.font(),
        color,
        slot.width() - 24.,
    );
    let r = Rect::from_min_size(slot.min, vec2((text.size().x + 24.).min(slot.width()), 16.));
    let p = ui.painter().with_clip_rect(slot.intersect(ui.clip_rect()));
    let stroke = Stroke::new(1., c.divider);
    if inherited {
        let mut edge = Vec::new();
        let round = egui::epaint::RoundedRect::new(r.shrink(0.5), t.radii.md - 0.5);
        egui::epaint::tessellator::path::rounded_rectangle(&mut edge, round);
        edge.extend(edge.first().copied());
        p.extend(egui::Shape::dashed_line(&edge, stroke, 3., 2.));
    } else {
        p.rect(
            r,
            radius(t.radii.md),
            c.surface_raised,
            stroke,
            StrokeKind::Inside,
        );
    }
    p.rect_filled(
        Rect::from_center_size(pos2(r.left() + 9., r.center().y), Vec2::splat(6.)),
        1.,
        swatch,
    );
    p.galley(
        pos2(r.left() + 17., r.center().y - text.size().y / 2.),
        text,
        color,
    );
    r.right()
}

pub(in crate::views) fn text_row(
    ui: &Ui,
    bounds: Rect,
    text: &str,
    ty: Type,
    color: Color32,
) -> f32 {
    if bounds.width() < 8. {
        return bounds.left();
    }
    let y = bounds.center().y;
    let g = text_search::truncated(ui, text, ty.font(), color, bounds.width(), y);
    let end = bounds.left() + g.size().x;
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(bounds))
        .galley(
            pos2(bounds.left(), bounds.center().y - g.size().y / 2.),
            g,
            color,
        );
    end
}

fn detailed(d: &CardData) -> bool {
    d.model.is_some() || d.kind.is_some() || d.latest.is_some() || !d.result.is_empty()
}

pub(super) fn height(d: &CardData) -> f32 {
    if detailed(d) || d.quiet.is_some() {
        54.
    } else {
        36.
    }
}

pub(in crate::views) fn took(ms: i64) -> String {
    crate::views::chat::transcript::elapsed(ms)
}

/// The sparkline: the newest bar is a step brighter.
fn sparkline(p: &egui::Painter, t: &ThemeTokens, at: egui::Pos2, counts: &[u16]) {
    let max = counts.iter().copied().max().unwrap_or(1).max(1);
    for (i, n) in counts.iter().enumerate() {
        let h = match n {
            0 => 1.,
            n => (f32::from(*n) / f32::from(max) * 14.).round().max(2.),
        };
        let left = at.x + i as f32 * 6. + 0.5;
        let bar = Rect::from_min_max(pos2(left, at.y + 14. - h), pos2(left + 4.5, at.y + 14.));
        let color = if i + 1 == counts.len() {
            t.c.text_muted
        } else {
            t.c.data_base
        };
        p.rect_filled(bar, 0., color);
    }
}

/// The two-line row. `open` is `None` where it cannot fold.
pub(super) fn header(
    ui: &mut Ui,
    t: &ThemeTokens,
    width: f32,
    d: &CardData,
    open: Option<bool>,
) -> Response {
    let c = &t.c;
    let sense = if open.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(width.max(24.), height(d)), sense);
    if open.is_some() && (resp.hovered() || resp.has_focus()) {
        let stroke = if resp.has_focus() {
            Stroke::new(1., c.accent_primary)
        } else {
            Stroke::NONE
        };
        ui.painter().rect(
            r.expand2(vec2(11., 0.)),
            radius(t.radii.md),
            c.hover_bg_subtle,
            stroke,
            StrokeKind::Inside,
        );
    }
    let cy = r.top() + 18.;
    let mut x = r.left();
    if let Some(open) = open {
        let at = Rect::from_center_size(pos2(x + 5., cy), Vec2::splat(10.));
        icons::text_chevron(ui.painter(), at, !open, c.text_faint);
        x += 18.;
    }
    let size = agent_status::GlyphSize::X1;
    let glyph = Rect::from_min_size(pos2(x, cy - size.side() / 2.), Vec2::splat(size.side()));
    agent_status::paint(ui, glyph, t, d.state.glyph(), size, true);
    x = glyph.right() + 8.;

    // The numbers, from the right. The least telling go first when the
    // title needs the room.
    let tokens = d.tokens.map(|n| crate::format::format_count(n as f64));
    let mut figures: Vec<(String, Color32, f32)> = Vec::new();
    if let Some(ms) = d.elapsed.filter(|ms| *ms > 0) {
        // Five digits wide, so the rows of a group line up.
        figures.push((took(ms), c.text_primary, 34.5));
    }
    if let Some(n) = &tokens {
        figures.push((n.clone(), c.text_muted, 0.));
    }
    if let Some(n) = d.calls {
        let calls = tf("chat", "agent_calls", &[("count", &n)]);
        figures.push((calls, c.text_muted, 0.));
    }
    let mut end = r.right();
    let room = |end: f32, w: f32| end - w - 12. - x >= 100.;
    let mut fits = true;
    for (text, color, least) in figures {
        let g = ui.painter().layout_no_wrap(text, Type::Meta.font(), color);
        let w = g.size().x.max(least);
        fits &= room(end, w);
        if !fits {
            break;
        }
        ui.painter()
            .galley(pos2(end - g.size().x, cy - g.size().y / 2.), g, color);
        end -= w + 12.;
    }
    if let Some(counts) = d.spark.filter(|_| fits && room(end, 48.)) {
        end -= 48.;
        sparkline(ui.painter(), t, pos2(end, cy - 7.), &counts);
        end -= 12.;
    }
    text_row(
        ui,
        Rect::from_min_max(pos2(x, cy - 10.), pos2(end, cy + 10.)),
        &d.title,
        Type::BodyStrong,
        c.text_primary,
    );

    let y = r.top() + 30.;
    let slot = |left: f32, right: f32| Rect::from_min_max(pos2(left, y), pos2(right, y + 16.));
    let mut right = r.right();
    if let Some(quiet) = &d.quiet {
        let g = ui
            .painter()
            .layout_no_wrap(quiet.clone(), Type::Meta.font(), c.accent_warning);
        right -= g.size().x;
        let at = pos2(right, y + 8. - g.size().y / 2.);
        ui.painter().galley(at, g, c.accent_warning);
        right -= 8.;
    }
    let span = (right - x).max(0.);
    let root = super::root(ui);
    let line = d.line(root.as_deref());
    let mut why = None;
    if let Some(model) = d.model
        && span >= 42.
    {
        let limit = if d.kind.is_some() || line.is_some() {
            (span * 0.53).max(65.).min(span)
        } else {
            span
        };
        let left = x;
        x = chip(ui, t, slot(x, x + limit), model, d.source == Some("parent"));
        why = d.why().map(|text| (slot(left, x), text));
        x += 8.;
    }
    if let Some(kind) = d.kind
        && right - x > 28.
    {
        let max = if line.is_some() && right - x > 98. {
            x + (right - x) * 0.45
        } else {
            right
        };
        x = text_row(ui, slot(x, max), kind, Type::Micro, c.text_muted) + 8.;
    }
    if let Some((line, result)) = line {
        if (d.kind.is_some() || d.model.is_some()) && right - x > 30. {
            x = text_row(ui, slot(x, right), "·", Type::Caption, c.text_faint) + 8.;
        }
        let (ty, color) = if result {
            (Type::Caption, c.text_muted)
        } else {
            (Type::Meta, c.text_dim)
        };
        text_row(ui, slot(x, right), &line, ty, color);
    }

    let aria = match open {
        Some(true) => tf(
            "chat",
            "agent_transcript_collapse_aria",
            &[("tool", &d.title)],
        ),
        Some(false) => tf(
            "chat",
            "agent_transcript_expand_aria",
            &[("tool", &d.title)],
        ),
        None => d.title.clone(),
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &aria));
    let over = |rect: Rect| resp.hover_pos().is_some_and(|p| rect.contains(p));
    let tip = match why {
        Some((rect, text)) if over(rect) => text,
        _ => format!("{} · {}", d.title, d.state.word()),
    };
    let resp = resp.on_hover_text(tip);
    if open.is_some() {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_the_reported_model_without_guessing_provider_versions() {
        for (model, expected) in [
            ("haiku", "Haiku"),
            ("claude-haiku-4-5-20251001[1m]", "Haiku 4.5"),
            ("claude-fable-5-2", "Fable 5.2"),
            ("claude-sonnet-5", "Sonnet 5"),
            ("gpt-5.5", "gpt-5.5"),
            ("custom-opus-backend", "custom-opus-backend"),
        ] {
            assert_eq!(label(model), expected);
        }
    }
}
