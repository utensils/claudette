//! "Plan usage left" strip: a level 2 surface with a caption, one
//! segment per provider (its tightest window) and a tail with the reading
//! age, refresh and Open usage. Bars show what is left.

use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::backend::Command;
use crate::backend::usage::{
    ProviderUsage, UsageBand, UsageProvider, is_usage_stale, percent_left, reading_age_label,
    tightest_bucket, usage_band,
};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{paint_edge_highlight, paint_focus_ring, radius, truncated};

use super::{baseline, text_width};

const SEG_MIN_W: f32 = 220.0;
const ROW_H: f32 = 44.0;

/// Segments per row: `flex: 1 1 0; min-width: 220px` in a wrapping row.
pub fn segments_per_row(width: f32, count: usize) -> usize {
    ((width / SEG_MIN_W).floor() as usize).clamp(1, count.max(1))
}

fn head_font() -> egui::FontId {
    sans(Type::Caption.size(), Weight::Medium)
}

fn ghost_font() -> egui::FontId {
    sans(Type::Caption.size(), Weight::Medium)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let providers = s.usage.providers();
    let w = ui.available_width();
    let now = now_ms();
    let age = s
        .usage
        .oldest_fetched_ms()
        .map(|ms| (reading_age_label(ms, now), is_usage_stale(ms, now)));

    // Strip head: padding 0 12 0 16.
    let title = tr("settings", "usage_left_title");
    let head_w = 16.0 + text_width(ui, title, head_font()) + 12.0;
    // Tail: padding 0 8 0 12, gap 4; age has a 4px right margin.
    let open_w = open_button_width(ui);
    let age_w = age
        .as_ref()
        .map(|(a, _)| text_width(ui, a, mono(Type::Micro.size(), Weight::Regular)) + 4.0 + 4.0)
        .unwrap_or(0.0);
    let tail_w = 12.0 + age_w + 26.0 + 4.0 + open_w + 8.0;
    // At high text zoom the minimum provider width can be larger than
    // the gap between the label and actions. Give them a shared header.
    let room = w - 2. - head_w - tail_w;
    let stacked = room < SEG_MIN_W;
    let segs_w = if stacked { w - 2. } else { room };
    let per_row = segments_per_row(segs_w, providers.len());
    let rows = providers.len().div_ceil(per_row);
    // A reopened sidebar at high zoom can leave less space than the
    // caption and the actions together. Keep both hit targets clear.
    let split = room < 0.;
    let header_h = if split {
        72.
    } else if stacked {
        ROW_H
    } else {
        0.
    };
    let h = ROW_H * rows as f32 + header_h + 2.;

    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter().clone();
    let r = t.radii.lg;
    p.rect(
        rect,
        radius(r),
        t.c.surface_raised,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(1.0);

    let cy = if split {
        inner.top() + 20.
    } else if stacked {
        inner.top() + ROW_H * 0.5
    } else {
        inner.center().y
    };
    // Head and actions share a baseline.
    let head = p.layout_no_wrap(title.into(), head_font(), t.c.text_muted);
    p.galley(
        pos2(inner.left() + 16.0, cy - head.size().y / 2.0),
        head,
        t.c.text_muted,
    );

    let segs = Rect::from_min_size(
        pos2(
            if stacked {
                inner.left()
            } else {
                inner.left() + head_w
            },
            inner.top() + header_h,
        ),
        vec2(segs_w, inner.height() - header_h),
    );
    for (row, chunk) in providers.chunks(per_row).enumerate() {
        let seg_w = segs.width() / chunk.len() as f32;
        for (i, provider) in chunk.iter().enumerate() {
            let seg = Rect::from_min_size(
                pos2(
                    segs.left() + i as f32 * seg_w,
                    segs.top() + row as f32 * ROW_H,
                ),
                vec2(seg_w, ROW_H),
            );
            segment(
                ui,
                s,
                t,
                seg,
                *provider,
                [!stacked || i > 0, stacked || row > 0],
                now,
            );
        }
    }

    // Tail: left rule, then age · refresh · Open usage.
    let tail = Rect::from_min_size(
        pos2(inner.right() - tail_w, inner.top()),
        vec2(tail_w, if stacked { ROW_H } else { inner.height() }),
    );
    if !stacked {
        p.vline(
            tail.left() - 0.5,
            tail.y_range(),
            Stroke::new(1.0, t.c.divider),
        );
    }
    let cy = if split { inner.top() + 50. } else { cy };
    let mut x = if split {
        inner.left() + 16.
    } else {
        tail.left() + 12.
    };
    if let Some((label, stale)) = age {
        let color = if stale {
            t.c.accent_warning
        } else {
            t.c.text_dim
        };
        let g = p.layout_no_wrap(label, mono(Type::Micro.size(), Weight::Regular), color);
        p.galley(pos2(x, cy - g.size().y / 2.0), g.clone(), color);
        x += g.size().x + 4.0 + 4.0;
    }
    let refresh = Rect::from_min_size(pos2(x, cy - 13.0), vec2(26.0, 26.0));
    let resp = ghost(ui, t, refresh, "usage-refresh", |p, rect, fg| {
        icons::paint(
            p,
            Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
            "refresh",
            fg,
        );
    })
    .on_hover_text(tr("settings", "usage_panel_refresh"));
    if resp.clicked() {
        s.send(Command::LoadUsage { force: true });
    }
    x += 26.0 + 4.0;
    let open = Rect::from_min_size(pos2(x, cy - 13.0), vec2(open_w, 26.0));
    let resp = ghost(ui, t, open, "usage-open", |p, rect, fg| {
        let g = p.layout_no_wrap(open_label(), ghost_font(), fg);
        let gx = rect.left() + 8.0;
        let gw = g.size().x;
        p.galley(pos2(gx, rect.center().y - g.size().y / 2.0), g, fg);
        icons::paint(
            p,
            Rect::from_min_size(
                pos2(gx + gw + 4.0, rect.center().y - 6.0),
                Vec2::splat(12.0),
            ),
            "arrow-up-right",
            fg,
        );
    });
    if resp.clicked() {
        s.act(Action::OpenUsage);
    }

    paint_edge_highlight(&p, rect, r, t.c.edge_highlight);
}

fn open_label() -> String {
    format!("{} ", tr("settings", "usage_left_open"))
}

/// `Open usage` + trailing space, 4px gap, 12px arrow, 8px side padding.
fn open_button_width(ui: &Ui) -> f32 {
    8.0 + text_width(ui, &open_label(), ghost_font()) + 4.0 + 12.0 + 8.0
}

/// A small ghost button painted into `rect`.
fn ghost(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    id: &str,
    paint: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let resp = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if hovered {
        p.rect_filled(rect, radius(t.radii.md), t.c.hover_bg);
    }
    let fg = if hovered {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    paint(p, rect, fg);
    if resp.has_focus() {
        paint_focus_ring(p, rect, t.radii.md, t);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn band_color(t: &ThemeTokens, band: UsageBand, stale: bool, fill: bool) -> Color32 {
    if stale {
        return if fill { t.c.text_faint } else { t.c.text_dim };
    }
    match band {
        UsageBand::Ok if fill => t.c.data_base,
        UsageBand::Ok => t.c.text_primary,
        UsageBand::Warn => t.c.accent_warning,
        UsageBand::Stop => t.c.status_stopped,
    }
}

fn segment(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    rect: Rect,
    provider: UsageProvider,
    [left_rule, top_rule]: [bool; 2],
    now: i64,
) {
    let p = ui.painter().clone();
    // `box-shadow: -1px 0 0 divider, 0 -1px 0 divider`.
    if left_rule {
        p.vline(
            rect.left() - 0.5,
            rect.y_range(),
            Stroke::new(1.0, t.c.divider),
        );
    }
    if top_rule {
        p.hline(
            rect.x_range(),
            rect.top() - 0.5,
            Stroke::new(1.0, t.c.divider),
        );
    }
    let reading = s.usage.reading(provider);
    let ready =
        matches!(&reading, ProviderUsage::Ready {buckets,..} if tightest_bucket(buckets).is_some());
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("usage-seg", provider.name())),
        if ready {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ready && resp.hovered() {
        p.rect_filled(rect, 0.0, t.c.hover_bg);
    }
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    if resp.has_focus() {
        paint_focus_ring(&p, rect.shrink(4.), t.radii.sm, t);
    }
    let cy = rect.center().y;
    let right = rect.right() - 12.0;
    let mut x = rect.left() + 12.0;
    let name_font = sans(Type::BodyStrong.size(), Weight::Medium);
    let name = p.layout_no_wrap(provider.name().into(), name_font, t.c.text_primary);
    p.galley(
        pos2(x, cy - name.size().y / 2.0),
        name.clone(),
        t.c.text_primary,
    );
    x += name.size().x + 8.0;
    let caption = sans(Type::Caption.size(), Weight::Regular);

    match reading {
        ProviderUsage::Reading => {
            let name = provider.name();
            let msg = tf("settings", "usage_left_reading", &[("name", &name)]);
            let g = truncated(ui, &msg, caption, t.c.text_muted, right - x);
            p.galley(pos2(x, cy - g.size().y / 2.0), g, t.c.text_muted);
        }
        ProviderUsage::Message { text, sign_in, .. } => {
            let text = if sign_in {
                tr("settings", "usage_left_signed_out_short").to_owned()
            } else {
                text
            };
            let sign_in_label = tr("settings", "usage_left_sign_in");
            let link_w = if sign_in {
                text_width(ui, sign_in_label, caption.clone()) + 8.0
            } else {
                0.0
            };
            let g = truncated(
                ui,
                &text,
                caption.clone(),
                t.c.text_muted,
                right - x - link_w,
            );
            let gw = g.size().x;
            p.galley(pos2(x, cy - g.size().y / 2.0), g, t.c.text_muted);
            if sign_in {
                let lx = x + gw + 8.0;
                let lg = p.layout_no_wrap(sign_in_label.into(), caption, t.c.text_primary);
                let lr = Rect::from_min_size(pos2(lx, cy - lg.size().y / 2.0), lg.size());
                p.galley(lr.min, lg, t.c.text_primary);
                p.hline(
                    lr.x_range(),
                    lr.bottom() + 1.5,
                    Stroke::new(1.0, t.c.text_faint),
                );
                let link = ui
                    .interact(
                        lr,
                        ui.scope_id().with(("usage-sign-in", provider.name())),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if link.has_focus() {
                    paint_focus_ring(&p, lr, t.radii.sm, t);
                }
                if link.clicked() {
                    s.act(Action::OpenUsage);
                }
            }
            resp.on_hover_text(text);
        }
        ProviderUsage::Ready {
            fetched_at_ms,
            buckets,
            ..
        } => {
            let Some(head) = tightest_bucket(&buckets) else {
                let none = tr("settings", "usage_left_no_limit");
                let g = p.layout_no_wrap(none.into(), caption, t.c.text_muted);
                p.galley(pos2(x, cy - g.size().y / 2.0), g, t.c.text_muted);
                return;
            };
            let left = percent_left(head);
            let band = usage_band(left);
            let stale = is_usage_stale(fetched_at_ms, now);
            let pct_color = band_color(t, band, stale, false);
            let pct = p.layout_no_wrap(
                format!("{left}%"),
                mono(Type::BodyStrong.size(), Weight::Medium),
                pct_color,
            );
            let pct_y = cy - pct.size().y / 2.0;
            p.galley(pos2(x, pct_y), pct.clone(), pct_color);
            x += pct.size().x + 3.0;
            let word = tr("settings", "usage_left_word");
            let lw = p.layout_no_wrap(word.into(), caption.clone(), t.c.text_muted);
            // Shares the percentage's baseline.
            let base = pct_y + baseline(&pct);
            let la = baseline(&lw);
            p.galley(pos2(x, base - la), lw.clone(), t.c.text_muted);
            x += lw.size().x + 8.0;
            let track = Rect::from_min_size(pos2(x, cy - 2.0), vec2(48.0, 4.0));
            p.rect_filled(track, radius(2.0), t.c.data_track);
            if left > 0 {
                let fill = Rect::from_min_size(track.min, vec2(48.0 * left as f32 / 100.0, 4.0));
                // `overflow: hidden` on the rounded track.
                p.rect_filled(fill, radius(2.0), band_color(t, band, stale, true));
            }
            x += 48.0 + 8.0;
            let cap = match &head.secondary_text {
                Some(sec) => format!("{} · {sec}", head.label),
                None => head.label.clone(),
            };
            if right > x {
                let g = truncated(ui, &cap, caption, t.c.text_dim, right - x);
                p.galley(pos2(x, cy - g.size().y / 2.0), g, t.c.text_dim);
            }
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let resp = resp.on_hover_ui(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for b in &buckets {
                    let fig = if b.is_bounded {
                        Some(percent_left(b))
                    } else {
                        None
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(&b.label)
                                .font(caption_font())
                                .color(t.c.text_muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (txt, color) = match fig {
                                Some(v) => (
                                    format!("{v}%"),
                                    match usage_band(v) {
                                        UsageBand::Ok => t.c.text_primary,
                                        UsageBand::Warn => t.c.accent_warning,
                                        UsageBand::Stop => t.c.status_stopped,
                                    },
                                ),
                                None => (
                                    tr("settings", "usage_left_no_limit").into(),
                                    t.c.text_primary,
                                ),
                            };
                            ui.label(
                                egui::RichText::new(txt)
                                    .font(mono(Type::Caption.size(), Weight::Regular))
                                    .color(color),
                            );
                        });
                    });
                    if let Some(sec) = &b.secondary_text {
                        ui.label(
                            egui::RichText::new(sec)
                                .font(mono(Type::Micro.size(), Weight::Regular))
                                .color(t.c.text_dim),
                        );
                    }
                }
            });
            if resp.clicked() {
                s.act(Action::OpenUsage);
            }
        }
    }
}

fn caption_font() -> egui::FontId {
    sans(Type::Caption.size(), Weight::Regular)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_keep_their_space_when_zoomed() {
        use crate::theme::{self, ThemeRegistry};
        let mut s = AppState::default();
        let ctx = egui::Context::default();
        let t = ThemeRegistry::load().get(theme::DEFAULT_LIGHT);
        ctx.set_fonts(theme::fonts::definitions());
        ctx.global_style_mut(|style| theme::visuals::apply(style, &t));
        s.usage.providers = vec![UsageProvider::Claude, UsageProvider::Codex];
        s.usage.apply(
            UsageProvider::Claude,
            ProviderUsage::Message {
                text: "Signed out".into(),
                sign_in: true,
                retry: true,
            },
        );
        s.usage.apply(
            UsageProvider::Codex,
            ProviderUsage::Ready {
                fetched_at_ms: now_ms() - 7200000,
                buckets: vec![claudette::usage::UsageBucket {
                    key: "weekly".into(),
                    label: "Weekly".into(),
                    utilization: 0.25,
                    primary_text: String::new(),
                    secondary_text: None,
                    is_bounded: true,
                    exhausted: false,
                }],
                meta: Default::default(),
            },
        );
        for w in [404., 490., 1200.] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 360.))),
                    ..Default::default()
                },
                |ui| show(ui, &mut s, &t),
            );
            out.textures_delta.clear();
            let find = |text: &str| {
                out.shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(x) if x.galley.job.text == text && !x.galley.elided => {
                            Some(x.galley.rect.translate(x.pos.to_vec2()))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing or truncated {text} at {w}"))
            };
            let head = find("Plan usage left");
            let open = find("Open usage ");
            let reading = find("75%");
            let message = find("Signed out");
            assert!(find("Sign in").left() > message.right() && open.left() > head.right());
            assert!(reading.left() > find("Codex").right());
            if w < 500. {
                assert!(reading.top() > open.bottom() && message.top() > head.bottom());
                assert!(find("Weekly").right() < w);
            } else {
                assert!(reading.y_range().intersects(head.y_range()));
            }
        }
    }

    #[test]
    fn segments_wrap_at_220px() {
        // ~388px of segment space holds one per row.
        assert_eq!(segments_per_row(388.0, 3), 1);
        assert_eq!(segments_per_row(660.0, 3), 3);
        assert_eq!(segments_per_row(500.0, 3), 2);
        assert_eq!(segments_per_row(2000.0, 1), 1);
        assert_eq!(segments_per_row(100.0, 3), 1);
    }
}
