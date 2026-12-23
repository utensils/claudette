//! Collapsible Changes groups and their independent index actions.
use claudette::model::diff::CommitEntry;
use egui::{Align2, Id, Rect, Sense, Ui, pos2, vec2};

use crate::i18n::{t as tr, tf};

use super::{
    Action, DiffSource, FileStatus, GitOp, Layer, RowAction, ThemeTokens, Weight, change_row,
    icons, mono, radius, sans, truncated,
};

fn toggle(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    initially_open: bool,
    fill: bool,
    t: &ThemeTokens,
) -> (bool, egui::Response) {
    let mut open = ui
        .data(|d| d.get_temp::<bool>(id))
        .unwrap_or(initially_open);
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        open = !open;
        ui.data_mut(|data| data.insert_temp(id, open));
    }
    if fill && response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
    }
    let glyph = if open {
        "chevron-down"
    } else {
        "chevron-right"
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 17., rect.center().y), vec2(14., 14.)),
        glyph,
        t.c.text_dim,
    );
    (open, response)
}

fn group_actions(layer: Option<Layer>) -> Vec<(GitOp, &'static str, &'static str)> {
    let tip = |key| tr("common", key);
    match layer {
        Some(Layer::Staged) => vec![(GitOp::Unstage, "remove", tip("rs_unstage_all"))],
        Some(Layer::Unstaged) => vec![
            (GitOp::Stage, "add", tip("rs_stage_all")),
            (
                GitOp::Discard { untracked: false },
                "undo",
                tip("rs_discard_all"),
            ),
        ],
        _ => Vec::new(),
    }
}

pub(super) struct Group<'a> {
    pub ws: &'a str,
    pub label: &'a str,
    pub layer: Option<Layer>,
    pub count: usize,
    pub busy: bool,
}

impl Group<'_> {
    pub fn header(&self, ui: &mut Ui, t: &ThemeTokens) -> (bool, Option<GitOp>) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.6), Sense::hover());
        let id = ui.scope_id().with(("git-group", self.ws, self.label));
        let mut right = rect.right() - 8.;
        let y = rect.center().y;
        let mut picked = None;
        let over = ui.rect_contains_pointer(rect);
        let actions = if crate::backend::remote::ids::is_remote(self.ws) {
            Vec::new()
        } else {
            group_actions(self.layer)
        };
        for &(op, glyph, tip) in actions.iter().rev() {
            let button = Rect::from_center_size(pos2(right - 9., y), vec2(18., 18.));
            let resp = ui.interact(
                button,
                id.with(glyph),
                if self.busy {
                    Sense::hover()
                } else {
                    Sense::click()
                },
            );
            let color = if self.busy {
                t.c.text_faint
            } else if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(button, radius(4.), t.c.hover_bg);
                if matches!(op, GitOp::Discard { .. }) {
                    t.c.diff_removed_text
                } else {
                    t.c.text_primary
                }
            } else if over {
                t.c.text_dim
            } else {
                t.c.text_faint
            };
            icons::paint(ui.painter(), button.shrink(2.), glyph, color);
            if resp.on_hover_text(tip).clicked() && !self.busy {
                picked = Some(op);
            }
            right -= 19.;
        }
        // 1px less after the last button, then the gap and its margin.
        right -= if actions.is_empty() { 0. } else { 7. };
        let hit = Rect::from_min_max(rect.min, pos2(right, rect.bottom()));
        let (open, _) = toggle(
            ui,
            hit,
            id,
            !matches!(self.layer, None | Some(Layer::Committed)),
            false,
            t,
        );
        let p = ui.painter();
        let count = p.layout_no_wrap(
            self.count.to_string(),
            sans(13., Weight::SemiBold),
            t.c.text_dim,
        );
        let badge = Rect::from_center_size(
            pos2(hit.right() - count.size().x / 2. - 5., y),
            vec2(count.size().x + 10., 16.),
        );
        p.rect_filled(badge, radius(8.), t.c.hover_bg);
        p.galley(badge.center() - count.size() / 2., count, t.c.text_dim);
        let ink = if over { t.c.text_muted } else { t.c.text_dim };
        let text = truncated(
            ui,
            self.label,
            sans(12., Weight::Medium),
            ink,
            badge.left() - rect.left() - 32.,
        );
        p.galley(pos2(rect.left() + 28., y - text.size().y / 2.), text, ink);
        (open, picked)
    }
}

pub(super) fn border(ui: &mut Ui, start: egui::Pos2, accent: egui::Color32) {
    let height = ui.cursor().top() - start.y;
    ui.painter()
        .rect_filled(Rect::from_min_size(start, vec2(2., height)), 0., accent);
    ui.add_space(2.);
}

fn age(date: &str) -> String {
    let Some(stamp) = crate::format::parse_timestamp(date) else {
        return String::new();
    };
    match (chrono::Utc::now() - stamp).num_days() {
        ..=0 => tr("common", "rs_today").into(),
        1 => tr("common", "rs_yesterday").into(),
        n @ 2..=6 => tf("common", "time_ago_days", &[("n", &n)]),
        n @ 7..=29 => tf("common", "time_ago_weeks", &[("n", &(n / 7))]),
        n @ 30..=364 => tf("common", "time_ago_months", &[("n", &(n / 30))]),
        n => tf("common", "time_ago_years", &[("n", &(n / 365))]),
    }
}

fn commit_row(ui: &mut Ui, t: &ThemeTokens, ws: &str, entry: &CommitEntry, active: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
    let (open, resp) = toggle(
        ui,
        rect,
        ui.scope_id().with(("commit-entry", ws, &entry.hash)),
        false,
        true,
        t,
    );
    let p = ui.painter();
    if active && open {
        p.rect_filled(
            rect.shrink2(vec2(25., 0.)),
            radius(t.radii.sm),
            t.c.selected_bg,
        );
    }
    let y = rect.center().y;
    let x = p
        .text(
            pos2(rect.left() + 28., y),
            Align2::LEFT_CENTER,
            &entry.short_hash,
            mono(13., Weight::Regular),
            t.c.diff_added_text,
        )
        .right()
        + 5.;
    let mut right = rect.right() - 8.;
    let date = age(&entry.date);
    let stamp = p.layout_no_wrap(date, sans(13., Weight::Regular), t.c.text_dim);
    if right - x - stamp.size().x > 68. {
        p.galley(
            pos2(right - stamp.size().x, y - stamp.size().y / 2.),
            stamp.clone(),
            t.c.text_dim,
        );
        right -= stamp.size().x + 5.;
    }
    let subject = truncated(
        ui,
        &entry.subject,
        sans(13., Weight::Regular),
        t.c.text_muted,
        right - x,
    );
    p.galley(pos2(x, y - subject.size().y / 2.), subject, t.c.text_muted);
    resp.on_hover_text(format!(
        "{}\n{} · {}\n{}",
        entry.subject,
        entry.author,
        crate::format::format_timestamp_short(&entry.date),
        entry.hash
    ));
    open
}

pub(super) fn history(
    ui: &mut Ui,
    t: &ThemeTokens,
    ws: &str,
    commits: &[CommitEntry],
    selected: &Option<(String, DiffSource)>,
    actions: &mut Vec<Action>,
) {
    if commits.is_empty() {
        return;
    }
    let start = ui.cursor().min;
    let group = Group {
        ws,
        label: tr("common", "rs_commits"),
        layer: None,
        count: commits.len(),
        busy: false,
    };
    if group.header(ui, t).0 {
        for entry in commits {
            let active =
                matches!(selected, Some((_,DiffSource::Commit {hash})) if *hash==entry.hash);
            if !commit_row(ui, t, ws, entry, active) {
                continue;
            }
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: 16,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    if entry.files.is_empty() {
                        let size = vec2(ui.available_width(), 28.1);
                        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                        let format = egui::TextFormat {
                            italics: true,
                            ..egui::TextFormat::simple(sans(13., Weight::Regular), t.c.text_dim)
                        };
                        let none = tr("common", "rs_no_file_changes");
                        let job = egui::text::LayoutJob::single_section(none.into(), format);
                        let g = ui.painter().layout_job(job);
                        let at = pos2(r.left() + 18., r.center().y - g.size().y / 2.);
                        ui.painter().galley(at, g, t.c.text_dim);
                    }
                    for f in &entry.files {
                        let is_sel = active && selected.as_ref().is_some_and(|(p, _)| *p == f.path);
                        let buttons: &[RowAction] = if f.status == FileStatus::Deleted {
                            &[]
                        } else {
                            &[RowAction::OpenFile]
                        };
                        let (resp, picked) = change_row(ui, t, f, buttons, is_sel, false);
                        if picked.is_some() {
                            actions.push(Action::OpenFile {
                                workspace_id: ws.into(),
                                path: f.path.clone(),
                            });
                        } else if resp.clicked() {
                            actions.push(Action::OpenCommit {
                                workspace_id: ws.into(),
                                file: f.clone(),
                                hash: entry.hash.clone(),
                            });
                        }
                    }
                });
        }
    }
    border(ui, start, t.c.diff_added_text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tracked_unstaged_files_offer_discard_all() {
        assert!(group_actions(Some(Layer::Untracked)).is_empty());
        assert!(group_actions(Some(Layer::Committed)).is_empty());
        assert_eq!(
            group_actions(Some(Layer::Staged)),
            &[(GitOp::Unstage, "remove", "Unstage all")]
        );
        assert_eq!(
            group_actions(Some(Layer::Unstaged))[1].0,
            GitOp::Discard { untracked: false }
        );
    }
}
