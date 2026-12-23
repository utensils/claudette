//! Background workflows outlive the turn that placed them in the transcript.
use super::{Meta, counts, open_id, phase, terminal};
use crate::i18n::{t as tr, tf};
use crate::state::{AppState, LiveSegment};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{paint_focus_ring, radius, truncated};
use egui::{Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

struct Pill {
    tool: String,
    name: String,
    /// The phase of the first agent still at work.
    phase: Option<String>,
    counts: String,
    failed: Option<String>,
    /// Some agent is queued or at work: the glyph turns.
    running: bool,
    help: String,
}
pub(crate) struct Pills(Vec<Pill>);

fn jump(cs: &str) -> Id {
    Id::unique(("to-workflow", cs))
}
/// Scroll the transcript to the row holding this tool call.
pub(crate) fn jump_to(ctx: &egui::Context, cs: &str, tool: &str) {
    ctx.data_mut(|d| d.insert_temp(jump(cs), tool.to_owned()));
}
pub(crate) fn take_reveal(ui: &Ui, cs: &str) -> Option<(String, f32)> {
    ui.data_mut(|m| {
        let tool = m.remove_temp::<String>(jump(cs))?;
        let top = m
            .get_temp::<f32>(open_id(cs, &tool).with("offset"))
            .unwrap_or_default();
        Some((tool, top))
    })
}

impl Pills {
    pub(crate) fn collect(ui: &Ui, s: &AppState, cs: &str) -> Self {
        let mut rows = Vec::new();
        if let Some(cards) = s.agents.cards.get(cs) {
            for (id, card) in cards {
                if !card.workflow || card.finished() || card.meta.agent_status.is_none() {
                    continue;
                }
                let input = s
                    .live
                    .get(cs)
                    .and_then(|turn| {
                        turn.segments.iter().find_map(|seg| match seg {
                            LiveSegment::Tool(tool) if tool.id == *id => Some(tool.input.as_str()),
                            _ => None,
                        })
                    })
                    .or_else(|| {
                        s.transcripts
                            .get(cs)?
                            .turns
                            .iter()
                            .rev()
                            .flat_map(|turn| &turn.activities)
                            .find(|tool| tool.tool_use_id == *id)
                            .map(|tool| tool.input_json.as_str())
                    });
                let Some(input) = input else { continue };
                let name = Meta::cached(ui.ctx(), input).title.clone();
                let n = counts(&card.agents);
                let mut busy = card.agents.iter().filter(|a| !terminal(a)).peekable();
                let running = busy.peek().is_some();
                let current = busy.find_map(|a| phase(card, a));
                let last = card.phases.last().filter(|_| !running);
                let phase = current.or(last.map(|p| p.1.as_str())).map(str::to_owned);
                let (progress, spoken) = if n.total == 0 {
                    let starting = tr("chat", "workflow_pill_starting").to_owned();
                    (starting.clone(), starting)
                } else {
                    let of = [
                        ("done", &n.done as &dyn std::fmt::Display),
                        ("total", &n.total),
                    ];
                    let spoken = tf("chat", "workflow_pill_spoken_progress", &of);
                    (format!("{}/{}", n.done, n.total), spoken)
                };
                let errors = |key| (n.errors > 0).then(|| tf("chat", key, &[("count", &n.errors)]));
                let spoken_errors = errors("workflow_pill_spoken_errors").unwrap_or_default();
                let help = tf(
                    "chat",
                    "workflow_pill_aria",
                    &[
                        ("name", &name),
                        ("progress", &spoken),
                        ("errors", &spoken_errors),
                    ],
                );
                rows.push(Pill {
                    tool: id.clone(),
                    name,
                    phase,
                    counts: progress,
                    failed: errors("agents_failed"),
                    running,
                    help,
                });
            }
            rows.sort_by(|a, b| a.tool.cmp(&b.tool));
        }
        Self(rows)
    }

    /// `.stack`: one pill a line, 4px apart and from what is around them.
    /// More than fit in a third of the pane scroll.
    pub(crate) fn height(&self, available: f32) -> f32 {
        if self.0.is_empty() || available < 68. {
            return 0.;
        }
        let full = self.0.len() as f32 * (PILL + GAP) + GAP;
        full.min((available / 3.).max(PILL + 2. * GAP))
    }

    pub(crate) fn show(self, ui: &mut Ui, t: &ThemeTokens, cs: &str, height: f32) {
        if height <= 0. {
            return;
        }
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let mut column = ui.new_child(egui::UiBuilder::new().max_rect(slot));
        // The shadow may leave the strip, the pills may not.
        column.set_clip_rect(ui.clip_rect().intersect(slot.expand2(vec2(0., 6.))));
        egui::ScrollArea::vertical()
            .id_salt(("workflow-strip", cs))
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut column, |ui| {
                ui.spacing_mut().item_spacing.y = GAP;
                ui.add_space(GAP);
                for pill in self.0 {
                    if pill.show(ui, t) {
                        ui.data_mut(|m| {
                            m.insert_temp(open_id(cs, &pill.tool), true);
                            m.insert_temp(jump(cs), pill.tool);
                        });
                        ui.ctx().request_repaint();
                    }
                }
            });
    }
}

const PILL: f32 = 24.;
const GAP: f32 = 4.;
/// One turn of the glyph, in seconds.
const TURN: f64 = 2.;

impl Pill {
    fn show(&self, ui: &mut Ui, t: &ThemeTokens) -> bool {
        let c = &t.c;
        let text = sans(11., Weight::Regular);
        let part = |ui: &Ui, s: &str, color| {
            ui.painter()
                .layout_no_wrap(s.to_owned(), text.clone(), color)
        };
        let mut rest = Vec::new();
        for s in self.phase.iter().chain([&self.counts]) {
            rest.push(part(ui, "·", c.text_separator));
            rest.push(part(ui, s, c.text_muted));
        }
        if let Some(failed) = &self.failed {
            rest.push(part(ui, failed, c.accent_error));
        }
        let tail: f32 = rest.iter().map(|g| g.size().x + 8.).sum();
        let room = (ui.available_width() - 16. - 48. - tail).clamp(24., 256.);
        let font = mono(11., Weight::Regular);
        let name = truncated(ui, &self.name, font, c.text_primary, room);

        let width = 48. + name.size().x + tail;
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), PILL), Sense::hover());
        let r = Rect::from_center_size(row.center(), vec2(width.min(row.width()), PILL));
        let id = ui.scope_id().with(("workflow-pill", &self.tool));
        let resp = ui.interact(r, id, Sense::click());
        let p = ui.painter();
        p.add(t.shadow_md.to_egui().as_shape(r, radius(12.)));
        p.rect_filled(r, radius(12.), c.chat_input_bg);
        let (fill, line) = if resp.hovered() {
            (c.hover_bg, c.accent_primary)
        } else {
            (c.chat_input_bg, c.divider)
        };
        p.rect(
            r,
            radius(12.),
            fill,
            Stroke::new(1., line),
            StrokeKind::Inside,
        );
        if resp.has_focus() {
            paint_focus_ring(p, r, 12., t);
            resp.scroll_to_me(None);
        }
        let y = r.center().y;
        let glyph = Rect::from_center_size(pos2(r.left() + 20., y), Vec2::splat(14.));
        let mut angle = 0.;
        if self.running && !crate::theme::motion::still(ui.ctx()) {
            let time = ui.input(|i| i.time);
            angle = (time.rem_euclid(TURN) / TURN) as f32 * std::f32::consts::TAU;
            let next = std::time::Duration::from_millis(50);
            ui.ctx().request_repaint_after(next);
        }
        icons::paint_turned(p, glyph, "workflow", c.text_muted, angle);
        let mut x = r.left() + 35.;
        for g in std::iter::once(name).chain(rest) {
            let w = g.size().x;
            p.galley(pos2(x, y - g.size().y / 2.), g, c.text_muted);
            x += w + 8.;
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &self.help));
        resp.on_hover_text(&self.help)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pills(count: usize) -> Pills {
        let pill = |i| Pill {
            tool: format!("t{i}"),
            name: "audit".into(),
            phase: None,
            counts: "1/4".into(),
            failed: None,
            running: true,
            help: String::new(),
        };
        Pills((0..count).map(pill).collect())
    }

    #[test]
    fn a_stack_takes_a_line_each_up_to_a_third_of_the_pane() {
        assert_eq!(pills(0).height(600.), 0.);
        assert_eq!(pills(1).height(600.), 32.);
        assert_eq!(pills(3).height(600.), 88.);
        assert_eq!(pills(20).height(600.), 200.);
        assert_eq!(pills(3).height(90.), 32.);
        assert_eq!(pills(1).height(60.), 0.);
    }
}
