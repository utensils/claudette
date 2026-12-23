//! Settings toolbar: search, optional repository scope and Modified only.
use super::{SettingsAction, registry::REPO_SECTION_PREFIX, widgets};
use crate::i18n::t;
use crate::state::{Action, AppState};
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{segmented_labels, truncated};
use crate::views::Cx;
use egui::{Color32, Id, Key, Rect, Sense, Ui, UiBuilder, pos2, vec2};

pub(super) fn handle_escape(ui: &Ui, s: &mut AppState) {
    if !ui.input(|i| i.key_pressed(Key::Escape))
        || egui::Popup::is_any_open(ui.ctx())
        || ui.memory(|m| m.top_modal_layer().is_some())
        || s.settings_ui.workspace.keyboard.rebinding.is_some()
        || (s.settings_ui.query.trim().is_empty()
            && !s.settings_ui.modified_only
            && s.settings_ui.agents.mounted == s.settings_ui.section
            && s.settings_ui.agents.pinned.confirming_delete())
        || s.palette.is_some()
        || s.finder.is_some()
        || s.os.shortcuts.is_some()
        || s.confirm.is_some()
    {
        return;
    }
    // egui clears focus before delivering the event. A field gets the first
    // Escape (and the search box clears a nonempty query before blurring).
    if let Some(id) = s
        .settings_ui
        .last_focus
        .or_else(|| ui.memory(|m| m.focused()))
    {
        if id == Id::unique("settings-search") && !s.settings_ui.query.is_empty() {
            s.settings_ui.query.clear();
            s.settings_ui.scroll_to_top = true;
            s.settings_ui.focus_search = true;
        } else {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
    } else {
        s.act(Action::OpenSettings);
    }
}

pub(super) fn scope_repo(s: &AppState) -> Option<&claudette::model::Repository> {
    let section = &s.settings_ui.section;
    let page = section.strip_prefix(REPO_SECTION_PREFIX);
    if page.is_none() && section != "pinned-prompts" {
        return None;
    }
    let id = page.or_else(|| match s.settings_ui.return_to {
        crate::state::View::Portfolio => s.factory.portfolio_repo.as_deref(),
        crate::state::View::ScmLists => s.scm.repo.as_deref(),
        _ => s
            .selected_workspace
            .as_deref()
            .and_then(|id| s.workspace(id))
            .map(|ws| ws.repository_id.as_str()),
    });
    id.and_then(|id| s.repo(id)).or_else(|| s.repos.first())
}

fn set_scope(s: &mut AppState, repo: bool) {
    if s.settings_ui.section.starts_with(REPO_SECTION_PREFIX) {
        if !repo {
            s.act(Action::Settings(SettingsAction::Open("git".into())));
        }
    } else {
        s.settings_ui.repo_scope = repo;
    }
}

/// Search flexes from a 320px basis. Keep a complete line for it if the
/// adjacent controls would leave too little room for the placeholder.
fn layout(width: f32, scope: Option<f32>, chip: f32) -> (Rect, Option<Rect>, Rect) {
    let scope_and_gap = scope.map_or(0., |w| w + 8.);
    let all_fit = 320. + scope_and_gap + chip + 8. <= width;
    let first_fits = scope.is_some() && 320. + scope_and_gap <= width;
    let search_w = if all_fit {
        width - scope_and_gap - 8. - chip
    } else if first_fits {
        width - scope_and_gap
    } else {
        width
    };
    let search = Rect::from_min_size(egui::Pos2::ZERO, vec2(search_w, 36.));
    let repo = scope.map(|w| {
        let pos = if first_fits {
            pos2(search.right() + 8., 2.)
        } else {
            pos2(0., 44.)
        };
        Rect::from_min_size(pos, vec2(w, 32.))
    });
    let chip_pos = if all_fit {
        pos2(width - chip, 6.)
    } else if let Some(rect) = repo.filter(|r| r.top() > search.bottom()) {
        if rect.right() + chip + 8. <= width {
            pos2(rect.right() + 8., rect.top() + 4.)
        } else {
            pos2(0., rect.bottom() + 8.)
        }
    } else {
        pos2(0., 44.)
    };
    (search, repo, Rect::from_min_size(chip_pos, vec2(chip, 24.)))
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, total: usize, page_w: f32) {
    let chip_label = t("settings", "filter_modified_only");
    let chip_w = (22.
        + widgets::galley(ui, chip_label, Type::Caption.font(), Color32::WHITE)
            .size()
            .x
        + widgets::galley(
            ui,
            &total.to_string(),
            mono(11.5, Weight::Regular),
            Color32::WHITE,
        )
        .size()
        .x)
        .ceil();
    let repo = scope_repo(s)
        .filter(|_| s.settings_ui.query.trim().is_empty() && !s.settings_ui.modified_only)
        .map(|r| r.name.clone());
    let all = t("settings", "scope_all_repositories");
    let labels = repo.as_ref().map(|name| {
        let room = (page_w - 56.).max(2.);
        let a = truncated(
            ui,
            all,
            sans(Type::Caption.size(), Weight::Medium),
            Color32::PLACEHOLDER,
            room * 0.58,
        );
        let b = truncated(
            ui,
            name,
            mono(Type::Caption.size(), Weight::Regular),
            Color32::PLACEHOLDER,
            (room - a.size().x).min(260.),
        );
        vec![a, b]
    });
    let scope_w = labels.as_ref().map(|v| v[0].size().x + v[1].size().x + 56.);
    let (search, scope, chip) = layout(page_w, scope_w, chip_w);
    let h = search
        .bottom()
        .max(chip.bottom())
        .max(scope.map_or(0., |r| r.bottom()));
    let (rect, _) = ui.allocate_exact_size(vec2(page_w, h), Sense::hover());
    let mut child =
        |area: Rect| ui.new_child(UiBuilder::new().max_rect(area.translate(rect.min.to_vec2())));
    let resp = widgets::search_field(
        &mut child(search),
        cx.t,
        Id::unique("settings-search"),
        &mut s.settings_ui.query,
        t("settings", "search_placeholder"),
        search.width(),
    );
    if std::mem::take(&mut s.settings_ui.focus_search) {
        resp.request_focus();
    }
    if resp.changed() {
        s.settings_ui.scroll_to_top = true;
    }
    if let (Some(area), Some(name), Some(labels)) = (scope, repo, labels) {
        let mut selected =
            s.settings_ui.section.starts_with(REPO_SECTION_PREFIX) || s.settings_ui.repo_scope;
        let mut scope_ui = child(area);
        super::a11y::group(&scope_ui, t("settings", "scope_label"));
        if segmented_labels(
            &mut scope_ui,
            cx.t,
            &mut selected,
            &[(false, all), (true, &name)],
            labels,
        )
        .changed()
        {
            set_scope(s, selected);
        }
    }
    if widgets::filter_chip(
        &mut child(chip),
        cx.t,
        chip_label,
        Some(total),
        s.settings_ui.modified_only,
    )
    .clicked()
    {
        s.settings_ui.modified_only = !s.settings_ui.modified_only;
        s.settings_ui.scroll_to_top = true;
    }
    ui.add_space(24.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_and_filter_wrap_without_covering_search_or_each_other() {
        for width in (288..1100).step_by(7) {
            let w = width as f32;
            for scope in [None, Some(228.), Some(w.min(412.))] {
                let (search, scope, chip) = layout(w, scope, 116.);
                assert!(search.width() >= 288. && search.right() <= w);
                assert!(chip.right() <= w && !search.intersects(chip));
                if let Some(r) = scope {
                    assert!(r.right() <= w && !search.intersects(r) && !chip.intersects(r));
                }
            }
        }
    }
}
