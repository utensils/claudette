//! The project's name, path, base branch and actions.

use claudette::model::Repository;
use egui::{Align, Layout, Rect, Sense, Ui, Vec2, pos2, vec2};

use crate::backend::Command;
use crate::backend::scm::{ListKind, ScmCmd};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{Button, truncated};
use crate::views::settings::sections::agents::repo_icon;

/// The provider plugin the open pull request list came from.
pub(super) fn provider<'a>(s: &'a AppState, repo: &str) -> Option<&'a str> {
    let key = (
        repo.to_owned(),
        ListKind::Prs(claudette::scm::types::PullRequestScope::Open),
    );
    s.scm.lists.get(&key)?.provider.as_deref()
}

fn icon_only(ui: &mut Ui, t: &ThemeTokens, glyph: &str, label: &str) -> egui::Response {
    let response = Button::new("").icon(glyph).show(ui, t);
    crate::ui::primitives::name_control(&response, label, false);
    response.on_hover_text(label)
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &Repository,
    remote: bool,
    primary: bool,
) {
    let width = ui.available_width();
    let provider = (!remote)
        .then(|| provider(s, &repo.id).map(str::to_owned))
        .flatten();
    if provider.is_some() && !s.scm.repo_urls.contains_key(&repo.id) {
        s.scm.repo_urls.insert(repo.id.clone(), None);
        s.send(Command::Scm(ScmCmd::LoadRepoUrl {
            repo_id: repo.id.clone(),
        }));
    }
    let url = provider
        .is_some()
        .then(|| s.scm.repo_urls.get(&repo.id).cloned().flatten())
        .flatten();
    let branch = repo
        .base_branch
        .clone()
        .filter(|b| !b.is_empty())
        .or_else(|| s.base_branches.get(&repo.id).cloned())
        .map(|b| b.strip_prefix("origin/").unwrap_or(&b).to_owned());
    if branch.is_none() && !remote {
        crate::views::dashboard::workspaces::resolve_base(s, &repo.id);
    }
    let branch = branch.map(|b| tf("common", "project_branches_from", &[("branch", &b)]));
    let open = match provider.as_deref() {
        Some("scm-github" | "github") => {
            tf("common", "project_open_on", &[("provider", &"GitHub")])
        }
        Some("scm-gitlab" | "gitlab") => {
            tf("common", "project_open_on", &[("provider", &"GitLab")])
        }
        _ => tr("common", "project_open_on_web").to_owned(),
    };
    let new = tr("common", "project_new_workspace");
    let new_width = ui
        .painter()
        .layout_no_wrap(
            new.to_owned(),
            sans(Type::BodyStrong.size(), Weight::Medium),
            t.c.text_primary,
        )
        .size()
        .x
        + 44.0;
    let actions_width = new_width + 8.0 + 40.0 + if url.is_some() { 48.0 } else { 0.0 };
    // The text keeps its natural width until the actions need their own line.
    let title_font = Type::TitleLg.font();
    let name_width = ui
        .painter()
        .layout_no_wrap(repo.name.clone(), title_font.clone(), t.c.text_primary)
        .size()
        .x
        + 26.0;
    let meta_font = mono(Type::Meta.size(), Weight::Regular);
    let measure = |ui: &Ui, text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), meta_font.clone(), t.c.text_muted)
            .size()
            .x
    };
    let meta_width =
        measure(ui, &repo.path) + branch.as_deref().map_or(0.0, |b| measure(ui, b) + 6.0);
    let wraps = name_width.max(meta_width) + 12.0 + actions_width > width;
    let text_width = if wraps {
        width
    } else {
        (width - actions_width - 12.0).max(1.0)
    };
    let top = ui.cursor().min;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
    let icon = Rect::from_center_size(pos2(top.x + 8.0, top.y + 13.0), Vec2::splat(16.0));
    match repo.icon.as_deref().filter(|i| !i.is_empty()) {
        Some(glyph) => repo_icon::paint(ui.painter(), icon, glyph, t.c.text_muted),
        None => icons::paint(ui.painter(), icon, "repository", t.c.text_muted),
    }
    let name = truncated(
        ui,
        &repo.name,
        title_font,
        t.c.text_primary,
        text_width - 26.0,
    );
    let name_rect = Rect::from_min_size(pos2(top.x + 26.0, top.y + 1.0), name.size());
    ui.painter().galley(name_rect.min, name, t.c.text_primary);
    ui.interact(
        name_rect,
        ui.scope_id().with("project-name"),
        Sense::hover(),
    )
    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &repo.name));
    let branch_width = branch.as_deref().map_or(0.0, |b| measure(ui, b) + 6.0);
    let path = truncated(
        ui,
        &repo.path,
        meta_font.clone(),
        t.c.text_muted,
        text_width - branch_width,
    );
    let path_rect = Rect::from_min_size(pos2(top.x, top.y + 28.0), path.size());
    ui.painter().galley(path_rect.min, path, t.c.text_muted);
    ui.interact(
        path_rect,
        ui.scope_id().with("project-path"),
        Sense::hover(),
    )
    .on_hover_text(&repo.path);
    if let Some(branch) = &branch {
        ui.painter().text(
            pos2(path_rect.right() + 6.0, path_rect.center().y),
            egui::Align2::LEFT_CENTER,
            branch,
            meta_font,
            t.c.text_muted,
        );
    }
    let area = if wraps {
        ui.add_space(12.0);
        ui.allocate_exact_size(vec2(width, 32.0), Sense::hover()).0
    } else {
        Rect::from_min_max(
            pos2(rect.right() - actions_width, rect.center().y - 16.0),
            pos2(rect.right(), rect.center().y + 16.0),
        )
    };
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("project-actions")
            .max_rect(area)
            .layout(Layout::right_to_left(Align::Center)),
    );
    actions.spacing_mut().item_spacing.x = 8.0;
    // Right to left, so the reading and Tab order stay: web, settings, new.
    let creating = s.new_workspace.is_some();
    let button = if primary {
        Button::primary(new)
    } else {
        Button::new(new)
    };
    if button
        .icon("add")
        .enabled(!creating && repo.path_valid)
        .show(&mut actions, t)
        .clicked()
    {
        s.act(Action::ShowNewWorkspace(Some(repo.id.clone())));
    }
    if icon_only(
        &mut actions,
        t,
        "settings",
        tr("common", "project_settings"),
    )
    .clicked()
    {
        crate::views::settings::open_at(s, &format!("repo:{}", repo.id));
    }
    if let Some(url) = url
        && icon_only(&mut actions, t, "open-external", &open).clicked()
    {
        s.act(Action::OpenUrl(url));
    }
}
