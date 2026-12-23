//! WorkspacePanelHeader. Keep at most one workspace's totals in memory.
//! Streaming changes neither the request key nor the displayed amount.
use super::*;
use crate::backend::{Command, metric_detail::MetricCmd};
use crate::format::{format_cost, format_count};
use crate::i18n::tf;
use claudette::db::WorkspaceScmLinkRow;
use claudette::metrics::WorkspaceUsageTotals;
use egui::{Rect, Sense, Stroke, StrokeKind, Vec2};

#[derive(Debug, Default)]
pub(crate) struct HeaderTotals {
    id: String,
    req: u64,
    chats: usize,
    stale: bool,
    value: Option<WorkspaceUsageTotals>,
}

impl HeaderTotals {
    fn request(&mut self, id: &str, chats: usize) -> Option<MetricCmd> {
        if self.id != id {
            self.id = id.to_owned();
            self.value = None;
        } else if self.chats == chats && !self.stale {
            return None;
        }
        self.stale = false;
        self.chats = chats;
        self.req += 1;
        Some(MetricCmd::Workspace {
            req: self.req,
            id: self.id.clone(),
        })
    }
    pub fn invalidate(&mut self, id: &str) {
        self.stale |= self.id == id;
    }
    pub fn apply(&mut self, req: u64, totals: Option<WorkspaceUsageTotals>) {
        if self.req == req && !self.stale {
            self.value = totals.filter(|v| v.workspace_id == self.id);
        }
    }
}

pub(super) fn update(s: &mut AppState, id: &str) -> Option<String> {
    let n = s.sessions.get(id).map_or(0, Vec::len);
    if let Some(cmd) = s.workspace_totals.request(id, n) {
        s.send(Command::Metrics(cmd));
    }
    format_totals(s.workspace_totals.value.as_ref(), n)
}

fn format_totals(value: Option<&WorkspaceUsageTotals>, n: usize) -> Option<String> {
    let count = value.map_or(n, |v| v.chat_count as usize);
    let mut parts = vec![tf("chat", "header_totals_chats", &[("count", &count)])];
    if let Some(v) = value {
        if v.total_tokens > 0 {
            parts.push(tf(
                "chat",
                "header_totals_tokens",
                &[("tokens", &format_count(v.total_tokens as f64))],
            ));
        }
        if v.cost_usd > 0. {
            parts.push(format_cost(v.cost_usd));
        }
    }
    (count > 0 || parts.len() > 1).then(|| parts.join(" · "))
}

/// Reserve room for the title and breadcrumb first. On small panes the
/// cost and issue title are still available on hover.
pub(super) fn totals(ui: &mut Ui, t: &ThemeTokens, line: &str, linked: bool) {
    let budget = ui.available_width() - if linked { 200. } else { 124. };
    if budget < 34. {
        return;
    }
    let full = ui
        .painter()
        .layout_no_wrap(line.to_string(), Type::Meta.font(), t.c.text_muted);
    let compact = full.size().x > budget;
    let g = if compact {
        truncated(
            ui,
            line.split(" · ").next().unwrap_or(line),
            Type::Meta.font(),
            t.c.text_muted,
            budget,
        )
    } else {
        full
    };
    let (r, resp) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(r.min, g, t.c.text_muted);
    if compact {
        resp.on_hover_text(line);
    }
}

pub(super) fn title(
    ui: &mut Ui,
    t: &ThemeTokens,
    ws: &claudette::model::Workspace,
    repo: &str,
    base: Option<&str>,
    link: Option<&WorkspaceScmLinkRow>,
) -> bool {
    let width = ui.available_width();
    let Some(link) = link.filter(|_| width >= 105.) else {
        title_block(ui, t, &ws.name, repo, &ws.branch_name, base);
        return false;
    };
    let fg = t.c.text_muted;
    let measure = |s: &str, font| {
        ui.painter()
            .layout_no_wrap(s.to_string(), font, fg)
            .size()
            .x
    };
    let number = format!("#{}", link.number);
    let num_font = mono(Type::Meta.size(), Weight::Medium);
    let number_width = measure(&number, num_font.clone());
    let compact = number_width + 36.;
    let branch_width = measure(&ws.branch_name, Type::Meta.font())
        + if repo.is_empty() {
            0.
        } else {
            measure(repo, Type::Meta.font()) + 15.
        }
        + base.map_or(0., |v| measure(v, Type::Meta.font()) + 15.);
    let name_width = measure(&ws.name, sans(Type::Title.size(), Weight::SemiBold));
    let gap = 12.;
    let available = (width - gap).max(0.);
    let title_width = branch_width
        .max(name_width)
        .min((available * 0.57).min(available - compact).max(46.));
    let mut badge_width = (available - title_width).min(320.);
    let show_text = badge_width > compact + 32.;
    let show_number = badge_width >= compact;
    badge_width = if show_text {
        badge_width.min(compact + 4. + measure(&link.title, Type::Meta.font()))
    } else if show_number {
        compact
    } else {
        30.
    };
    ui.spacing_mut().item_spacing.x = gap;
    ui.allocate_ui(vec2(title_width, 34.), |ui| {
        ui.set_width(title_width);
        title_block(ui, t, &ws.name, repo, &ws.branch_name, base);
    });
    let (rect, response) = ui.allocate_exact_size(vec2(badge_width, 24.), Sense::click());
    let p = ui.painter();
    p.rect(
        rect,
        crate::ui::primitives::radius(t.radii.md),
        if response.hovered() {
            t.c.hover_bg
        } else {
            egui::Color32::TRANSPARENT
        },
        Stroke::new(1., t.c.border_subtle),
        StrokeKind::Inside,
    );
    if response.has_focus() {
        crate::ui::primitives::paint_focus_ring(p, rect, t.radii.md, t);
    }
    crate::ui::icons::paint(
        p,
        Rect::from_center_size(rect.left_center() + vec2(15., 0.), Vec2::splat(14.)),
        "issue",
        fg,
    );
    if show_number {
        p.text(
            rect.left_center() + vec2(26., 0.),
            egui::Align2::LEFT_CENTER,
            number,
            num_font,
            t.c.text_primary,
        );
        if show_text {
            let g = truncated(
                ui,
                &link.title,
                Type::Meta.font(),
                fg,
                badge_width - compact - 4.,
            );
            p.galley(
                rect.left_center() + vec2(number_width + 30., -g.size().y / 2.),
                g,
                fg,
            );
        }
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::scm_state::link_title(
            link,
            "workspace_header_scm_link_title",
        ))
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_workspace_totals_ignore_old_requests_and_refresh_after_turn() {
        let mut totals = HeaderTotals::default();
        assert!(totals.request("a", 1).is_some());
        assert!(totals.request("a", 1).is_none());
        let row = WorkspaceUsageTotals {
            workspace_id: "a".into(),
            chat_count: 1,
            total_tokens: 2810,
            cost_usd: 1.14,
        };
        totals.apply(1, Some(row.clone()));
        assert_eq!(
            format_totals(totals.value.as_ref(), 1).as_deref(),
            Some("1 chat · 2.8k tok · $1.14")
        );
        totals.invalidate("a");
        assert!(totals.request("a", 1).is_some());
        assert!(totals.request("b", 2).is_some());
        totals.apply(2, Some(row));
        assert!(totals.value.is_none());
        assert_eq!(format_totals(None, 2).as_deref(), Some("2 chats"));
        assert_eq!(format_totals(None, 0), None);
    }
}
