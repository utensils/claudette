//! Workspaces › Worktrees and storage: rescan, checkpoint retention, and one card per
//! repository (plus unknown-slug cards) with disk totals, the workspace /
//! orphan breakdown, and orphan deletion behind the confirm dialog.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use claudette::model::WorkspaceStatus;
use egui::{Color32, Id, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::storage_model::{
    Card, MAX_RETENTION, MIN_RETENTION, build_cards, format_bytes, parse_strict_integer,
    stored_retention,
};
use super::{Cmd, kit, send};
use crate::backend::settings::workspace::{OrphanedWorktree, RepoStorageStats, Update};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::views::Cx;
use crate::views::settings::registry::{default_of, is_key_modified};
use crate::views::settings::sections::agents::repo_icon;
use crate::views::settings::widgets::{self, Row, galley, row};

const RETENTION_KEY: &str = "checkpoint_retention_count";

#[derive(Debug, Default)]
pub struct StorageState {
    pub requested: bool,
    pub loading: bool,
    pub stats: Option<Vec<RepoStorageStats>>,
    pub orphans: Option<Vec<OrphanedWorktree>>,
    pub error: Option<String>,
    pub expanded: HashSet<String>,
    pub retention_draft: String,
    /// The stored value the draft was last synced from.
    pub retention_seen: Option<i64>,
    pub retention_error: Option<String>,
    pub retention_saving: bool,
    /// Paths in the confirm card; it stays up while they are deleted and,
    /// after a partial run, with the summary.
    pub confirm: Option<Vec<String>>,
    /// The batch being deleted.
    pub batch: Option<Vec<String>>,
    pub purging: HashSet<String>,
    pub progress: Option<(usize, usize)>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub cancelling: bool,
}

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

pub(crate) fn rescan(s: &mut AppState) {
    let g = &mut s.settings_ui.workspace.storage;
    g.loading = true;
    g.error = None;
    send(s, Cmd::ScanStorage);
}

/// The confirm dialog accepted: delete `paths` one at a time.
pub fn start_purge(s: &mut AppState, paths: Vec<String>) {
    let g = &mut s.settings_ui.workspace.storage;
    if g.progress.is_some() || paths.is_empty() {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    g.error = None;
    g.purging.extend(paths.iter().cloned());
    g.progress = Some((0, paths.len()));
    g.cancel = Some(cancel.clone());
    g.cancelling = false;
    g.batch = Some(paths.clone());
    send(s, Cmd::PurgeOrphans { paths, cancel });
}

/// `setConfirmPaths`: stage the delete in the card under the list.
fn confirm_purge(s: &mut AppState, paths: Vec<String>) {
    if !paths.is_empty() {
        s.settings_ui.workspace.storage.confirm = Some(paths);
    }
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let g = &mut s.settings_ui.workspace.storage;
    match u {
        Update::Storage(r) => {
            g.loading = false;
            match r {
                Ok((stats, orphans)) => {
                    g.stats = Some(stats);
                    g.orphans = Some(orphans);
                }
                Err(e) => g.error = Some(e),
            }
        }
        Update::StorageStats(stats) => g.stats = Some(stats),
        Update::RetentionSaved(r) => {
            g.retention_saving = false;
            match r {
                Ok(v) => {
                    g.retention_draft = v.clone();
                    g.retention_seen = parse_strict_integer(&v);
                    s.settings.insert(RETENTION_KEY.to_string(), v);
                }
                Err(e) => g.retention_error = Some(e),
            }
        }
        Update::OrphanPurged(path) => {
            if let Some(o) = g.orphans.as_mut() {
                o.retain(|o| o.path != path);
            }
        }
        Update::PurgeProgress { done, total } => g.progress = Some((done, total)),
        Update::PurgeDone {
            failures,
            skipped,
            total,
        } => {
            if let Some(batch) = &g.batch {
                for p in batch {
                    g.purging.remove(p);
                }
            }
            g.progress = None;
            g.cancel = None;
            g.cancelling = false;
            let mut parts = Vec::new();
            if !failures.is_empty() {
                let lines: Vec<String> =
                    failures.iter().map(|(p, e)| format!("{p}: {e}")).collect();
                parts.push(format!(
                    "{}/{total} delete(s) failed:\n{}",
                    failures.len(),
                    lines.join("\n")
                ));
            }
            if skipped > 0 {
                parts.push(format!("{skipped} skipped (cancelled)."));
            }
            g.batch = None;
            if parts.is_empty() {
                g.confirm = None;
            } else {
                g.error = Some(parts.join("\n\n"));
            }
        }
        _ => {}
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    if !s.settings_ui.workspace.storage.requested {
        remount(&mut s.settings_ui.workspace.storage);
        rescan(s);
    }
    let cards = {
        let g = &s.settings_ui.workspace.storage;
        build_cards(
            &s.repos,
            &s.workspaces,
            g.stats.as_deref().unwrap_or(&[]),
            g.orphans.as_deref().unwrap_or(&[]),
        )
    };
    let archived_total: usize = cards.iter().map(|c| c.archived_count).sum();
    let orphan_total = s
        .settings_ui
        .workspace
        .storage
        .orphans
        .as_ref()
        .map_or(0, Vec::len);

    // `.storageHeader`: title and description at the left, actions at the right.
    let top = ui.cursor().min;
    let width = ui.available_width();
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(top, egui::vec2(width, 34.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Min)),
    );
    header_actions(&mut actions, s, cx, archived_total, orphan_total);
    let taken = top.x + width - actions.min_rect().left();
    ui.scope(|ui| {
        ui.set_max_width((width - taken - 20.0).max(200.0));
        widgets::section_title(ui, t_, st("nav_storage_worktrees"));
        kit::hint(
            ui,
            &tf(
                "settings",
                "storage_section_description",
                &[("total", &archived_total)],
            ),
            13.0,
            t_.c.text_dim,
        );
    });
    ui.add_space(24.0);

    let g = &s.settings_ui.workspace.storage;
    if let Some(e) = &g.error
        && g.confirm.is_none()
    {
        kit::hint(ui, e, 12.0, t_.c.status_stopped);
        ui.add_space(8.0);
    }

    retention_row(ui, s, cx);

    let g = &s.settings_ui.workspace.storage;
    let dim = t_.c.text_dim;
    if g.loading && g.stats.is_none() {
        ui.add_space(4.0);
        kit::hint(ui, st("storage_loading"), 12.0, dim);
    }
    if !g.loading && cards.is_empty() {
        ui.add_space(4.0);
        kit::hint(ui, st("storage_no_repos"), 12.0, dim);
    }
    if !g.loading && !cards.is_empty() && archived_total == 0 && orphan_total == 0 {
        ui.add_space(12.0);
        kit::hint(ui, st("storage_no_cleanup_needed"), 12.0, dim);
        ui.add_space(12.0);
    }
    for card in &cards {
        repo_card(ui, s, t_, card);
    }
    super::orphan_confirm::show(ui, s, t_);
}

/// A returning visit starts clean, unless a delete is still running.
fn remount(g: &mut StorageState) {
    if g.progress.is_none() {
        *g = StorageState {
            retention_saving: g.retention_saving,
            ..Default::default()
        };
    }
    g.requested = true;
}

fn save_retention(s: &mut AppState, draft: &str) {
    let g = &mut s.settings_ui.workspace.storage;
    if g.retention_saving {
        return;
    }
    let Some(n) = parse_strict_integer(draft) else {
        g.retention_error = Some(st("checkpoint_retention_invalid").to_string());
        return;
    };
    let v = n.clamp(MIN_RETENTION, MAX_RETENTION).to_string();
    g.retention_error = None;
    g.retention_draft = v.clone();
    g.retention_saving = true;
    send(s, Cmd::SaveRetention(v));
}

fn header_actions(ui: &mut Ui, s: &mut AppState, cx: &Cx, archived: usize, orphans: usize) {
    let t_ = cx.t;
    let loading = s.settings_ui.workspace.storage.loading;
    let mut do_rescan = false;
    let mut delete_all = false;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let label = tf(
            "settings",
            "storage_cleanup_all_button",
            &[("count", &archived)],
        );
        if kit::icon_btn(ui, t_, &label, None, archived > 0, None).clicked() {
            crate::cleanup::open(s, None);
        }
        if orphans > 0 {
            let label = if orphans == 1 {
                st("storage_delete_all_orphans_button_singular").to_string()
            } else {
                tf(
                    "settings",
                    "storage_delete_all_orphans_button_plural",
                    &[("count", &orphans)],
                )
            };
            let r = kit::icon_btn(
                ui,
                t_,
                &label,
                Some("delete"),
                true,
                Some(t_.c.status_stopped),
            );
            delete_all = kit::tooltip(r, st("storage_delete_all_orphans_tooltip")).clicked();
        }
        let label = if loading {
            st("storage_rescanning")
        } else {
            st("storage_rescan")
        };
        let r = kit::icon_btn(ui, t_, label, Some("refresh"), !loading, None);
        do_rescan = kit::tooltip(r, st("storage_rescan_tooltip")).clicked();
    });
    if do_rescan {
        rescan(s);
    }
    if delete_all {
        let paths = s
            .settings_ui
            .workspace
            .storage
            .orphans
            .iter()
            .flatten()
            .map(|o| o.path.clone())
            .collect();
        confirm_purge(s, paths);
    }
}

fn retention_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let retention = stored_retention(s.settings.get(RETENTION_KEY).map(String::as_str));
    let id = Id::unique("checkpoint-retention");
    let g = &mut s.settings_ui.workspace.storage;
    if g.retention_seen != Some(retention) {
        g.retention_seen = Some(retention);
        g.retention_draft = retention.to_string();
    }
    let desc = tf(
        "settings",
        "checkpoint_retention_description",
        &[("count", &retention)],
    );
    let saving = g.retention_saving;
    let save_label = if saving {
        st("checkpoint_retention_saving")
    } else {
        t("common", "save")
    };
    let save_w = kit::icon_btn_width(ui, save_label, false);
    let mut save = None;
    let draft_ok = parse_strict_integer(&g.retention_draft).is_some();
    let can_save = !saving && g.retention_draft != retention.to_string() && draft_ok;
    let out = row(
        ui,
        t_,
        Row::new("checkpoint-retention", st("checkpoint_retention_title"))
            .desc(&desc)
            .modified(is_key_modified(RETENTION_KEY, Some(&retention.to_string())))
            .control(80.0 + 8.0 + save_w, 34.0),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (min, max) = (MIN_RETENTION, MAX_RETENTION);
            let focused = ui.memory(|m| m.has_focus(id));
            ui.add_enabled_ui(!saving, |ui| {
                widgets::number_input(ui, t_, id, &mut g.retention_draft, min, max);
            });
            // Enter gives the focus up in the same frame.
            let enter = focused && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if kit::icon_btn(ui, t_, save_label, None, can_save, None).clicked()
                || (enter && can_save)
            {
                save = Some(g.retention_draft.clone());
            }
        },
    );
    if out.reset {
        save = Some(default_of(RETENTION_KEY).to_string());
    }
    if let Some(draft) = save {
        save_retention(s, &draft);
    }
    if let Some(e) = &s.settings_ui.workspace.storage.retention_error {
        kit::hint(ui, e, 12.0, t_.c.status_stopped);
        ui.add_space(8.0);
    }
}

fn repo_card(ui: &mut Ui, s: &mut AppState, t_: &ThemeTokens, card: &Card) {
    let unknown = card.repo.is_none();
    let details = !card.workspaces.is_empty() || !card.orphans.is_empty();
    let expanded = s.settings_ui.workspace.storage.expanded.contains(&card.key);
    let mut toggle = false;
    let mut purge: Option<Vec<String>> = None;
    let red = t_.c.status_stopped;
    let frame = if unknown {
        egui::Frame::NONE
            .fill(red.gamma_multiply(0.06))
            .stroke(Stroke::new(1.0, red.gamma_multiply(0.35)))
            .corner_radius(crate::ui::primitives::radius(6.0))
            .inner_margin(egui::Margin::same(12))
    } else {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 12))
    };
    let resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // Chevron (or its spacer).
            let (r, cr) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::click());
            if details {
                let glyph = if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                };
                let ir = Rect::from_center_size(r.center(), vec2(14.0, 14.0));
                crate::ui::icons::paint(ui.painter(), ir, glyph, t_.c.text_dim);
                toggle = cr
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(st("storage_toggle_breakdown"))
                    .clicked();
            }
            let actions_w = card_actions_width(ui, card);
            let main_w = (ui.available_width() - actions_w - 8.0).max(120.0);
            ui.allocate_ui(vec2(main_w, 0.0), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if unknown {
                            let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            crate::ui::icons::paint(ui.painter(), r, "warning", red);
                        }
                        let icon = card.repo.as_ref().and_then(|(_, i)| i.as_deref());
                        if !unknown && let Some(icon) = icon.filter(|i| !i.is_empty()) {
                            let (r, _) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::hover());
                            let r = Rect::from_center_size(r.center(), vec2(14.0, 14.0));
                            repo_icon::paint(ui.painter(), r, icon, t_.c.text_primary);
                        }
                        let name = if unknown {
                            st("storage_unknown_repo_title")
                        } else {
                            card.display_name.as_str()
                        };
                        crate::ui::primitives::label(
                            ui,
                            crate::ui::primitives::text(
                                name,
                                crate::theme::fonts::Type::BodyStrong,
                                t_.c.text_primary,
                            ),
                        );
                        if unknown {
                            slug_badge(ui, t_, &card.display_name);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                        if unknown {
                            kit::hint(ui, st("storage_unknown_repo_hint"), 11.0, t_.c.text_muted);
                        } else {
                            meta_pills(ui, t_, card);
                        }
                    });
                });
            });
            // The total sits centred on the 34px buttons.
            let actions = vec2(ui.available_width(), 34.0);
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.allocate_ui_with_layout(actions, layout, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                total_badge(ui, t_, &format_bytes(card.total_bytes));
                if let Some((repo, _)) = &card.repo
                    && card.archived_count > 0
                    && kit::icon_btn(ui, t_, st("storage_cleanup_button"), None, true, None)
                        .clicked()
                {
                    crate::cleanup::open(s, Some(repo.clone()));
                }
                if !card.orphans.is_empty() {
                    let label = orphan_button_label(card.orphans.len());
                    let r = kit::icon_btn(ui, t_, &label, Some("delete"), true, Some(red));
                    if kit::tooltip(r, st("storage_delete_orphans_tooltip")).clicked() {
                        purge = Some(card.orphans.iter().map(|o| o.path.clone()).collect());
                    }
                }
            });
        });
        if expanded && details {
            ui.add_space(8.0);
            if let Some(p) = breakdown(ui, s, t_, card) {
                purge = Some(vec![p]);
            }
        }
    });
    if !unknown {
        let r = resp.response.rect;
        ui.painter().hline(
            r.x_range(),
            r.bottom() - 0.5,
            Stroke::new(1.0, t_.c.divider),
        );
    } else {
        ui.add_space(12.0);
    }
    if toggle {
        let e = &mut s.settings_ui.workspace.storage.expanded;
        if !e.remove(&card.key) {
            e.insert(card.key.clone());
        }
    }
    if let Some(paths) = purge {
        confirm_purge(s, paths);
    }
}

fn orphan_button_label(n: usize) -> String {
    if n == 1 {
        st("storage_delete_orphans_button_singular").to_string()
    } else {
        tf(
            "settings",
            "storage_delete_orphans_button_plural",
            &[("count", &n)],
        )
    }
}

fn card_actions_width(ui: &Ui, card: &Card) -> f32 {
    let mut w = galley(
        ui,
        &format_bytes(card.total_bytes),
        sans(11.0, Weight::Regular),
        Color32::WHITE,
    )
    .size()
    .x + 12.0;
    if card.repo.is_some() && card.archived_count > 0 {
        w += 8.0 + kit::icon_btn_width(ui, st("storage_cleanup_button"), false);
    }
    if !card.orphans.is_empty() {
        w += 8.0 + kit::icon_btn_width(ui, &orphan_button_label(card.orphans.len()), true);
    }
    w
}

fn total_badge(ui: &mut Ui, t_: &ThemeTokens, s: &str) {
    let g = galley(ui, s, sans(11.0, Weight::Regular), t_.c.text_dim);
    let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 12.0, 18.0), Sense::hover());
    ui.painter().rect_stroke(
        r,
        crate::ui::primitives::radius(3.0),
        Stroke::new(1.0, t_.c.divider),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(r.left() + 6.0, r.center().y - g.size().y / 2.0),
        g,
        t_.c.text_dim,
    );
}

fn slug_badge(ui: &mut Ui, t_: &ThemeTokens, s: &str) {
    let g = galley(ui, s, mono(10.0, Weight::Regular), t_.c.text_dim);
    let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 10.0, 16.0), Sense::hover());
    ui.painter()
        .rect_filled(r, crate::ui::primitives::radius(3.0), t_.c.selected_bg);
    ui.painter().galley(
        pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0),
        g,
        t_.c.text_dim,
    );
}

/// `CardMetaPills`.
fn meta_pills(ui: &mut Ui, t_: &ThemeTokens, card: &Card) {
    let dim = t_.c.text_dim;
    if card.active_bytes > 0 {
        let s = tf(
            "settings",
            "storage_summary_active",
            &[("size", &format_bytes(card.active_bytes))],
        );
        kit::pill(ui, t_, &s, 11.0, dim, Some(t_.c.divider), None);
    }
    if card.archived_count > 0 {
        let n = card.archived_count;
        let key = if n == 1 {
            "storage_archived_label_singular"
        } else {
            "storage_archived_label_plural"
        };
        let s = format!(
            "{} · {}",
            tf(
                "settings",
                "storage_summary_archived",
                &[("size", &format_bytes(card.archived_bytes))]
            ),
            tf("settings", key, &[("count", &n)])
        );
        kit::pill(ui, t_, &s, 11.0, dim, Some(t_.c.divider), None);
    }
    if !card.orphans.is_empty() {
        let n = card.orphans.len();
        let key = if n == 1 {
            "storage_orphaned_label_singular"
        } else {
            "storage_orphaned_label_plural"
        };
        let s = format!(
            "{} · {}",
            tf(
                "settings",
                "storage_summary_orphaned",
                &[("size", &format_bytes(card.orphaned_bytes))]
            ),
            tf("settings", key, &[("count", &n)])
        );
        let red = t_.c.status_stopped;
        kit::pill(ui, t_, &s, 11.0, red, Some(red.gamma_multiply(0.5)), None);
    }
}

/// The expanded breakdown; returns an orphan path whose trash was clicked.
fn breakdown(ui: &mut Ui, s: &AppState, t_: &ThemeTokens, card: &Card) -> Option<String> {
    let mut out = None;
    let purging = &s.settings_ui.workspace.storage.purging;
    egui::Frame::NONE
        .fill(t_.c.selected_bg)
        .corner_radius(crate::ui::primitives::radius(4.0))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .outer_margin(egui::Margin {
            left: 30,
            ..Default::default()
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let font = sans(12.0, Weight::Regular);
            for ws in &card.workspaces {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let size = ws
                        .size_bytes
                        .map(format_bytes)
                        .unwrap_or_else(|| st("storage_size_missing").to_string());
                    let status = if ws.status == WorkspaceStatus::Archived {
                        st("storage_status_archived")
                    } else {
                        st("storage_status_active")
                    };
                    let right = galley(ui, &size, font.clone(), t_.c.text_dim).size().x
                        + galley(
                            ui,
                            &status.to_uppercase(),
                            sans(10.0, Weight::Regular),
                            t_.c.text_muted,
                        )
                        .size()
                        .x
                        + 34.0;
                    let w = (ui.available_width() - right).max(40.0);
                    let g = crate::ui::primitives::truncated(
                        ui,
                        &ws.name,
                        font.clone(),
                        t_.c.text_primary,
                        w,
                    );
                    let (r, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
                    ui.painter().galley(
                        pos2(r.left(), r.center().y - g.size().y / 2.0),
                        g,
                        t_.c.text_primary,
                    );
                    kit::pill(
                        ui,
                        t_,
                        &status.to_uppercase(),
                        10.0,
                        t_.c.text_muted,
                        Some(t_.c.divider),
                        None,
                    );
                    crate::ui::primitives::label(
                        ui,
                        crate::ui::primitives::text_font(size, font.clone(), t_.c.text_dim),
                    );
                });
            }
            for o in &card.orphans {
                let busy = purging.contains(&o.path);
                let r = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let status = st("storage_status_orphaned").to_uppercase();
                    let size = format_bytes(o.size_bytes);
                    let right = galley(ui, &size, font.clone(), t_.c.text_dim).size().x
                        + galley(ui, &status, sans(10.0, Weight::Regular), t_.c.text_muted)
                            .size()
                            .x
                        + 34.0
                        + 32.0;
                    let w = (ui.available_width() - right).max(40.0);
                    let g = crate::ui::primitives::truncated(
                        ui,
                        &o.path,
                        mono(11.0, Weight::Regular),
                        t_.c.text_muted,
                        w,
                    );
                    let (r, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
                    ui.painter().galley(
                        pos2(r.left(), r.center().y - g.size().y / 2.0),
                        g,
                        t_.c.text_muted,
                    );
                    let red = t_.c.status_stopped;
                    kit::pill(
                        ui,
                        t_,
                        &status,
                        10.0,
                        red,
                        Some(red.gamma_multiply(0.5)),
                        None,
                    );
                    crate::ui::primitives::label(
                        ui,
                        crate::ui::primitives::text_font(size, font.clone(), t_.c.text_dim),
                    );
                    let (br, bresp) = ui.allocate_exact_size(
                        vec2(22.0, 22.0),
                        if busy { Sense::hover() } else { Sense::click() },
                    );
                    let c = if busy {
                        t_.c.text_faint
                    } else if bresp.hovered() {
                        red
                    } else {
                        t_.c.text_dim
                    };
                    crate::ui::icons::paint(
                        ui.painter(),
                        Rect::from_center_size(br.center(), vec2(14.0, 14.0)),
                        "delete",
                        c,
                    );
                    if bresp.on_hover_text(st("storage_orphaned_delete")).clicked() && !busy {
                        out = Some(o.path.clone());
                    }
                });
                r.response.on_hover_text(&o.path);
            }
        });
    out
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
