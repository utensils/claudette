//! Repository issue and PR rows. The number and title stay together, with
//! labels, branch, linked workspace and age wrapping below when necessary.
use super::*;
use crate::{backend::ToastKind, scm_state::StartRequest, ui::icons, views::chat::model_picker};
use claudette::scm::types::{CiOverallStatus, PrState};
use egui::{Align2, Color32, Rect, StrokeKind, Vec2, pos2};

impl Row<'_> {
    fn start(&self, repo: &str) -> StartItem {
        StartItem {
            repo_id: repo.to_owned(),
            kind: self.kind,
            number: self.number,
            title: self.title.to_owned(),
            url: self.url.to_owned(),
            branch: self.branch.map(str::to_owned),
        }
    }
}

fn glyph(pr: &PullRequest, t: &ThemeTokens) -> (&'static str, Color32) {
    let c = &t.c;
    match pr.state {
        PrState::Merged => ("merge", c.badge_plan),
        PrState::Closed => ("pr-closed", c.status_stopped),
        PrState::Draft => ("pr-draft", c.text_dim),
        _ if pr.draft => ("pr-draft", c.text_dim),
        _ => (
            "pull-request",
            match pr.ci_status {
                Some(CiOverallStatus::Failure) => c.status_stopped,
                Some(CiOverallStatus::Pending) => c.badge_ask,
                _ => c.badge_done,
            },
        ),
    }
}

fn tint(color: &str) -> Option<Color32> {
    (color.len() == 6 && color.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| crate::theme::css::parse_color(&format!("#{color}")).map(|c| c.to_color32()))
        .flatten()
}

fn open(s: &mut AppState, url: &str) {
    if crate::os::clipboard::is_openable_url(url) {
        s.act(Action::OpenUrl(url.to_owned()));
    } else {
        s.toasts.push(ToastKind::Error, "Invalid link");
    }
}

fn copy_url(ctx: &egui::Context, s: &mut AppState, url: &str) {
    let (kind, key) = if crate::os::clipboard::copy(ctx, url) {
        (ToastKind::Success, "repo_url_copied")
    } else {
        (ToastKind::Error, "repo_url_copy_failed")
    };
    s.toasts.push(kind, tr("common", key));
}

/// The context menu of a pull request on the project page.
pub(in crate::views) fn pr_menu(ui: &mut Ui, s: &mut AppState, repo: &str, pr: &PullRequest) {
    let linked =
        linked_workspace(s, repo, ItemKind::Pr, pr.number).map(|w| (w.id.clone(), w.name.clone()));
    let row = Row {
        kind: ItemKind::Pr,
        number: pr.number,
        title: &pr.title,
        url: &pr.url,
        branch: Some(&pr.branch),
        meta: String::new(),
        labels: &pr.labels,
        comments: 0,
        pr: Some(pr),
    };
    context(ui, s, repo, &row, linked.as_ref());
}

fn context(ui: &mut Ui, s: &mut AppState, repo: &str, r: &Row, linked: Option<&(String, String)>) {
    if ui.button(tr("common", "repo_open_in_browser")).clicked() {
        open(s, r.url);
        ui.close();
    }
    if ui.button(tr("common", "repo_copy_url")).clicked() {
        copy_url(ui.ctx(), s, r.url);
        ui.close();
    }
    if let Some(pr) = r.pr
        && ui
            .button(tr("common", "repo_pr_new_workspace_in_repo"))
            .clicked()
    {
        act(
            s,
            ScmAction::NewInRepo {
                repo_id: repo.to_owned(),
                head: pr.branch.clone(),
            },
        );
        ui.close();
    }
    crate::ui::menu::separator(ui);
    if let Some((id, name)) = linked
        && ui
            .button(tf("common", "repo_go_to_workspace", &[("name", name)]))
            .clicked()
    {
        act(s, ScmAction::GoToWorkspace(id.clone()));
        ui.close();
    }
    ui.menu_button(tr("common", "repo_send_to_new_workspace"), |ui| {
        let registry = model_picker::registry(&s.agents.backends, s.agents.gates);
        ui.set_min_width(186.);
        let height = (ui.ctx().content_rect().height() - 24.).clamp(90., 420.);
        ScrollArea::vertical().max_height(height).show(ui, |ui| {
            let mut group = None;
            for m in registry.iter().filter(|m| !m.legacy) {
                if group != Some(&m.group) {
                    if group.is_some() {
                        crate::ui::menu::separator(ui);
                    }
                    ui.weak(m.group.to_uppercase());
                    group = Some(&m.group);
                }
                if ui.button(&m.label).clicked() {
                    act(
                        s,
                        ScmAction::StartConfigured(Box::new(StartRequest {
                            item: r.start(repo),
                            model: Some(m.clone()),
                            inputs: None,
                        })),
                    );
                    ui.close();
                }
            }
            if group.is_none() {
                ui.add_enabled(false, egui::Button::new(tr("common", "repo_no_models")));
            }
        });
    });
}

#[derive(Clone, Copy)]
struct LayoutRow {
    height: f32,
    second: bool,
    start_below: bool,
}

impl LayoutRow {
    fn new(width: f32, standalone: bool, linked: bool) -> Self {
        let start_below = standalone && width < 420.;
        let inline = width - if standalone { 142. } else { 0. };
        let second = inline < if linked { 690. } else { 530. };
        let height = 36. + if second { 24. } else { 0. } + if start_below { 30. } else { 0. };
        Self {
            height,
            second,
            start_below,
        }
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo: &str, w: f32, r: &Row) {
    let standalone = s.view == crate::state::View::ScmLists;
    let linked = linked_workspace(s, repo, r.kind, r.number);
    let layout = LayoutRow::new(w, standalone, linked.is_some());
    let (rect, resp) = ui.allocate_exact_size(vec2(w, layout.height), Sense::click());
    ui.add_space(4.);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let linked = linked.map(|ws| (ws.id.clone(), ws.name.clone()));
    let id = ui.scope_id().with(("scm-item", r.kind.as_str(), r.number));
    let hovered = resp.hovered() || ui.rect_contains_pointer(rect);
    let c = &t.c;
    let p = ui.painter().clone();
    p.rect(
        rect,
        radius(6.),
        if hovered {
            c.hover_bg
        } else {
            c.hover_bg_subtle
        },
        Stroke::new(1., if hovered { c.text_faint } else { c.divider }),
        StrokeKind::Inside,
    );
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(&p, rect, 6., t);
    }
    let ty = rect.top() + 18.;
    let my = if layout.second { ty + 24. } else { ty };
    let left = rect.left() + 13.;
    let mut right = rect.right() - 13.;
    let number = p.text(
        pos2(left, ty),
        Align2::LEFT_CENTER,
        format!("#{}", r.number),
        mono(11., Weight::Regular),
        c.text_dim,
    );
    let mut x = left + number.width().max(48.) + 10.;
    if let Some(pr) = r.pr {
        let (glyph, color) = glyph(pr, t);
        let ir = Rect::from_center_size(pos2(x + 7., ty), Vec2::splat(14.));
        icons::paint(&p, ir, glyph, color);
        x += 24.;
    }
    let mut control = false;
    if standalone {
        let item = r.start(repo);
        let starting = s.scm.starting.contains(&item.key());
        let y = if layout.start_below {
            rect.bottom() - 19.
        } else {
            rect.center().y
        };
        let btn = Rect::from_min_size(pos2(right - 128., y - 13.), vec2(128., 26.));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(btn)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let start = Button::new(if starting {
            "Starting…"
        } else {
            "Start workspace"
        })
        .small()
        .icon("add")
        .enabled(!starting)
        .show(&mut child, t)
        .on_hover_text(tr("common", "repo_send_to_new_workspace"));
        if start.clicked() {
            act(s, ScmAction::Start(item));
        }
        control |= ui.rect_contains_pointer(start.rect);
        if !layout.start_below {
            right = start.rect.left() - 10.;
        }
    }
    let title_end = right;
    let min_left = if layout.second { left } else { x + 130. };
    let meta = truncated(
        ui,
        &r.meta,
        sans(11., Weight::Regular),
        c.text_faint,
        ((right - min_left) * 0.32).clamp(32., 136.),
    );
    if !r.meta.is_empty() {
        right -= meta.size().x;
        let origin = pos2(right, my - meta.size().y / 2.);
        if meta.elided {
            ui.interact(
                Rect::from_min_size(origin, meta.size()),
                id.with("author"),
                Sense::hover(),
            )
            .on_hover_text(&r.meta);
        }
        p.galley(origin, meta, c.text_faint);
        right -= 8.;
    }
    if r.comments > 0 {
        let cr = p.text(
            pos2(right, my),
            Align2::RIGHT_CENTER,
            r.comments.to_string(),
            sans(11., Weight::Regular),
            c.text_faint,
        );
        icons::paint(
            &p,
            Rect::from_center_size(pos2(cr.left() - 9., my), Vec2::splat(12.)),
            "chat",
            c.text_faint,
        );
        right = cr.left() - 25.;
    }
    if let Some((ws_id, name)) = &linked {
        let budget = ((right - min_left) * 0.54).clamp(48., 150.);
        let g = truncated(
            ui,
            name,
            sans(10.5, Weight::Medium),
            c.accent_primary,
            budget - 32.,
        );
        let br = Rect::from_min_size(
            pos2(right - g.size().x - 32., my - 10.),
            vec2(g.size().x + 32., 20.),
        );
        let jump = ui
            .interact(br, id.with("jump"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tf("common", "repo_link_badge_title", &[("name", name)]));
        jump.widget_info(|| {
            let label = tf("common", "repo_link_badge_aria", &[("name", name)]);
            egui::WidgetInfo::labeled(egui::Role::Button, true, label)
        });
        let accent = c.accent_primary;
        p.rect(
            br,
            radius(10.),
            accent.gamma_multiply(if jump.hovered() { 0.22 } else { 0.13 }),
            Stroke::new(1., accent.gamma_multiply(0.38)),
            StrokeKind::Inside,
        );
        icons::paint(
            &p,
            Rect::from_center_size(pos2(br.left() + 14., my), Vec2::splat(12.)),
            "arrow-up-right",
            accent,
        );
        p.galley(pos2(br.left() + 24., my - g.size().y / 2.), g, accent);
        if jump.clicked() {
            act(s, ScmAction::GoToWorkspace(ws_id.clone()));
        }
        control |= ui.rect_contains_pointer(br);
        right = br.left() - 10.;
    }
    if let Some(pr) = r.pr
        && right - min_left > 24.
    {
        let branch = format!("{} ← {}", pr.base, pr.branch);
        let g = truncated(
            ui,
            &branch,
            mono(11., Weight::Regular),
            c.text_dim,
            right - min_left,
        );
        right -= g.size().x;
        let origin = pos2(right, my - g.size().y / 2.);
        ui.interact(
            Rect::from_min_size(origin, g.size()),
            id.with("branch"),
            Sense::hover(),
        )
        .on_hover_text(branch);
        p.galley(origin, g, c.text_dim);
    }
    if r.labels.len() > MAX_LABELS && right - min_left > 48. {
        let more = p.text(
            pos2(right, my),
            Align2::RIGHT_CENTER,
            format!("+{}", r.labels.len() - MAX_LABELS),
            sans(10., Weight::Regular),
            c.text_faint,
        );
        right = more.left() - 4.;
    }
    for label in r.labels.iter().take(MAX_LABELS).rev() {
        if right - min_left < 32. {
            break;
        }
        let color = tint(&label.color);
        let fg = if color.is_some() {
            c.text_primary
        } else {
            c.text_muted
        };
        let g = truncated(
            ui,
            &label.name,
            sans(10., Weight::Regular),
            fg,
            (right - min_left - 14.).min(86.),
        );
        let w = g.size().x + 14.;
        let chip = Rect::from_min_size(pos2(right - w, my - 9.5), vec2(w, 19.));
        p.rect(
            chip,
            radius(9.5),
            color.map_or(c.hover_bg, |col| col.gamma_multiply(0.13)),
            Stroke::new(1., color.map_or(c.divider, |col| col.gamma_multiply(0.4))),
            StrokeKind::Inside,
        );
        p.galley(pos2(chip.left() + 7., my - g.size().y / 2.), g, fg);
        right = chip.left() - 4.;
    }
    let end = if layout.second {
        title_end
    } else {
        right - 10.
    };
    let g = truncated(ui, r.title, Type::Body.font(), c.text_primary, end - x);
    p.galley(pos2(x, ty - g.size().y / 2.), g, c.text_primary);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() && !control {
        open(s, r.url);
    }
    crate::ui::menu::context(&resp, t, |ui| context(ui, s, repo, r, linked.as_ref()));
    if !control
        && ui.rect_contains_pointer(Rect::from_min_max(pos2(x, ty - 10.), pos2(end, ty + 10.)))
    {
        resp.on_hover_text(r.title);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows_reserve_a_second_line_before_controls_can_crowd_the_title() {
        assert_eq!(LayoutRow::new(760., true, false).height, 36.);
        assert_eq!(LayoutRow::new(358., false, false).height, 60.);
        assert_eq!(LayoutRow::new(280., true, true).height, 90.);
        assert!(LayoutRow::new(590., false, true).second);
        assert_eq!(tint("1F89ba"), Some(Color32::from_rgb(31, 137, 186)));
        assert_eq!(tint("xyzxyz"), None);
        for key in ["merge", "pr-closed", "pr-draft", "pull-request", "chat"] {
            assert!(icons::exists(key), "{key}");
        }
    }
}
