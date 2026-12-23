//! Render the same row sequence used by the jump shortcuts.
use super::{Target, commands, model::Group, prefs, project, reorder, workspace_row};
use crate::{
    i18n::tf,
    state::{Action, AppState},
    theme::{
        ThemeTokens,
        fonts::{Weight, mono, sans},
    },
    ui::{
        agent_status::AgentState,
        icons,
        primitives::{radius, truncated},
        shortcut_badge,
    },
    views::{
        Cx,
        settings::sections::workspace::hotkeys::{Platform, binding_label},
        workspace_meta,
    },
};
use claudette::model::WorkspaceStatus;
use egui::{Align2, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

pub(super) fn reveal(ui: &Ui, s: &mut AppState, id: &str, resp: &Response) {
    if s.sidebar.reveal.as_deref() == Some(id) {
        s.sidebar.reveal = None;
        if !ui.clip_rect().contains_rect(resp.rect) {
            resp.scroll_to_me(None);
        }
    }
}

pub(super) fn shortcut(ui: &Ui, s: &AppState, t: &ThemeTokens, row: Rect, index: usize) {
    let alpha = shortcut_badge::opacity(ui.ctx());
    if index >= 9 || alpha <= 0. {
        return;
    }
    let Some(binding) =
        s.os.keymap
            .binding_for(crate::keymap::ShellCmd::Jump(index))
    else {
        return;
    };
    let keys = binding_label(Some(binding), Platform::current() == Platform::Mac);
    if keys.is_empty() {
        return;
    }
    let g = truncated(
        ui,
        &keys,
        mono(11., Weight::Medium),
        t.c.text_primary,
        row.width() * 0.45,
    );
    let size = vec2(g.size().x + 10., 18.);
    let r = Rect::from_center_size(row.right_center() - vec2(size.x * 0.5 + 7., 0.), size);
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(alpha);
    painter.rect(
        r,
        radius(t.radii.sm),
        t.c.surface_overlay,
        egui::Stroke::new(1., t.c.border_subtle),
        egui::StrokeKind::Inside,
    );
    painter.galley(r.center() - g.size() * 0.5, g, t.c.text_primary);
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, groups: &[Group]) {
    let mut targets = reorder::Targets::default();
    let mut next = 0;
    for (index, g) in groups.iter().enumerate() {
        let top = ui.next_widget_position().y;
        if g.project {
            ui.horizontal(|ui| {
                ui.add_space(8.);
                project::header(ui, s, cx.t, g, ui.available_width() - 8., index);
            });
        } else if !g.title.is_empty() {
            header(ui, s, cx.t, g);
        }
        if !g.collapsed {
            for &i in &g.rows {
                let row = item(
                    ui,
                    s,
                    cx,
                    i,
                    g.workers.get(&i).map_or(&[], Vec::as_slice),
                    if g.project { usize::MAX } else { next },
                );
                if g.project && reorder::enabled(s, i) {
                    targets.row(index, i, row);
                }
                next += 1;
            }
            if g.project
                && let Some(started) = s
                    .new_workspace
                    .as_ref()
                    .filter(|st| st.submitting && st.repo_id.as_ref() == Some(&g.key))
                    .and_then(|st| st.started)
            {
                creating_row(ui, cx.t, started);
            }
            if g.project {
                super::hidden::line(ui, s, cx.t, Some(&g.key));
            }
        }
        if g.project {
            let x = ui.max_rect().x_range();
            targets.project(
                index,
                Rect::from_min_max(
                    pos2(x.min + 8., top),
                    pos2(x.max - 8., ui.next_widget_position().y + 4.),
                ),
            );
        }
        ui.add_space(4.);
    }
    if s.sidebar.prefs.group != prefs::GroupBy::Project {
        super::hidden::line(ui, s, cx.t, None);
    }
    targets.finish(ui, s, cx.t, groups);
}

/// Matches `.wsItem.wsItemLoading`: 44px row, nested under the project header
/// at the same x column as sibling workspace names (8px margin + 24px row
/// padding + 14px glyph slot + 10px gap = 56px), dimmed to 0.6 opacity.
fn creating_row(ui: &mut Ui, t: &ThemeTokens, started: std::time::Instant) -> Rect {
    const ROW_H: f32 = 44.0;
    const TEXT_OFFSET_X: f32 = 8.0 + 24.0 + commands::GLYPH_SLOT + 10.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let inner = Rect::from_min_max(
        pos2(rect.left() + TEXT_OFFSET_X, rect.top()),
        pos2(
            (rect.right() - 16.0).max(rect.left() + TEXT_OFFSET_X),
            rect.bottom(),
        ),
    );
    let builder = egui::UiBuilder::new()
        .max_rect(inner)
        .layout(egui::Layout::left_to_right(egui::Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.set_opacity(0.6);
        let message = crate::i18n::t("sidebar", "creating_workspace");
        crate::ui::primitives::loading_label(ui, t, message, started);
    });
    rect
}

fn header(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, g: &Group) {
    let (full, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
    let r = full.shrink2(vec2(8., 0.));
    let resp = ui
        .interact(r, ui.auto_id_with(&g.key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| {
        let key = if g.collapsed {
            "expand_repo_aria"
        } else {
            "collapse_repo_aria"
        };
        let label = tf("sidebar", key, &[("name", &g.title)]);
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    if resp.hovered() {
        ui.painter().rect_filled(r, radius(6.), t.c.hover_bg);
    }
    let caret = Rect::from_center_size(r.left_center() + vec2(15., 0.), Vec2::splat(14.));
    crate::ui::icons::text_chevron(ui.painter(), caret, g.collapsed, t.c.text_dim);
    let title = ui.painter().text(
        caret.right_center() + vec2(6., 0.),
        Align2::LEFT_CENTER,
        &g.title,
        sans(13., Weight::SemiBold),
        t.c.text_primary,
    );
    let mut after = title.right();
    let running = running_count(s, g);
    if running > 0 {
        let badge = ui.painter().text(
            pos2(after + 8., r.center().y),
            Align2::LEFT_CENTER,
            running.to_string(),
            mono(11.5, Weight::Regular),
            t.c.text_dim,
        );
        after = badge.right();
        if ui.rect_contains_pointer(badge) {
            let tip = tf("sidebar", "repo_running_count", &[("count", &running)]);
            resp.clone().on_hover_text(tip);
        }
    }
    ui.painter().text(
        pos2(after + 12., r.center().y),
        Align2::LEFT_CENTER,
        g.rows.len().to_string(),
        mono(11., Weight::Regular),
        t.c.text_dim,
    );
    if resp.clicked() {
        let keys = &mut s.sidebar.prefs.collapsed;
        if !keys.remove(&g.key) {
            keys.insert(g.key.clone());
        }
        prefs::save(s);
    }
}

/// Busy agents in an Agent or PR group, collapsed workers included.
fn running_count(s: &AppState, g: &Group) -> usize {
    g.rows
        .iter()
        .chain(g.rows.iter().filter_map(|i| g.workers.get(i)).flatten())
        .filter(|&&i| s.workspace_state(&s.workspaces[i]) == AgentState::Running)
        .count()
}

pub(super) fn toggle(set: &mut std::collections::HashSet<String>, id: &str) {
    if !set.remove(id) {
        set.insert(id.to_owned());
    }
}

fn item(ui: &mut Ui, s: &mut AppState, cx: &Cx, i: usize, workers: &[usize], jump: usize) -> Rect {
    let w = &s.workspaces[i];
    let id = w.id.clone();
    let state = s.workspace_state(w);
    let archived = w.status == WorkspaceStatus::Archived;
    let member = s.factory.member(&id);
    let badge = member.map(crate::views::factory::sidebar::Badge::of);
    let factory = member
        .filter(|_| badge.as_ref().is_some_and(|b| b.lead))
        .map(|m| m.factory_id.clone());
    let rollup = factory.as_ref().map(|f| {
        crate::views::factory::sidebar::pills::Rollup::of(
            s,
            i,
            workers,
            !s.sidebar.expanded.contains(f),
        )
    });
    let (name, line, indent) = match &badge {
        Some(b) if b.lead => (b.name.clone(), String::new(), 0.),
        Some(b) => (b.name.clone(), b.line.clone(), b.indent),
        None => (
            w.name.clone(),
            if s.sidebar.prefs.branch {
                w.branch_name.clone()
            } else {
                String::new()
            },
            0.,
        ),
    };
    let commands = if !archived
        && s.settings
            .get("show_sidebar_running_commands")
            .is_some_and(|v| v == "true")
    {
        s.terminals.running_commands(&id)
    } else {
        vec![]
    };
    let expanded = s.sidebar.commands.contains(&id);
    let tags = tags(ui, s, cx.t, &id, !archived, factory.is_some());
    let compacting = workspace_meta::compacting(s, &id);
    let glyph_hint = workspace_meta::glyph_hint(state, compacting, archived);
    // Grouped by project the headers carry the shortcuts instead.
    let jump_hint = workspace_meta::jump_hint(s, jump, "jump_to_workspace");
    let scm = crate::scm_state::workspace_link(s, w);
    let link = scm.map(|link| crate::scm_state::link_title(link, "sidebar_scm_link_title"));
    let link_aria = scm.map(|link| crate::scm_state::link_title(link, "sidebar_scm_link_aria"));
    let turns = (s.sidebar.prefs.turns && factory.is_none())
        .then(|| s.active_session_id(&id))
        .flatten()
        .and_then(|cs| s.sessions.get(&id)?.iter().find(|c| c.id == cs))
        .map(|c| c.turn_count)
        .filter(|n| *n > 0);
    let draggable = reorder::enabled(s, i);
    ui.horizontal(|ui| {
        if matches!(&s.sidebar.dragging, Some(Target::Workspace(key)) if key == &id)
            || matches!(&s.sidebar.dragging, Some(Target::Project(key)) if key == &s.workspaces[i].repository_id) {
            ui.set_opacity(0.35);
        }
        ui.add_space(8. + indent);
        let width = ui.available_width() - 8.;
        let selected = s.selected_workspace.as_deref() == Some(&id);
        let pills=rollup.as_ref().map(|r|r.layout(ui,cx.t,width));
        let pills_w = pills.as_ref().map_or(0.,|p|p.width);
        let show_tags = tags.iter().map(Tag::width).sum::<f32>();
        let link = link.filter(|_| width - pills_w >= 130.);
        // The row actions keep their space, so hovering never hides the tags.
        let actions = if archived { 42. } else { 22. };
        let right_block = pills.as_ref().map_or(actions, |p| p.width.max(actions));
        let reserve = right_block + if link.is_some() { 18. } else { 0. } + show_tags;
        let hover_actions = !s.ws_ops.in_flight(&id)
            && s.sidebar.dragging.is_none()
            && !(jump < 9 && shortcut_badge::opacity(ui.ctx()) > 0.);
        let hover_width = if hover_actions {
            (if archived { 46. } else { 24. }) + if link.is_some() { 18. } else { 0. }
        } else { 0. };
        let lines=commands::Lines::new(!line.is_empty(),commands.len(),expanded);
        let (resp,info) = workspace_row(
            ui, cx, archived,factory.is_some(), &name, &line, state, s.environment.hint(&id), lines, selected, width, reserve,hover_width,draggable,
            glyph_hint, jump_hint,
        );
        let mut spoken = spoken_row(&name, &line, state, archived, turns, link_aria.as_deref());
        // There is no group node around the workers; say it on each.
        if let Some(m) = s.factory.member(&id).filter(|_| badge.as_ref().is_some_and(|b| !b.lead)) {
            let group = tf("sidebar", "factory_workers_aria", &[("name", &m.factory_name)]);
            spoken = format!("{spoken}, {group}");
        }
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, selected, &spoken)
        });
        commands::List{info,lines,commands:&commands,expanded}.show(ui,s,cx.t,&resp,&id);
        if draggable { reorder::begin(s,&resp,||Target::Workspace(id.clone())); }
        let rect = resp.rect;
        reveal(ui, s, &id, &resp);
        if let Some(b) = &badge {
            if !b.lead {crate::views::factory::sidebar::paint_guide(ui,cx.t,rect);}
            else if let Some(pills)=pills {
                let tooltip=format!("{} · {}",b.name,b.line);
                if let Some(action)=pills.show(ui,cx.t,&resp,&tooltip){
                    s.factory.reveal_chat(&action.workspace,&mut s.sidebar.expanded);
                    s.act(action.into_action());
                    return rect;
                }
            }
        }
        if let Some(tooltip) = &link {
            let x = rect.right()-8.-reserve;
            let r = Rect::from_center_size(pos2(x + 7., rect.center().y), Vec2::splat(14.));
            icons::paint(ui.painter(), r, "link", cx.t.c.text_muted);
            if ui.rect_contains_pointer(r) {
                resp.clone().on_hover_text(tooltip);
            }
        }
        let mut x = rect.right() - 8. - reserve + if link.is_some() { 18. } else { 0. };
        for tag in tags {
            let width = tag.width();
            let size = tag.galley.size();
            let icon = !tag.glyph.is_empty();
            let r = Rect::from_min_size(pos2(x, rect.center().y - 9.), vec2(width - 4., 18.));
            if icon {
                // The PR tag here has no chip and a 14px glyph.
                let pr = tag.glyph != "chat";
                if !pr {
                    ui.painter().rect_filled(r, radius(4.), cx.t.c.hover_bg);
                }
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(
                        r.left_center() + vec2(if pr { 9. } else { 10. }, 0.),
                        Vec2::splat(if pr { 14. } else { 12. }),
                    ),
                    tag.glyph,
                    tag.fg,
                );
            }
            ui.painter().galley(
                r.left_center() + vec2(if icon { 20. } else { 2. }, -size.y * 0.5),
                tag.galley,
                tag.fg,
            );
            if ui.rect_contains_pointer(r) && !tag.title.is_empty() {
                resp.clone().on_hover_text(tag.title);
            }
            x += width;
        }
        if let Some(f) = &factory {
            let caret =
                Rect::from_center_size(rect.left_center() + vec2(19., 0.), Vec2::splat(14.));
            crate::ui::icons::text_chevron(
                ui.painter(),
                caret,
                !s.sidebar.expanded.contains(f),
                cx.t.c.text_dim,
            );
            let toggle_workers = ui.interact(caret.expand(4.), resp.id.with("workers"), Sense::click());
            toggle_workers.widget_info(|| {
                let key = if s.sidebar.expanded.contains(f) {
                    "factory_collapse_aria"
                } else {
                    "factory_expand_aria"
                };
                let factory = s.factory.member(&id).map_or(name.as_str(), |m| &m.factory_name);
                let label = tf("sidebar", key, &[("name", &factory)]);
                egui::WidgetInfo::labeled(egui::Role::Button, true, label)
            });
            if toggle_workers.clicked() {
                toggle(&mut s.sidebar.expanded, f);
                return rect;
            }
        }
        crate::views::sidebar_menu::row_extras(ui, s, cx, &id, &resp, hover_actions);
        shortcut(ui, s, cx.t, rect, jump);
        if factory.is_none() {
            crate::prefetch::row(ui, s, &id, &resp);
        }
        if resp.clicked() {
            if factory.is_some() && !archived {
                s.act(Action::Factory(crate::factory_state::FactoryAction::OpenPortfolio(s.workspaces[i].repository_id.clone())));
            } else {
                s.act(Action::SelectWorkspace(id.clone()));
            }
        }
        rect
    }).inner
}

/// The row's name: its text, then what its badges only paint.
fn spoken_row(
    name: &str,
    line: &str,
    state: AgentState,
    archived: bool,
    turns: Option<u32>,
    link: Option<&str>,
) -> String {
    let mut parts = vec![name.to_owned()];
    if !line.is_empty() {
        parts.push(line.to_owned());
    }
    let badge = match state {
        _ if archived => None,
        AgentState::NeedsYou => Some("status_badge_ask_aria"),
        AgentState::Plan => Some("status_badge_plan_aria"),
        AgentState::Done => Some("status_badge_completed_aria"),
        _ => None,
    };
    parts.extend(badge.map(|key| crate::i18n::t("sidebar", key).to_owned()));
    parts.extend(turns.map(|n| tf("sidebar", "turn_count_aria", &[("count", &n)])));
    parts.extend(link.map(str::to_owned));
    parts.join(", ")
}

struct Tag {
    /// Empty for the plain elapsed time.
    glyph: &'static str,
    galley: std::sync::Arc<egui::Galley>,
    title: String,
    fg: egui::Color32,
}

impl Tag {
    /// Its pill and the 4px gap after it.
    fn width(&self) -> f32 {
        self.galley.size().x + if self.glyph.is_empty() { 8. } else { 28. }
    }
}

fn tags(ui: &Ui, s: &AppState, t: &ThemeTokens, id: &str, active: bool, lead: bool) -> Vec<Tag> {
    let mut out = Vec::new();
    let paint = |text| {
        ui.painter()
            .layout_no_wrap(text, mono(11., Weight::Medium), egui::Color32::PLACEHOLDER)
    };
    if let Some(time) = workspace_meta::elapsed(ui.ctx(), s, id) {
        out.push(Tag {
            glyph: "",
            galley: ui.painter().layout_no_wrap(
                time,
                mono(11., Weight::Regular),
                egui::Color32::PLACEHOLDER,
            ),
            title: String::new(),
            fg: t.c.text_muted,
        });
    }
    if s.sidebar.prefs.turns
        && !lead
        && let Some(cs) = s.active_session_id(id)
        && let Some(session) = s
            .sessions
            .get(id)
            .and_then(|v| v.iter().find(|c| c.id == cs))
        && session.turn_count > 0
    {
        out.push(Tag {
            glyph: "chat",
            galley: paint(session.turn_count.to_string()),
            fg: t.c.text_muted,
            title: crate::i18n::tf(
                "sidebar",
                "turn_count_title",
                &[("count", &session.turn_count)],
            ),
        });
    }
    if active
        && s.sidebar.prefs.pr
        && let Some(pr) = s.pr.get(id)
        && let Some(tag) = workspace_meta::pr_tag(pr)
    {
        out.push(Tag {
            glyph: tag.glyph,
            galley: paint(pr.number.map_or_else(String::new, |n| format!("#{n}"))),
            fg: if tag.failing {
                t.c.status_stopped
            } else {
                t.c.text_muted
            },
            title: tag.title,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::backend::PrSummary;
    use crate::state::{AppState, LiveTurn, tests_support};
    use crate::theme::{DEFAULT_DARK, ThemeRegistry};
    use egui::{Event, Pos2, Rect, vec2};

    #[test]
    fn a_row_speaks_the_badges_it_paints() {
        let name = super::spoken_row(
            "fox",
            "feat/x",
            super::AgentState::NeedsYou,
            false,
            Some(2),
            Some("PR #3: Fix"),
        );
        assert_eq!(
            name,
            "fox, feat/x, Question requires attention, 2 completed turns, PR #3: Fix"
        );
        let archived = super::spoken_row("fox", "", super::AgentState::Done, true, None, None);
        assert_eq!(archived, "fox");
    }

    #[test]
    fn running_rows_keep_elapsed_and_pr_tag_when_narrow_and_hovered() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = ThemeRegistry::load();
        let tokens = themes.get(DEFAULT_DARK);
        let cx = crate::views::Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &themes,
            appearance: &Default::default(),
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let mut s = AppState {
            repos: vec![tests_support::repository("r")],
            workspaces: vec![tests_support::workspace("w")],
            ..Default::default()
        };
        s.sidebar.prefs.group = super::prefs::GroupBy::Agent;
        let mut turn = LiveTurn::new("w".into());
        turn.started -= std::time::Duration::from_secs(120);
        s.live.insert("c".into(), turn);
        s.pr.insert(
            "w".into(),
            PrSummary {
                number: Some(34),
                state: Some("open".into()),
                ..Default::default()
            },
        );
        let mut texts = |events: Vec<Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(190., 500.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let groups = super::super::model::groups(&s);
                    super::show(ui, &mut s, &cx, &groups);
                },
            );
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let rest = texts(vec![]);
        let row = rest.iter().find(|(t, _)| t == "#34").expect("PR tag").1;
        let hovered = texts(vec![Event::PointerMoved(row)]);
        let hovered = [hovered, texts(vec![])].concat();
        for want in ["2m", "#34", "Running", "1"] {
            assert!(hovered.iter().any(|(t, _)| t == want), "missing {want}");
        }
        assert_eq!(hovered.iter().filter(|(t, _)| t == "#34").count(), 2);
    }

    #[test]
    fn creating_workspace_row_nests_below_sibling_workspaces() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = ThemeRegistry::load();
        let tokens = themes.get(DEFAULT_DARK);
        let cx = crate::views::Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &themes,
            appearance: &Default::default(),
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let mut ws = tests_support::workspace("w");
        ws.repository_id = "r".into();
        ws.name = "existing-ws".into();
        let mut s = AppState {
            repos: vec![tests_support::repository("r")],
            workspaces: vec![ws],
            new_workspace: Some(crate::state::NewWorkspaceState {
                repo_id: Some("r".into()),
                submitting: true,
                started: Some(std::time::Instant::now()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 500.))),
                ..Default::default()
            },
            |ui| {
                let groups = super::super::model::groups(&s);
                super::show(ui, &mut s, &cx, &groups);
            },
        );
        out.textures_delta.clear();
        let texts: Vec<(String, Pos2)> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
                _ => None,
            })
            .collect();
        let creating_label = crate::i18n::t("sidebar", "creating_workspace");
        let sibling = texts
            .iter()
            .find(|(t, _)| t == "existing-ws")
            .expect("existing workspace row")
            .1;
        let creating = texts
            .iter()
            .find(|(t, _)| t == creating_label)
            .expect("creating workspace row")
            .1;
        assert!(
            creating.y > sibling.y,
            "creating row ({creating:?}) should sit below sibling ({sibling:?})"
        );
        assert!(
            (creating.x - sibling.x).abs() < 1.0,
            "creating row ({creating:?}) should nest at sibling x ({sibling:?})"
        );
    }

    #[test]
    fn holding_command_paints_jump_badges_on_rows_and_skips_unbound() {
        use egui::{Event, Modifiers, Pos2, RawInput};
        let ctx = egui::Context::default();
        let themes = ThemeRegistry::load();
        let tokens = themes.get(DEFAULT_DARK);
        let cx = crate::views::Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &themes,
            appearance: &Default::default(),
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let mut ws1 = tests_support::workspace("w1");
        ws1.repository_id = "r".into();
        ws1.name = "alpha".into();
        let mut ws2 = tests_support::workspace("w2");
        ws2.repository_id = "r".into();
        ws2.name = "beta".into();
        let mut s = AppState {
            repos: vec![tests_support::repository("r")],
            workspaces: vec![ws1, ws2],
            ..Default::default()
        };
        s.sidebar.prefs.group = super::super::prefs::GroupBy::None;
        // Unbind jump 2 so we also verify no "-" badge is drawn.
        s.settings.insert(
            "keybinding:global.jump-to-project-2".into(),
            "disabled".into(),
        );
        s.os.refresh_keymap(&s.settings);

        let mut render = |time: f64, mods: Modifiers| {
            let mut out = ctx.run_ui(
                RawInput {
                    time: Some(time),
                    focused: true,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 400.))),
                    events: vec![Event::ModifiersChanged(mods)],
                    ..Default::default()
                },
                |ui| {
                    super::shortcut_badge::watch(ui.ctx());
                    let groups = super::super::model::groups(&s);
                    super::show(ui, &mut s, &cx, &groups);
                },
            );
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        let expected = if super::Platform::current() == super::Platform::Mac {
            "⌘1"
        } else {
            "Ctrl+1"
        };
        // Start hold at t=1.0; after delay+fade (t=2.1) badge 1 is painted and unbound 2 is not "-".
        assert!(
            !render(1.0, Modifiers::COMMAND)
                .iter()
                .any(|t| t == expected)
        );
        let texts = render(2.1, Modifiers::COMMAND);
        assert!(
            texts.iter().any(|t| t == expected),
            "missing {expected} in {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "-"),
            "unbound badge painted '-': {texts:?}"
        );
    }
}
