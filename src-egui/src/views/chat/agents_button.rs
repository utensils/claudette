//! How many agents the chat has used, over the
//! composer. Opens the Agents tab.
use egui::{Rect, Sense, Ui, Vec2, pos2, vec2};

use crate::i18n::{t as tr, tf};
use crate::state::{AppState, RightTab};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::{icons, primitives};

/// The 24.6px button and 4px over and under it.
const HEIGHT: f32 = 32.6;

pub(super) struct Summary {
    agents: usize,
    awaiting: usize,
}

impl Summary {
    pub fn of(s: &mut AppState, ws: &str) -> Self {
        let tracked = crate::tasks::tracked(s, ws);
        let status = |s: &crate::tasks::Run| {
            let agent = s.agent.as_ref();
            agent.is_some_and(|a| a.status == "needs_approval")
        };
        let past = tracked.history.iter().filter(|r| r.agent.is_some());
        Self {
            agents: tracked.agents.len() + past.count(),
            awaiting: tracked.agents.iter().filter(|r| status(r)).count(),
        }
    }

    pub fn height(&self, room: f32) -> f32 {
        if self.agents == 0 || room < HEIGHT {
            0.
        } else {
            HEIGHT
        }
    }

    pub fn show(&self, ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, height: f32) {
        if height == 0. {
            return;
        }
        let c = &t.c;
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let count = tf("sidebar", "agent_count", &[("count", &self.agents)]);
        let waiting = (self.awaiting > 0).then(|| {
            tf(
                "sidebar",
                "agent_approval_count",
                &[("count", &self.awaiting)],
            )
        });
        let layout = |s: String| {
            let font = sans(12., Weight::Regular);
            ui.painter()
                .layout_no_wrap(s, font, egui::Color32::PLACEHOLDER)
        };
        let label = layout(count.clone());
        let more = waiting.clone().map(layout);
        // Glyph, texts and chevron, 6px apart inside 6px of padding.
        let width = 12. + 28. + 12. + label.size().x;
        let width = width + more.as_ref().map_or(0., |g| g.size().x + 6.);
        let at = pos2(row.left() + 12., row.top() + 4.);
        let r = Rect::from_min_size(at, vec2(width, 24.6)).intersect(row);
        let id = ui.scope_id().with("agents-summary");
        let resp = ui.interact(r, id, Sense::click());
        let hot = resp.hovered() || resp.has_focus();
        let fg = if hot { c.text_primary } else { c.text_muted };
        let p = ui.painter();
        if hot {
            p.rect_filled(r, 4., c.hover_bg);
        }
        if resp.has_focus() {
            primitives::paint_focus_ring(p, r, 4., t);
        }
        let mut x = r.left() + 6.;
        let icon = |x: f32| Rect::from_center_size(pos2(x + 7., r.center().y), Vec2::splat(14.));
        icons::paint(p, icon(x), "fork", fg);
        x += 20.;
        for (g, color) in [(Some(label), fg), (more, c.tool_task)] {
            let Some(g) = g else { continue };
            let w = g.size().x;
            p.galley(pos2(x, r.center().y - g.size().y / 2.), g, color);
            x += w + 6.;
        }
        icons::paint(p, icon(x), "chevron-right", fg);
        let name = match waiting {
            Some(waiting) => format!("{count}, {waiting}"),
            None => count,
        };
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let resp = resp
            .on_hover_text(tr("sidebar", "agent_view_tasks"))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            s.right_tab = RightTab::Agents;
            s.right_open = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::tests::{row, state};
    use crate::ui::testing::Stage;

    #[test]
    fn it_counts_every_agent_and_opens_the_agents_tab() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut s = state();
        assert_eq!(Summary::of(&mut s, "w").height(500.), 0.);
        let runs = vec![
            row("a", None, "completed"),
            row("b", None, "running"),
            row("c", None, "needs_approval"),
        ];
        s.agents.subagents.insert("cs-w".into(), runs);
        s.right_open = false;
        let mut stage = Stage::new(500., 60.);
        let mut draw = |ui: &mut Ui| {
            let summary = Summary::of(&mut s, "w");
            let height = summary.height(60.);
            summary.show(ui, &mut s, &t, height);
        };
        stage.frame(vec![], Default::default(), &mut draw);
        assert!(stage.has("1 needs approval"));
        let at = stage.at("3 agents").center();
        stage.click(at, &mut draw);
        assert!(s.right_open && s.right_tab == RightTab::Agents);
    }
}
