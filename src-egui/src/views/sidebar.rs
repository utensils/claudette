//! Left sidebar: the page rows, the "Workspaces" heading with the view
//! menu, collapsible repository groups,
//! workspace rows with the 1x AgentStatus glyph, and the footer.

mod commands;
mod help;
mod hidden;
mod list;
mod menu;
mod model;
mod nav;
mod prefs;
mod project;
mod remote;
mod reorder;
pub use model::Sidebar;
use model::Target;
pub use prefs::Preferences;
pub(crate) use prefs::save;
pub(crate) use reorder::apply_order;

use egui::{Align, Id, Layout, Rect, ScrollArea, Sense, Ui, Vec2, pos2, vec2};

use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, GlyphSize};
use crate::ui::chrome;
use crate::ui::panel_header::drag_region;
use crate::ui::primitives::{radius, truncated};
use crate::ui::scroll_now;
use crate::views::remote::RemoteAction;
use crate::views::workspace_meta;

use super::{Cx, caption, empty_state, text_input};

/// Below this height the header scrolls with the list, which would otherwise
/// be left no room (the smallest window at a large zoom).
const PINNED_HEADER_MIN_H: f32 = 440.;

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let full = ui.max_rect();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

    // macOS: the top 54px is the title bar row (traffic lights + pinned
    // toggle); the sidebar's own header starts below it.
    if cx.chrome.mac_overlay {
        let bar = Rect::from_min_size(full.min, vec2(full.width(), t.layout.workspace_header_h));
        drag_region(ui, bar, Id::unique("sidebar-titlebar-drag"));
        ui.add_space(t.layout.workspace_header_h);
    } else {
        ui.add_space(14.0);
    }

    // Pinned, unless the window is too short to spare the room.
    let pinned = full.height() >= PINNED_HEADER_MIN_H;
    if pinned {
        header(ui, s, cx, full);
    }

    // 6px 12px padding around 28px buttons.
    let footer_h = if split_footer(full.width()) { 72. } else { 40. };
    let available = (ui.available_height() - footer_h).max(0.);
    let notice = super::update_banner::prepare(ui, t, s, available);
    let list_h = available - notice.as_ref().map_or(0., |n| n.height());
    ui.allocate_ui(vec2(ui.available_width(), list_h), |ui| {
        let key = egui::Id::unique("sidebar-list-wheel");
        let area = ScrollArea::vertical()
            .id_salt("sidebar-list")
            .min_scrolled_height(1.)
            .auto_shrink([false, false]);
        let (area, ahead) = scroll_now::begin(ui, key, area);
        let out = area.show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            if !pinned {
                header(ui, s, cx, full);
            }
            repo_list(ui, s, cx);
            scroll_now::drawn(ui, ahead);
        });
        scroll_now::end(ui, key, &out);
    });
    if let Some(notice) = notice {
        notice.show(ui, t, s);
    }
    footer(ui, s, cx);
}

/// The page rows, the "Workspaces" heading with the view menu, and the
/// filter field while it is open.
fn header(ui: &mut Ui, s: &mut AppState, cx: &Cx, full: Rect) {
    let t = cx.t;
    // Header: padding 14 8 4 (top replaced by the title-bar row on macOS),
    // the page rows, then 12 below them the 28px heading row.
    // Use Frame margin instead of `ui.horizontal` (which vertically centers
    // a 0-height child in `interact_size.y`, adding ~13px of dead space).
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.set_width((full.width() - 16.).max(0.));
            nav::show(ui, s, t);
        });
    ui.add_space(12.);
    // An exact row: the filter count must not stretch it.
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), egui::Sense::hover());
    let row = egui::UiBuilder::new()
        .max_rect(bar)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(row, |ui| {
        ui.add_space(18.);
        caption(ui, t, tr("sidebar", "sidebar_title"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.add_space(12.);
            menu::show(ui, s, t, full);
        });
    });
    ui.add_space(4.0);

    if s.filter_open {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let w = ui.available_width() - 12.0;
            let mut filter = std::mem::take(&mut s.filter);
            let resp = text_input(
                ui,
                t,
                &mut filter,
                tr("sidebar", "filter_workspaces"),
                Id::unique("sidebar-filter"),
                w,
            );
            if (resp.has_focus() || resp.lost_focus())
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                filter.clear();
                s.filter_open = false;
            }
            s.filter = filter;
        });
        ui.add_space(8.0);
    }
}

fn repo_list(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    if !s.hydrated {
        empty_state(ui, t, tr("common", "loading"));
        return;
    }
    let groups = model::groups(s);
    if groups.is_empty() {
        hidden::empty(ui, s, t);
    } else {
        list::show(ui, s, cx, &groups);
    }
    remote::show(ui, s, cx);
}

fn open_project(s: &mut AppState, id: String) {
    s.view = crate::state::View::Dashboard;
    s.selected_workspace = None;
    if s.collapsed_repos.remove(&id) {
        prefs::save(s);
    }
    s.sidebar.reveal = Some(id.clone());
    s.sidebar.active_folded = false;
    s.sidebar.project = Some(id);
}

pub fn jump(s: &mut AppState, index: usize) {
    match model::jump(s, index) {
        Some(Target::Project(id)) => open_project(s, id),
        Some(Target::Workspace(id)) => {
            if let Some(ws) = s.workspace(&id) {
                let repo = ws.repository_id.clone();
                if s.collapsed_repos.remove(&repo) {
                    prefs::save(s);
                }
            }
            s.act(Action::SelectWorkspace(id));
        }
        None => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn workspace_row(
    ui: &mut Ui,
    cx: &Cx,
    archived: bool,
    lead: bool,
    name: &str,
    branch: &str,
    state: agent_status::AgentState,
    preparation: Option<String>,
    lines: commands::Lines,
    selected: bool,
    width: f32,
    reserve_right: f32,
    hover_width: f32,
    draggable: bool,
    glyph_hint: &str,
    jump_hint: Option<String>,
) -> (egui::Response, Rect) {
    let t = cx.t;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, lines.height),
        // Not a Tab stop: the row is not focusable.
        if draggable {
            Sense::CLICK | Sense::DRAG
        } else {
            Sense::CLICK
        },
    );
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if selected {
        ui.painter()
            .rect_filled(rect, radius(t.radii.md), t.c.selected_bg);
    } else if resp.hovered() || (hover_width > 0. && ui.rect_contains_pointer(rect)) {
        ui.painter()
            .rect_filled(rect, radius(t.radii.md), t.c.hover_bg);
    }
    let glyph = GlyphSize::X1;
    let gx = rect.left() + if lead { 32. } else { 24. };
    let grect = Rect::from_center_size(
        pos2(gx + commands::GLYPH_SLOT / 2., rect.center().y),
        Vec2::splat(glyph.side()),
    );
    let mut env_tooltip = None;
    if archived {
        crate::ui::icons::paint(
            ui.painter(),
            Rect::from_center_size(grect.center(), Vec2::splat(14.)),
            "archive",
            t.c.text_dim,
        );
    } else if let Some(hint) = preparation.filter(|_| {
        !matches!(
            state,
            agent_status::AgentState::Running
                | agent_status::AgentState::NeedsYou
                | agent_status::AgentState::Plan
                | agent_status::AgentState::Done
        )
    }) {
        crate::ui::icons::paint(
            ui.painter(),
            Rect::from_center_size(grect.center(), Vec2::splat(14.)),
            "timer",
            t.c.text_muted,
        );
        env_tooltip = Some(hint);
    } else {
        agent_status::paint(ui, grect, t, state, glyph, true);
    }
    // One tooltip at a time: the glyph's own, else the jump shortcut.
    if ui.rect_contains_pointer(grect) {
        resp.clone()
            .on_hover_text(env_tooltip.as_deref().unwrap_or(glyph_hint));
    } else if let Some(hint) = env_tooltip.or(jump_hint) {
        resp.clone().on_hover_text(hint);
    }
    let tx = gx + commands::GLYPH_SLOT + if lead { 6. } else { 10. };
    // Invisible .wsActions still take space. Keep the same text width
    // across hover, including when badges give way to the actions.
    let actions = if archived { 42. } else { 22. };
    let trailing = reserve_right.max(hover_width).max(actions) + if lead { 6. } else { 10. };
    let max_w = (rect.right() - 8.0 - trailing - tx).max(1.);
    let info = Rect::from_min_size(pos2(tx, rect.top()), vec2(max_w, lines.height));
    let sleeping = state == agent_status::AgentState::Sleeping && !selected;
    let (name_font, name_color) = if sleeping {
        (sans(Type::Body.size(), Weight::Regular), t.c.text_muted)
    } else {
        (
            sans(Type::BodyStrong.size(), Weight::Medium),
            t.c.text_primary,
        )
    };
    let name_g = truncated(ui, name, name_font, name_color, max_w);
    let branch_color = if sleeping {
        t.c.text_faint
    } else {
        t.c.text_dim
    };
    let top = rect.top() + lines.top;
    let p = ui.painter().with_clip_rect(info.intersect(ui.clip_rect()));
    p.galley(
        pos2(tx, top + (20. - name_g.size().y) / 2.),
        name_g,
        name_color,
    );
    if !branch.is_empty() {
        let branch_g = truncated(
            ui,
            branch,
            mono(Type::Meta.size(), Weight::Regular),
            branch_color,
            max_w,
        );
        p.galley(
            pos2(tx, top + 20. + (16. - branch_g.size().y) / 2.),
            branch_g,
            branch_color,
        );
    }
    (resp, info)
}

fn split_footer(width: f32) -> bool {
    // A full row including provider tracks needs 192px before gaps.
    // Keep both rows stable when the readings arrive asynchronously.
    width < 205.
}

/// Space beside each 16px icon: 8, tighter in a narrow single row.
fn footer_pad(width: f32) -> f32 {
    if split_footer(width) || width >= 230. {
        8.
    } else {
        6.
    }
}

fn footer_gap(width: f32) -> f32 {
    if !split_footer(width) && width < 252. {
        1.
    } else {
        4.
    }
}

fn footer_inset(width: f32, usage_extra: f32) -> f32 {
    let n = if split_footer(width) { 3. } else { 6. };
    let button = 16. + 2. * footer_pad(width);
    ((width - (n * button + usage_extra + (n - 1.) * footer_gap(width))) / 2.0).max(0.)
}

/// Keep the six hit targets apart down to the 150px resize limit.
fn footer(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let bars = usage_bars(s);
    let usage_title = usage_title(&bars);
    let usage_extra = if bars.is_empty() { 0.0 } else { 24.0 };
    let width = ui.available_width();
    let split = split_footer(width);
    let pad = footer_pad(width);
    ui.spacing_mut().button_padding.x = pad;
    let first = |ui: &mut Ui, s: &mut AppState| {
        if chrome::footer_button(ui, t, "add", tr("sidebar", "add_repository"), 0.0)
            .0
            .clicked()
        {
            s.act(Action::Repo(if ui.input(|i| i.modifiers.alt) {
                crate::repo_ops::RepoAction::OpenAdd
            } else {
                crate::repo_ops::RepoAction::ShowAdd
            }));
        }
        if chrome::footer_button(ui, t, "web", tr("sidebar", "add_remote"), 0.0)
            .0
            .clicked()
        {
            s.act(Action::Remote(RemoteAction::OpenRemote));
        }
        let share_title = if s.remote.host.running {
            tr("sidebar", "share_active_title")
        } else {
            tr("sidebar", "share_inactive_title")
        };
        let (share, rect) = chrome::footer_button(ui, t, "share", share_title, 0.0);
        // The active share button; hovering still wins with the primary colour.
        if s.remote.host.running && !share.hovered() {
            crate::ui::icons::paint(
                ui.painter(),
                Rect::from_min_size(
                    pos2(rect.left() + pad, rect.center().y - 8.),
                    Vec2::splat(16.),
                ),
                "share",
                t.c.status_running,
            );
        }
        if share.clicked() {
            s.act(Action::Remote(RemoteAction::OpenShare));
        }
    };
    ui.add_space(6.);
    if split {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = footer_gap(width);
            ui.add_space(footer_inset(width, 0.));
            first(ui, s);
        });
        ui.add_space(4.);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = footer_gap(width);
        ui.add_space(footer_inset(width, usage_extra));
        if !split {
            first(ui, s);
        }
        let (usage, rect) = chrome::footer_button(ui, t, "usage", &usage_title, usage_extra);
        paint_usage_bars(ui, t, rect, &bars);
        if usage.clicked() {
            s.act(Action::OpenUsage);
        }
        help::show(ui, s, cx);
        let settings =
            workspace_meta::title_with_keys(s, tr("sidebar", "settings"), "global.open-settings");
        if chrome::footer_button(ui, t, "settings", &settings, 0.0)
            .0
            .clicked()
        {
            s.act(Action::OpenSettings);
        }
    });
}

struct UsageBar {
    provider: &'static str,
    left: f32,
    window: String,
}

/// The usage button's tooltip: its label, then one line per provider.
fn usage_title(bars: &[UsageBar]) -> String {
    let mut title = tr("sidebar", "usage_button").to_owned();
    for b in bars {
        title.push('\n');
        title.push_str(&tf(
            "settings",
            "usage_left_tooltip_line",
            &[
                ("name", &b.provider),
                ("pct", &b.left),
                ("label", &b.window),
            ],
        ));
    }
    title
}

/// Percent-left readings for the usage button's bars:
/// one per provider, tightest limit first. Empty until usage is loaded.
fn usage_bars(s: &AppState) -> Vec<UsageBar> {
    use crate::backend::usage::{ProviderUsage, percent_left, tightest_bucket};
    s.usage
        .providers()
        .into_iter()
        .filter_map(|p| match s.usage.readings.get(&p) {
            Some(ProviderUsage::Ready { buckets, .. }) => {
                tightest_bucket(buckets).map(|b| UsageBar {
                    provider: p.name(),
                    left: percent_left(b) as f32,
                    window: b.label.clone(),
                })
            }
            _ => None,
        })
        .collect()
}

/// 18×3 tracks stacked 2px apart, 6px after
/// the glyph, filled by percent left (`--data-base`, then warning at ≤ 40%
/// and stopped at ≤ 15%).
fn paint_usage_bars(ui: &Ui, t: &crate::theme::ThemeTokens, rect: Rect, bars: &[UsageBar]) {
    if bars.is_empty() {
        return;
    }
    let p = ui.painter();
    let n = bars.len() as f32;
    let h = 3.0;
    let gap = 2.0;
    let top = rect.center().y - (n * h + (n - 1.0) * gap) / 2.0;
    for (i, pct) in bars.iter().map(|b| b.left).enumerate() {
        let track = Rect::from_min_size(
            pos2(
                rect.left() + ui.spacing().button_padding.x + 16. + 6.,
                top + i as f32 * (h + gap),
            ),
            vec2(18.0, h),
        );
        p.rect_filled(track, radius(1.0), t.c.data_track);
        let c = match crate::backend::usage::usage_band(pct as u32) {
            crate::backend::usage::UsageBand::Ok => t.c.data_base,
            crate::backend::usage::UsageBand::Warn => t.c.accent_warning,
            crate::backend::usage::UsageBand::Stop => t.c.status_stopped,
        };
        let w = track.width() * (pct / 100.0).clamp(0.0, 1.0);
        p.rect_filled(Rect::from_min_size(track.min, vec2(w, h)), radius(1.0), c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_tooltip_lists_each_provider() {
        assert_eq!(usage_title(&[]), "Usage");
        let bar = UsageBar {
            provider: "Claude",
            left: 62.,
            window: "Session".into(),
        };
        assert_eq!(usage_title(&[bar]), "Usage\nClaude: 62% left (Session)");
    }

    #[test]
    fn dashboard_nav_starts_directly_below_mac_titlebar_header() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let tokens = themes.get(crate::theme::DEFAULT_DARK);
        let cx = Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: true,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &themes,
            appearance: &Default::default(),
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let mut s = AppState::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(260., 600.))),
                ..Default::default()
            },
            |ui| show(ui, &mut s, &cx),
        );
        out.textures_delta.clear();
        // Selected Dashboard row pill starts right at `workspace_header_h` (54px),
        // with no stray vertical offset above it.
        let pill_top = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.fill == tokens.c.selected_bg => Some(r.rect.top()),
                _ => None,
            })
            .next()
            .expect("Dashboard selected pill");
        assert!(
            (pill_top - tokens.layout.workspace_header_h).abs() <= 0.5,
            "expected Dashboard row top at {}, got {pill_top}",
            tokens.layout.workspace_header_h
        );
    }
}
