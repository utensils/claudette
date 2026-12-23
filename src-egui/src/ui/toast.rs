//! Toasts, with a solid backing to keep the tint legible over
//! code and a height budget so bursts cannot cover a narrow window.

use std::time::{Duration, Instant};

use egui::{Align2, Area, Context, Id, Order, Rect, Sense, Stroke, pos2, text::LayoutJob, vec2};

use crate::backend::ToastKind;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub created: Instant,
}

#[derive(Debug, Default)]
pub struct Toasts {
    items: Vec<ToastItem>,
    next_id: u64,
}

impl Toasts {
    pub fn push(&mut self, kind: ToastKind, message: impl Into<String>) {
        // Coalesce a burst of identical notifications (e.g. repeated saves).
        let message = message.into();
        self.items
            .retain(|i| i.message != message || i.kind != kind);
        self.next_id += 1;
        self.items.push(ToastItem {
            id: self.next_id,
            kind,
            message,
            created: Instant::now(),
        });
        if self.items.len() > 5 {
            self.items.remove(0);
        }
    }

    /// Let a pass reword messages before they are drawn.
    pub fn each_message(&mut self, f: impl FnMut(&mut String)) {
        self.items.iter_mut().map(|i| &mut i.message).for_each(f);
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn ttl(kind: ToastKind) -> Duration {
        match kind {
            ToastKind::Error => Duration::from_secs(7),
            // The toast timeout.
            _ => Duration::from_secs(5),
        }
    }

    pub fn show(&mut self, ctx: &Context, t: &ThemeTokens, inline_edit: bool) {
        self.items
            .retain(|i| i.created.elapsed() < Self::ttl(i.kind));
        if self.items.is_empty() {
            return;
        }
        let mut dismiss = None;
        let screen = ctx.content_rect();
        let inset = 16.0;
        let header = if cfg!(target_os = "macos") {
            t.layout.workspace_header_h
        } else {
            0.0
        };
        let width = (screen.width() - 2.0 * inset).clamp(80.0, 360.0);
        let budget = ((screen.height() - header - 2.0 * inset) * 0.38).max(40.0);
        let line = 18.6;
        let rows = (((budget - 18.0) / line).floor() as usize).clamp(1, 6);
        let mut visible = Vec::new();
        let mut max_width = 0.0_f32;
        let mut height = 0.0;
        for item in self.items.iter().rev() {
            let g = message_layout(
                ctx,
                &item.message,
                t.c.text_primary,
                width - 48.,
                rows,
                line,
            );
            let h = g.size().y.max(line) + 18.0;
            if !visible.is_empty() && height + h > budget {
                break;
            }
            height += h + 8.0;
            // A wrapped message fills the toast's 360px.
            max_width = max_width.max(if g.rows.len() > 1 {
                width
            } else {
                g.size().x + 48.0
            });
            visible.push((item, g, h));
        }
        // Let the filename field stay visible while showing a validation error.
        let mut y = if inline_edit {
            screen.bottom() - inset - (height - 8.0)
        } else {
            screen.top() + header + inset
        };
        for (item, g, h) in visible.into_iter().rev() {
            let progress = (item.created.elapsed().as_secs_f32() / 0.2).min(1.0);
            let offset = 8.0 * (1.0 - progress).powi(3);
            let size = vec2(max_width.min(width), h);
            let pos = pos2(screen.right() - inset - size.x, y - offset);
            let area = Area::new(Id::unique(("toast", item.id)))
                .order(Order::Foreground)
                .fixed_pos(pos)
                .movable(false)
                .default_size(size);
            area.show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                let p = ui.painter();
                p.add(t.shadow_md.to_egui().as_shape(r, 6));
                p.rect(
                    r,
                    6.0,
                    t.c.sidebar_bg.blend(t.c.selected_bg),
                    Stroke::new(1.0, t.c.divider),
                    egui::StrokeKind::Inside,
                );
                let close = Rect::from_center_size(
                    pos2(r.right() - 19.0, r.center().y),
                    egui::Vec2::splat(24.0),
                );
                let hover = resp.hovered() && ui.rect_contains_pointer(close);
                p.text(
                    close.center(),
                    Align2::CENTER_CENTER,
                    "×",
                    sans(14.0, Weight::Regular),
                    if hover {
                        t.c.text_primary
                    } else {
                        t.c.text_muted
                    },
                );
                if item.kind == ToastKind::Error {
                    p.vline(
                        r.left() + 2.0,
                        r.top() + 7.0..=r.bottom() - 7.0,
                        Stroke::new(2.0, t.c.status_stopped),
                    );
                }
                let elided = g.elided;
                p.galley(
                    pos2(r.left() + 13.0, r.center().y - g.size().y * 0.5),
                    g,
                    t.c.text_primary,
                );
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    dismiss = Some(item.id);
                }
                if hover {
                    resp.on_hover_text(crate::i18n::t("common", "toast_dismiss"));
                } else if elided {
                    resp.on_hover_text(&item.message);
                }
            });
            if progress < 1.0 {
                ctx.request_repaint();
            }
            y += h + 8.0;
        }
        if let Some(id) = dismiss {
            self.items.retain(|i| i.id != id);
        }
        // Wake exactly when the next toast expires, not on a fixed tick.
        if let Some(next) = self.next_expiry() {
            ctx.request_repaint_after(next);
        }
    }

    /// Time until the soonest toast expires.
    fn next_expiry(&self) -> Option<Duration> {
        self.items
            .iter()
            .map(|i| Self::ttl(i.kind).saturating_sub(i.created.elapsed()))
            .min()
            .map(|d| d.max(Duration::from_millis(10)))
    }
}

fn message_layout(
    ctx: &Context,
    message: &str,
    color: egui::Color32,
    width: f32,
    rows: usize,
    line: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple(
        message.to_string(),
        sans(Type::Caption.size(), Weight::Regular),
        color,
        width,
    );
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = false;
    for section in &mut job.sections {
        section.format.line_height = Some(line);
    }
    ctx.fonts_mut(|f| f.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_at_words_and_caps_unbroken_paths() {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let mut out = ctx.run_ui(Default::default(), |_| {
            let g = message_layout(
                &ctx,
                "Check the repository settings.",
                egui::Color32::WHITE,
                100.,
                4,
                18.6,
            );
            assert_eq!(g.rows[0].row.text().trim(), "Check the");
            let long = message_layout(&ctx, &"x".repeat(600), egui::Color32::WHITE, 100., 3, 18.6);
            assert_eq!(long.rows.len(), 3);
            assert!(long.elided && long.size().x <= 101.);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn duplicate_messages_refresh_without_hiding_other_errors() {
        let mut t = Toasts::default();
        t.push(ToastKind::Info, "Saved");
        t.push(ToastKind::Error, "Blocked");
        t.push(ToastKind::Info, "Saved");
        assert_eq!(t.items.len(), 2);
        assert_eq!(t.items[0].message, "Blocked");
        assert_eq!(t.items[1].id, 3);
    }

    #[test]
    fn wakes_at_the_soonest_expiry() {
        let mut t = Toasts::default();
        assert_eq!(t.next_expiry(), None);
        t.push(ToastKind::Error, "e");
        t.push(ToastKind::Info, "i");
        let next = t.next_expiry().unwrap();
        // The info toast (5 s) expires before the error (7 s).
        assert!(next <= Duration::from_secs(5) && next > Duration::from_secs(4));
    }
}
