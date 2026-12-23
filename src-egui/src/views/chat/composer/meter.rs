//! SegmentedMeter and ContextPopover. A missing reading doesn't occupy space.
use super::*;
use crate::backend::turn::usage::Context;
use crate::format::{format_cost, format_count};
use crate::i18n::{t as tr, tf};
use egui::Align2;

#[derive(Clone, Copy)]
pub(super) struct Meter {
    used: u64,
    capacity: u64,
}

impl Meter {
    pub(super) fn new(usage: Option<&Context>, model: Option<u32>) -> Option<Self> {
        let u = usage?;
        let capacity = u.capacity.or(model.map(u64::from))?;
        (capacity > 0).then_some(Self {
            used: u.tokens,
            capacity,
        })
    }

    fn ratio(self) -> f64 {
        self.used as f64 / self.capacity as f64
    }

    fn band(self, t: &ThemeTokens) -> (Color32, &'static str) {
        if self.ratio() >= 0.85 {
            (t.c.status_stopped, "context_state_nearing")
        } else if self.ratio() >= 0.6 {
            (t.c.badge_ask, "context_state_filling")
        } else {
            (t.c.data_base, "context_state_healthy")
        }
    }

    pub(super) fn caption(self) -> String {
        tf(
            "chat",
            "composer_context_chip",
            &[("percent", &(self.ratio() * 100.).round())],
        )
    }

    // The shares are estimates. Keep them separate from usage
    // records and leave the remaining space empty even for very small turns.
    fn shares(self) -> [f64; 3] {
        let ratio = self.ratio();
        let scale = (ratio / 0.15).min(1.);
        [0.08 * scale, (ratio - 0.15 * scale).max(0.), 0.07 * scale]
    }

    /// A short chip keeps the same actions when the full legend won't fit.
    pub(super) fn show(
        self,
        ui: &mut Ui,
        s: &mut AppState,
        t: &ThemeTokens,
        cs: &str,
        bar: Rect,
        right: f32,
    ) -> Option<f32> {
        let available = right - bar.left() - 150.;
        if available < 40. {
            return None;
        }
        let p = ui.painter();
        let label = |text| {
            p.layout_no_wrap(
                text,
                mono(Type::Meta.size(), Weight::Regular),
                t.c.text_muted,
            )
        };
        let mut caption = label(self.caption());
        let cells = 67. + 8.;
        if caption.size().x + cells + 22. > available {
            caption = label(format!("{}%", (self.ratio() * 100.).round()));
        }
        let full = caption.size().x + cells + 22. <= available;
        let width = caption.size().x + 22. + if full { cells } else { 0. };
        if width > available {
            return None;
        }
        let r = Rect::from_min_size(pos2(right - width, bar.center().y - 14.), vec2(width, 28.));
        let response = ui
            .interact(r, ui.scope_id().with(("context", cs)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let percent = (self.ratio() * 100.).round();
        let name = crate::i18n::tf("chat", "context_meter_aria", &[("percent", &percent)]);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        p.rect(
            r,
            radius(14.),
            if response.hovered() {
                t.c.hover_bg
            } else {
                Color32::TRANSPARENT
            },
            Stroke::new(
                1.,
                if response.has_focus() {
                    t.c.accent_primary
                } else {
                    t.c.border_subtle
                },
            ),
            StrokeKind::Inside,
        );
        if full {
            let amount = (self.ratio().min(1.) * 10.) as f32;
            let (color, _) = self.band(t);
            for i in 0..10 {
                let part = (amount - i as f32).clamp(0., 1.);
                let cell = Rect::from_min_size(
                    pos2(r.left() + 11. + i as f32 * 7., r.center().y - 7.),
                    vec2(3., 14.),
                );
                p.rect_filled(cell, radius(1.5), t.c.divider);
                if part > 0.02 {
                    p.rect_filled(
                        Rect::from_min_max(pos2(cell.left(), cell.bottom() - 14. * part), cell.max),
                        radius(1.5),
                        color,
                    );
                }
            }
        }
        p.galley(
            pos2(
                r.right() - 11. - caption.size().x,
                r.center().y - caption.size().y / 2.,
            ),
            caption,
            t.c.text_muted,
        );
        self.popup(ui, s, t, cs, &response, bar.right() - 9.);
        Some(r.left())
    }

    fn popup(
        self,
        ui: &Ui,
        s: &mut AppState,
        t: &ThemeTokens,
        cs: &str,
        resp: &Response,
        right: f32,
    ) {
        let id = egui::Popup::default_response_id(resp);
        if resp.clicked() || resp.secondary_clicked() {
            egui::Popup::toggle_id(ui.ctx(), id);
        }
        if !egui::Popup::is_id_open(ui.ctx(), id) {
            resp.clone().on_hover_text(format!(
                "{} / {}",
                format_count(self.used as f64),
                format_count(self.capacity as f64)
            ));
            return;
        }
        let short = ui.ctx().content_rect().height() < 380.;
        let margin = if short { 10 } else { 16 };
        let frame = Frame::popup(ui.style())
            .fill(t.c.sidebar_bg)
            .stroke(Stroke::new(1., t.c.sidebar_border))
            .shadow(t.shadow_lg.to_egui())
            .inner_margin(margin)
            .corner_radius(radius(t.radii.xl));
        egui::Popup::from_response(resp)
            .open_memory(None)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .anchor(resp.rect.translate(vec2(right - resp.rect.right(), 0.)))
            .align(egui::RectAlign::TOP_END)
            .gap(if short { 5. } else { 12. })
            .frame(frame)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(318. - 2. * margin as f32);
                // Popup's default height can strand both buttons below
                // the fold. Let the content shrink to fit a short window.
                let height =
                    (ui.ctx().content_rect().height() - if short { 56. } else { 68. }).max(100.);
                ui.set_max_height(height);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| self.details(ui, s, t, cs));
            });
    }

    /// Each line keeps its height, and the space between them shrinks in a
    /// short window.
    pub(super) fn details(self, ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, cs: &str) {
        let c = &t.c;
        let (color, state) = self.band(t);
        let count = |n: u64| format_count(n as f64);
        let short = ui.ctx().content_rect().height() < 380.;
        let gap = |ui: &mut Ui, full: f32| ui.add_space(if short { full * 0.3 } else { full });
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let code = |size| mono(size, Weight::Regular);
        let word = sans(Type::Caption.size(), Weight::Regular);
        let micro = Type::Micro.size();

        let r = line(ui, 17.);
        let at = r.left_center();
        put(
            ui,
            at,
            Align2::LEFT_CENTER,
            tr("chat", "context_caption"),
            code(micro),
            c.text_dim,
        );
        let at = r.right_center();
        put(
            ui,
            at,
            Align2::RIGHT_CENTER,
            tr("chat", state),
            code(micro),
            color,
        );
        gap(ui, 2.);
        let r = line(ui, 34.);
        let used = count(self.used);
        let number = code(Type::TitleLg.size());
        let end = put(
            ui,
            r.left_center(),
            Align2::LEFT_CENTER,
            &used,
            number,
            c.text_primary,
        );
        let capacity = count(self.capacity);
        let denom = tf(
            "chat",
            "context_capacity_tokens",
            &[("capacity", &capacity)],
        );
        let at = pos2(end + 6., r.center().y + 3.);
        put(
            ui,
            at,
            Align2::LEFT_CENTER,
            &denom,
            code(Type::Body.size()),
            c.text_dim,
        );
        gap(ui, 14.);

        let shares = self.shares();
        let colors = [c.text_dim, c.accent_primary, c.accent_dim];
        let bar = line(ui, 6.);
        ui.painter().rect_filled(bar, radius(t.radii.sm), c.divider);
        let mut x = bar.left();
        for (share, color) in shares.into_iter().zip(colors) {
            let end = (x + bar.width() * share as f32).min(bar.right());
            if end > x {
                let part = Rect::from_min_max(pos2(x, bar.top()), pos2(end, bar.bottom()));
                ui.painter().rect_filled(part, radius(2.), color);
                x = end;
            }
        }
        gap(ui, 10.);
        let keys = [
            "context_segment_system",
            "context_segment_conversation",
            "context_segment_files",
        ];
        for (i, key) in keys.into_iter().enumerate() {
            if i > 0 {
                gap(ui, 6.);
            }
            let r = line(ui, 18.6);
            let cy = r.center().y;
            let dot = Rect::from_center_size(pos2(r.left() + 4., cy), Vec2::splat(8.));
            ui.painter().rect_filled(dot, radius(2.), colors[i]);
            let at = pos2(r.left() + 16., cy);
            put(
                ui,
                at,
                Align2::LEFT_CENTER,
                tr("chat", key),
                word.clone(),
                c.text_muted,
            );
            let n = count((self.capacity as f64 * shares[i]) as u64);
            let font = code(Type::Caption.size());
            put(
                ui,
                r.right_center(),
                Align2::RIGHT_CENTER,
                &n,
                font,
                c.text_dim,
            );
        }
        gap(ui, 14.);

        let rule = |ui: &mut Ui| {
            let r = line(ui, 1.);
            ui.painter().rect_filled(r, 0., t.c.divider);
        };
        rule(ui);
        gap(ui, 10.);
        let r = line(ui, 16.3);
        let label = code(10.5);
        let left = tr("chat", "context_remaining");
        put(
            ui,
            r.left_center(),
            Align2::LEFT_CENTER,
            left,
            label.clone(),
            c.text_dim,
        );
        let right = tr("chat", "context_this_session");
        put(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            right,
            label,
            c.text_dim,
        );
        gap(ui, 2.);
        let r = line(ui, 21.7);
        let left = count(self.capacity.saturating_sub(self.used));
        let font = code(14.);
        put(
            ui,
            r.left_center(),
            Align2::LEFT_CENTER,
            &left,
            font.clone(),
            c.text_primary,
        );
        let cost = format_cost(self.used as f64 * 15. / 1_000_000.);
        put(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            &cost,
            font,
            c.text_primary,
        );
        gap(ui, 10.);
        rule(ui);
        gap(ui, 12.);

        let idle = !s.session_running(cs) && !s.agents.prompts.contains_key(cs);
        let r = line(ui, 33.);
        let w = (r.width() - 8.) / 2.;
        for (i, key) in ["context_compact", "context_clear"].into_iter().enumerate() {
            let at = pos2(r.left() + i as f32 * (w + 8.), r.top());
            let button = Rect::from_min_size(at, vec2(w, r.height()));
            let id = ui.scope_id().with(key);
            let sense = if idle { Sense::click() } else { Sense::hover() };
            let resp = ui.interact(button, id, sense);
            let fill = if idle && (resp.hovered() || resp.has_focus()) {
                c.hover_bg
            } else {
                c.chat_input_bg
            };
            let edge = Stroke::new(1., c.sidebar_border);
            let p = ui.painter();
            p.rect(button, radius(t.radii.md), fill, edge, StrokeKind::Inside);
            let ink = c.text_primary.gamma_multiply(if idle { 1. } else { 0.45 });
            let label = tr("chat", key);
            put(
                ui,
                button.center(),
                Align2::CENTER_CENTER,
                label,
                word.clone(),
                ink,
            );
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, idle, label));
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                if let Some(ws) = s.workspace_of_session(cs).map(|w| w.id.clone()) {
                    if key == "context_clear" {
                        crate::state_send::slash::clear(s, &ws, cs);
                    } else {
                        let options = s.composer(cs).options.clone();
                        s.dispatch(&ws, cs, "/compact".into(), options, vec![]);
                    }
                }
                ui.close();
            }
        }
    }
}

fn line(ui: &mut Ui, h: f32) -> Rect {
    let size = vec2(ui.available_width(), h);
    ui.allocate_exact_size(size, Sense::hover()).0
}

/// Paint `text` against `at` and return its right edge.
fn put(
    ui: &Ui,
    at: egui::Pos2,
    align: Align2,
    text: &str,
    font: egui::FontId,
    color: Color32,
) -> f32 {
    ui.painter().text(at, align, text, font, color).right()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_usage_and_unknown_windows_leave_the_toolbar_free() {
        assert!(Meter::new(None, Some(200_000)).is_none());
        assert!(Meter::new(Some(&Context::new(410)), Some(0)).is_none());
        let reading = Context {
            tokens: 105,
            capacity: Some(100),
        };
        let m = Meter::new(Some(&reading), Some(1_000_000)).unwrap();
        assert_eq!(m.ratio(), 1.05);
        assert!((m.shares().iter().sum::<f64>() - 1.05).abs() < 1e-9);
        let small = Meter::new(Some(&Context::new(500)), Some(20_000)).unwrap();
        assert!((small.shares().iter().sum::<f64>() - 0.025).abs() < 1e-9);
    }
}
