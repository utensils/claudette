//! Workspace tab hit testing and drag reordering.
use super::{Entry, TAB_GAP, TAB_H};
use crate::state::AppState;
use crate::ui::tab_strip::{EDGE, Strip, Tabs};
use crate::views::Cx;
use crate::workspace_tabs::{self, Tab};
use egui::{EventFilter, Id, Rect, Response, Sense, Stroke, Ui, vec2};

pub(super) fn workspace(
    ui: &mut Ui,
    cx: &Cx,
    ws: &str,
    bar: Rect,
    list: &[Entry],
    widths: &[f32],
    reserve: f32,
) -> Strip {
    let scroll_id = Id::unique(("workspace-tab-scroll", ws));
    let ids: Vec<_> = list
        .iter()
        .map(|e| Id::unique(("workspace-tab", ws, e.key())))
        .collect();
    Strip::layout(
        ui,
        cx.t,
        bar,
        Tabs {
            scroll_id,
            ids,
            active: list.iter().position(|e| e.active),
            widths,
            gap: TAB_GAP,
            height: TAB_H,
            reserve,
        },
    )
}

impl Strip {
    /// Exclude a sliver showing only the next icon or the previous close
    /// slot. Hit testing follows the clip. Keep the full viewport for
    /// scrolling, keyboard reveal and drag auto-pan.
    pub(super) fn label_clip(&self, widths: &[f32]) -> Rect {
        let mut clip = self.viewport;
        if self.limit <= 0. {
            return clip;
        }
        let cap = clip.width() / 3.;
        let leading = (super::PAD_X + super::ICON + super::GAP + 16.).min(cap);
        let trailing = (super::PAD_X + super::CLOSE + super::GAP + 16.).min(cap);
        let mut x = self.x;
        for &width in widths {
            let end = x + width;
            if x < clip.left() && end > clip.left() && end - clip.left() < trailing {
                clip.min.x = end;
            }
            if end > clip.right() {
                if x < clip.right() && clip.right() - x < leading {
                    clip.max.x = x;
                }
                break;
            }
            x = end + TAB_GAP;
        }
        clip
    }

    pub(super) fn response(&mut self, ui: &mut Ui, cx: &Cx, i: usize, rect: Rect) -> Response {
        // Roving focus, as `role="tablist"`: Tab stops on the open tab (or the one
        // the arrows reached) and passes the rest by.
        let stop = self.active == Some(i) || ui.memory(|m| m.has_focus(self.ids[i]));
        let sense = if stop {
            Sense::click_and_drag()
        } else {
            Sense::CLICK | Sense::DRAG
        };
        let resp = ui.interact(rect, self.ids[i], sense);
        if resp.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    resp.id,
                    EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            // Always claim the tab's focus ring so `focus_ring::show` never
            // paints a second outer ring over a hovered tab.
            crate::ui::focus_ring::drawn(ui.ctx(), rect);
            if !resp.hovered() && crate::ui::focus_ring::visible(ui.ctx()) {
                ui.painter().rect_stroke(
                    rect.shrink(2.0),
                    4.0,
                    Stroke::new(1.0, cx.t.c.focus_ring),
                    egui::StrokeKind::Inside,
                );
            }
        }
        // A short trackpad gesture can include both press and release in
        // one frame. Capture the actual press position, not the end-of-frame
        // pointer state, which may already be over a different tab.
        if let Some(origin) = ui.input(|input| {
            input.events.iter().find_map(|event| {
                if let egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    pos,
                    ..
                } = event
                    && resp.interact_rect.contains(*pos)
                {
                    return Some(*pos);
                }
                None
            })
        }) && ui.ctx().layer_id_at(origin) == Some(ui.layer_id())
        {
            ui.data_mut(|d| d.insert_temp(self.scroll_id.with("press"), (resp.id, origin)));
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    pub(super) fn drag(
        &self,
        ui: &mut Ui,
        cx: &Cx,
        s: &mut AppState,
        ws: &str,
        list: &[Entry],
        widths: &[f32],
    ) {
        // Keep the press identity as the viewport pans, including the release
        // frame when the origin tab may already be completely clipped.
        let key = self.scroll_id.with("press");
        let Some((tab, origin)) = ui.data(|d| d.get_temp::<(Id, egui::Pos2)>(key)) else {
            return;
        };
        let (down, released, p) = ui.input(|input| {
            (
                input.pointer.primary_down(),
                input.pointer.primary_released(),
                input.pointer.interact_pos(),
            )
        });
        if !down {
            ui.data_mut(|d| d.remove::<(Id, egui::Pos2)>(key));
        }
        let Some(p) = p.filter(|p| (down || released) && (p.x - origin.x).abs() >= 5.0) else {
            return;
        };
        let Some(i) = self.ids.iter().position(|&id| id == tab) else {
            return;
        };
        if !self.viewport.expand2(vec2(EDGE, 22.0)).contains(p) {
            return;
        }
        let mut x = self.x;
        let mut slot = 0;
        for &w in widths {
            if p.x < x + w / 2.0 {
                break;
            }
            slot += 1;
            x += w + TAB_GAP;
        }
        let dest = if slot > i { slot - 1 } else { slot };
        if released {
            if i != dest {
                let mut order: Vec<Tab> = list.iter().map(Entry::key).collect();
                let tab = order.remove(i);
                order.insert(dest, tab);
                workspace_tabs::reorder(s, ws, order);
                ui.ctx().request_repaint();
            }
            return;
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let line = x.clamp(
            self.viewport.left() + 1.0,
            self.viewport.right().max(self.viewport.left() + 2.0) - 1.0,
        );
        ui.painter().vline(
            line,
            self.viewport.top() + 5.0..=self.viewport.bottom() - 1.0,
            Stroke::new(2.0, cx.t.c.accent_primary),
        );
        let dir = if p.x < self.viewport.left() + 15.0 {
            -1.0
        } else if p.x > self.viewport.right() - 15.0 {
            1.0
        } else {
            0.0
        };
        if dir != 0.0 && self.limit > 0.0 {
            let delta = ui.input(|i| i.stable_dt.min(0.05)) * dir * 430.0;
            self.pan(ui, delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ADD_RESERVE, Kind};
    use super::*;

    #[test]
    fn a_clipped_icon_never_looks_like_a_second_page_arrow() {
        let ctx = egui::Context::default();
        let themes = crate::theme::ThemeRegistry::load();
        let tokens = themes.get(crate::theme::DEFAULT_LIGHT);
        let cx = Cx {
            t: &tokens,
            themes: &themes,
            appearance: &Default::default(),
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: true,
                left_sidebar_open: true,
                zoom: 1.,
            },
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let mut list: Vec<_> = (1..=3)
            .map(|id| Entry {
                name: format!("Terminal {id}"),
                kind: Kind::Terminal {
                    id,
                    running: false,
                    osc_title: String::new(),
                    status: None,
                    stop_job: None,
                },
                active: id == 1,
            })
            .collect();
        let widths = [150.; 3];
        // After two complete tabs the 22-point remainder cuts through the next glyph.
        let width = 2. * (150. + TAB_GAP) + 22. + 2. * EDGE + ADD_RESERVE;
        let bar = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 39.));
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut row = workspace(ui, &cx, "ws", bar, &list, &widths, ADD_RESERVE);
            let next = row.x + 2. * (150. + TAB_GAP);
            let clip = row.label_clip(&widths);
            assert!(clip.right() <= next, "orphaned icon to the right");
            assert!(clip.right() >= next - TAB_GAP);
            ui.set_clip_rect(clip);
            // Raw drag capture must ignore presses on the hidden edge.
            let key = row.scroll_id.with("press");
            for i in [2, 1] {
                let left = row.x + i as f32 * (150. + TAB_GAP);
                let rect = Rect::from_min_size(egui::pos2(left, 5.), vec2(150., 34.));
                let pos = egui::pos2(left + 12., 20.);
                ui.input_mut(|input| {
                    input.events = vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    }];
                });
                row.response(ui, &cx, i, rect);
                assert_eq!(
                    ui.data(|d| d.get_temp::<(Id, egui::Pos2)>(key)),
                    (i == 1).then_some((row.ids[i], pos)),
                    "only visible tabs can start a drag"
                );
            }
            ui.set_clip_rect(bar);
            let before = row.limit;
            list[0].active = false;
            list[2].active = true;
            let last = workspace(ui, &cx, "last", bar, &list, &widths, ADD_RESERVE);
            assert_eq!(last.limit, before);
            assert!(
                last.label_clip(&widths).left() >= last.x + 150.,
                "partial close slot to the left"
            );
            assert!(
                last.label_clip(&widths).right() >= last.x + 2. * (150. + TAB_GAP) + 150. - 0.1
            );
        });
        out.textures_delta.clear();
    }
}
