//! Drag the rows as displayed. Only the project/manual view defines a
//! persistent workspace order. Keep hidden siblings out of hit testing.
use super::{
    model::{Group, Target},
    prefs::{GroupBy, SortBy},
};
use crate::{
    backend::{
        Command,
        repo_ops::{RepoCmd, SidebarOrder, order_key},
    },
    state::AppState,
    theme::{
        ThemeTokens,
        fonts::{Weight, mono},
    },
    ui::primitives::radius,
};
use claudette::model::MembershipRole;
use egui::{CursorIcon, Key, PointerButton, Rect, Response, Ui, pos2, vec2};
use std::collections::{HashMap, HashSet};

pub(super) fn enabled(s: &AppState, index: usize) -> bool {
    s.sidebar.prefs.group == GroupBy::Project
        && s.sidebar.prefs.sort == SortBy::Manual
        && !s
            .factory
            .member(&s.workspaces[index].id)
            .is_some_and(|m| m.role == MembershipRole::Worker)
}

pub(super) fn begin(s: &mut AppState, resp: &Response, target: impl FnOnce() -> Target) {
    if resp.drag_started_by(PointerButton::Primary) {
        s.sidebar.dragging = Some(target());
    }
}

pub(super) fn save(s: &mut AppState, order: SidebarOrder) {
    s.send(Command::Repo(RepoCmd::Order(order)));
}

/// Reflect a committed write, including the store order used by jump
/// shortcuts. Other projects retain their slots in the workspace array.
pub(crate) fn apply_order(s: &mut AppState, order: SidebarOrder) {
    match order {
        SidebarOrder::Automatic(id) => {
            s.settings.remove(&order_key(&id));
        }
        SidebarOrder::Projects(ids) => {
            let ranks = ranks(&ids);
            for r in &mut s.repos {
                if let Some(&rank) = ranks.get(r.id.as_str()) {
                    r.sort_order = rank as i32;
                }
            }
            s.repos.sort_by_key(|r| r.sort_order);
        }
        SidebarOrder::Workspaces { repo_id, ids } => {
            s.settings.insert(order_key(&repo_id), "manual".into());
            let mut slots = Vec::new();
            let ranks = ranks(&ids);
            let mut positions = HashMap::new();
            for (i, w) in s.workspaces.iter_mut().enumerate() {
                if w.repository_id == repo_id
                    && let Some(&rank) = ranks.get(w.id.as_str())
                {
                    w.sort_order = rank as i32;
                    positions.insert(rank, i);
                    slots.push(i);
                }
            }
            let mut slots = slots.into_iter();
            for rank in 0..ids.len() {
                if let Some(src) = positions.remove(&rank)
                    && let Some(dst) = slots.next()
                    && src != dst
                {
                    positions.insert(s.workspaces[dst].sort_order as usize, src);
                    s.workspaces.swap(src, dst);
                }
            }
        }
    }
}

fn ranks(ids: &[String]) -> HashMap<&str, usize> {
    ids.iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect()
}

fn moved(mut ids: Vec<String>, from: &str, to: &str, after: bool) -> Option<Vec<String>> {
    let src = ids.iter().position(|id| id == from)?;
    let at = ids.iter().position(|id| id == to)? + usize::from(after);
    let dst = at - usize::from(at > src);
    if dst == src {
        return None;
    }
    let item = ids.remove(src);
    ids.insert(dst, item);
    Some(ids)
}

fn order(
    s: &AppState,
    group: &Group,
    src: &Target,
    row: Option<usize>,
    after: bool,
) -> Option<SidebarOrder> {
    if !group.project {
        return None;
    }
    match (src, row) {
        (Target::Project(from), None) => {
            let mut projects: Vec<_> = s.repos.iter().collect();
            projects.sort_by_key(|r| r.sort_order);
            let ids = projects.into_iter().map(|r| r.id.clone()).collect();
            moved(ids, from, &group.key, after).map(SidebarOrder::Projects)
        }
        (Target::Workspace(from), Some(index)) if enabled(s, index) => {
            let visible = group
                .rows
                .iter()
                .filter(|&&i| enabled(s, i))
                .map(|&i| s.workspaces[i].id.clone())
                .collect();
            let mut ids = moved(visible, from, &s.workspaces[index].id, after)?;
            let shown: HashSet<_> = ids.iter().map(String::as_str).collect();
            let mut hidden: Vec<_> = s
                .workspaces
                .iter()
                .filter(|w| w.repository_id == group.key && !shown.contains(w.id.as_str()))
                .collect();
            hidden.sort_by_key(|w| w.sort_order);
            ids.extend(hidden.into_iter().map(|w| w.id.clone()));
            Some(SidebarOrder::Workspaces {
                repo_id: group.key.clone(),
                ids,
            })
        }
        _ => None,
    }
}

/// `TabDragGhost`: the row's name, at the row's size, following the pointer
/// where it was grabbed.
fn ghost(ui: &Ui, t: &ThemeTokens, name: &str, row: Rect) {
    let (Some(pos), Some(origin)) =
        ui.input(|i| (i.pointer.latest_pos(), i.pointer.press_origin()))
    else {
        return;
    };
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("sidebar-drag-ghost"));
    let p = ui.ctx().layer_painter(layer);
    let rect = Rect::from_min_size(pos - (origin - row.min), row.size());
    let corner = radius(t.radii.sm);
    p.add(t.shadow_lg.to_egui().as_shape(rect, corner));
    p.rect(
        rect,
        corner,
        t.c.sidebar_bg,
        egui::Stroke::new(1., t.c.sidebar_border),
        egui::StrokeKind::Inside,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.into(),
        mono(11., Weight::Regular),
        t.c.text_primary,
    );
    job.wrap.max_width = (rect.width() - 16.).clamp(1., 220.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = p.layout_job(job);
    p.galley(
        pos2(rect.left() + 8., rect.center().y - g.size().y / 2.),
        g,
        t.c.text_primary,
    );
}

#[derive(Default)]
pub(super) struct Targets {
    // Group bounds include expanded rows. Workspace targets exclude worker
    // rows and the list of running shells below each workspace.
    projects: Vec<(usize, Rect)>,
    rows: Vec<(usize, usize, Rect)>,
}

impl Targets {
    pub fn project(&mut self, index: usize, rect: Rect) {
        self.projects.push((index, rect));
    }
    pub fn row(&mut self, group: usize, index: usize, rect: Rect) {
        self.rows.push((group, index, rect));
    }

    pub fn finish(self, ui: &Ui, s: &mut AppState, t: &ThemeTokens, groups: &[Group]) {
        let Some(src) = s.sidebar.dragging.as_ref() else {
            return;
        };
        if let Target::Workspace(id) = src
            && let Some(w) = s.workspaces.iter().position(|w| w.id == *id)
            && let Some(&(_, _, row)) = self.rows.iter().find(|r| r.1 == w)
        {
            ghost(ui, t, &s.workspaces[w].name, row);
        }
        let (pos, held, released, cancel) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.key_pressed(Key::Escape),
            )
        });
        if cancel || (!held && !released) {
            s.sidebar.dragging = None;
            return;
        }
        let hit = pos.filter(|p| ui.clip_rect().contains(*p)).and_then(|p| {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let clip = ui.clip_rect();
            if held {
                let delta = if p.y < clip.top() + 20. {
                    8.
                } else if p.y > clip.bottom() - 20. {
                    -8.
                } else {
                    0.
                };
                if delta != 0. {
                    ui.scroll_with_delta(vec2(0., delta));
                    ui.ctx().request_repaint();
                }
            }
            let (group, row, r) = match src {
                Target::Project(_) => {
                    let &(g, r) = self
                        .projects
                        .iter()
                        .find(|(_, r)| r.y_range().contains(p.y))?;
                    (g, None, r)
                }
                Target::Workspace(_) => {
                    let &(g, i, r) = self.rows.iter().find(|(_, _, r)| r.contains(p))?;
                    (g, Some(i), r)
                }
            };
            let after = p.y >= r.center().y;
            let next = order(s, &groups[group], src, row, after)?;
            let y = if after { r.bottom() } else { r.top() };
            let line = Rect::from_center_size(pos2(r.center().x, y), vec2(r.width(), 2.));
            ui.painter()
                .rect_filled(line, egui::CornerRadius::same(1), t.c.focus_ring);
            Some(next)
        });
        if released {
            s.sidebar.dragging = None;
            if let Some(next) = hit {
                save(s, next);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::tests_support::{repository, workspace},
        views::sidebar::model::groups,
    };

    fn sample() -> AppState {
        let mut s = AppState {
            repos: vec![repository("r"), repository("second"), repository("third")],
            workspaces: vec![
                workspace("a"),
                workspace("z"),
                workspace("b"),
                workspace("c"),
                workspace("h"),
                workspace("k"),
            ],
            ..Default::default()
        };
        s.workspaces[1].repository_id = "second".into();
        s.workspaces[4].sleeping = true;
        s.workspaces[4].sort_order = 6;
        s.workspaces[5].sleeping = true;
        s.workspaces[5].sort_order = 3;
        s.sidebar.prefs.hide_sleeping = true;
        s
    }
    #[test]
    fn drops_follow_visible_order_keep_hidden_siblings_and_leave_other_projects_alone() {
        let mut s = sample();
        let rows = groups(&s);
        let a = Target::Workspace("a".into());
        assert!(order(&s, &rows[1], &a, Some(1), true).is_none());
        assert!(order(&s, &rows[0], &a, Some(2), false).is_none());
        let first = order(&s, &rows[0], &a, Some(3), true).unwrap();
        apply_order(&mut s, first);
        let ids = |s: &AppState| {
            s.workspaces
                .iter()
                .map(|w| (w.id.clone(), w.sort_order))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&s),
            [
                ("b".into(), 0),
                ("z".into(), 0),
                ("c".into(), 1),
                ("a".into(), 2),
                ("k".into(), 3),
                ("h".into(), 4)
            ]
        );
        assert_eq!(s.settings[&order_key("r")], "manual");
        let rows = groups(&s);
        let next = order(&s, &rows[0], &a, Some(0), false).unwrap();
        apply_order(&mut s, next);
        assert_eq!(
            &ids(&s)[..4],
            [
                ("a".into(), 0),
                ("z".into(), 0),
                ("b".into(), 1),
                ("c".into(), 2)
            ]
        );
        apply_order(&mut s, SidebarOrder::Automatic("r".into()));
        assert!(!s.settings.contains_key(&order_key("r")));
    }
    #[test]
    fn project_drops_respect_filtered_slots_and_workspace_drag_needs_manual_sort() {
        let mut s = sample();
        s.sidebar
            .prefs
            .projects
            .extend(["r".into(), "third".into()]);
        let rows = groups(&s);
        let first = order(&s, &rows[1], &Target::Project("r".into()), None, true).unwrap();
        apply_order(&mut s, first);
        assert_eq!(
            s.repos
                .iter()
                .map(|r| (r.id.as_str(), r.sort_order))
                .collect::<Vec<_>>(),
            [("second", 0), ("third", 1), ("r", 2)]
        );
        s.sidebar.prefs.sort = SortBy::Recent;
        assert!(!enabled(&s, 0));
        s.sidebar.prefs.sort = SortBy::Manual;
        s.sidebar.prefs.group = GroupBy::None;
        assert!(!enabled(&s, 0));
    }
}
