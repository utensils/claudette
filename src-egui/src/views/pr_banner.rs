//! The PR status banner above the right-sidebar tabs.
//!
//! A `--workspace-header-h` row tinted by the PR's state: the `#N` pill
//! (opens the PR in the browser), then on the right the status text with a
//! checks count that toggles the checks panel. While it shows, the tab strip
//! below drops to `--tab-bar-h` so its bottom border stays level with the
//! centre column's session tab strip ([`header_geometry`]).

use egui::{Color32, Id, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::backend::PrSummary;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::icons;
use crate::ui::primitives::{lerp_color, radius, truncated};

/// `CiCheck["status"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Failure,
    Pending,
    Cancelled,
    Skipped,
    Success,
}

impl CheckStatus {
    /// Status priority: problems first, green last.
    fn priority(self) -> u8 {
        match self {
            Self::Failure => 0,
            Self::Pending => 1,
            Self::Cancelled => 2,
            Self::Skipped => 3,
            Self::Success => 4,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Success => tr("modals", "scm_check_passed"),
            Self::Failure => tr("modals", "scm_check_failing"),
            Self::Pending => tr("modals", "scm_check_running"),
            Self::Cancelled => tr("modals", "scm_check_cancelled"),
            Self::Skipped => tr("modals", "scm_check_skipped"),
        }
    }
}

/// One CI check row from the `scm_status_cache.ci_json` column.
#[derive(Debug, Clone, PartialEq)]
pub struct PrCheck {
    pub name: String,
    pub status: CheckStatus,
    pub url: Option<String>,
}

/// Parse `ci_json` (a serialized `Vec<claudette::scm::types::CiCheck>`).
/// Anything unreadable is no checks, as a missing column is.
pub fn parse_checks(json: &str) -> Vec<PrCheck> {
    use claudette::scm::types::{CiCheck, CiCheckStatus};
    let checks: Vec<CiCheck> = serde_json::from_str(json).unwrap_or_default();
    checks
        .into_iter()
        .map(|c| PrCheck {
            name: c.name,
            status: match c.status {
                CiCheckStatus::Pending => CheckStatus::Pending,
                CiCheckStatus::Success => CheckStatus::Success,
                CiCheckStatus::Failure => CheckStatus::Failure,
                CiCheckStatus::Cancelled => CheckStatus::Cancelled,
                CiCheckStatus::Skipped => CheckStatus::Skipped,
            },
            url: c.url,
        })
        .collect()
}

/// `sortCiChecks`: by status priority, then name (case-insensitive).
pub fn sort_checks(checks: &[PrCheck]) -> Vec<PrCheck> {
    let mut out = checks.to_vec();
    out.sort_by(|a, b| {
        a.status
            .priority()
            .cmp(&b.status.priority())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// `summarizeCiChecks`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChecksSummary {
    pub total: usize,
    pub failed: usize,
    pub pending: usize,
    pub cancelled: usize,
    pub skipped: usize,
    pub passed: usize,
}

impl ChecksSummary {
    pub fn of(checks: &[PrCheck]) -> Self {
        let n = |s: CheckStatus| checks.iter().filter(|c| c.status == s).count();
        Self {
            total: checks.len(),
            failed: n(CheckStatus::Failure),
            pending: n(CheckStatus::Pending),
            cancelled: n(CheckStatus::Cancelled),
            skipped: n(CheckStatus::Skipped),
            passed: n(CheckStatus::Success),
        }
    }

    pub fn title(&self) -> String {
        if self.failed > 0 {
            tf("modals", "scm_checks_failing", &[("count", &self.failed)])
        } else if self.pending > 0 {
            tf("modals", "scm_checks_running", &[("count", &self.pending)])
        } else if self.cancelled > 0 {
            tf(
                "modals",
                "scm_checks_cancelled",
                &[("count", &self.cancelled)],
            )
        } else if self.total > 0 {
            tf("modals", "scm_checks_passed", &[("count", &self.total)])
        } else {
            tr("modals", "scm_checks_title").to_string()
        }
    }

    /// `checkSummaryStatus`: skipped never colours the header icon.
    fn status(&self) -> CheckStatus {
        if self.failed > 0 {
            CheckStatus::Failure
        } else if self.pending > 0 {
            CheckStatus::Pending
        } else if self.cancelled > 0 {
            CheckStatus::Cancelled
        } else {
            CheckStatus::Success
        }
    }
}

/// What the PR banner reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerStatus {
    Ready,
    CiPending,
    CiFailed,
    Open,
    Draft,
    Merged,
    Closed,
}

/// `deriveScmCiState`: the provider's overall status wins; otherwise the
/// checks decide (skipped alone reads as success, cancelled as unknown).
fn ci_state(pr: &PrSummary) -> Option<&'static str> {
    match pr.ci_status.as_deref() {
        Some("pending") => return Some("pending"),
        Some("success") => return Some("success"),
        Some("failure") => return Some("failure"),
        _ => {}
    }
    let s = ChecksSummary::of(&pr.checks);
    if s.failed > 0 {
        Some("failure")
    } else if s.pending > 0 {
        Some("pending")
    } else if s.total > 0 && s.cancelled == 0 {
        Some("success")
    } else {
        None
    }
}

/// `deriveBannerStatus`. `None` when there is no PR to show (no number).
pub fn banner_status(pr: &PrSummary) -> Option<BannerStatus> {
    pr.number?;
    Some(match pr.state.as_deref() {
        Some("draft") => BannerStatus::Draft,
        Some("merged") => BannerStatus::Merged,
        Some("closed") => BannerStatus::Closed,
        // An open PR still flagged draft (older cache rows) reads as draft.
        _ if pr.draft => BannerStatus::Draft,
        _ => match ci_state(pr) {
            Some("success") => BannerStatus::Ready,
            Some("pending") => BannerStatus::CiPending,
            Some("failure") => BannerStatus::CiFailed,
            _ => BannerStatus::Open,
        },
    })
}

impl BannerStatus {
    fn text(self) -> &'static str {
        let key = match self {
            Self::Ready => "pr_banner_ready",
            Self::CiPending => "pr_banner_ci_pending",
            Self::CiFailed => "pr_banner_ci_failed",
            Self::Open => "pr_banner_open",
            Self::Draft => "pr_banner_draft",
            Self::Merged => "pr_banner_merged",
            Self::Closed => "pr_banner_closed",
        };
        tr("common", key)
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Draft => "pr-draft",
            Self::Merged => "merge",
            Self::Closed => "pr-closed",
            _ => "pull-request",
        }
    }

    /// `(banner bg, fg + border, checks panel bg, pill border)` from the
    /// `.banner*` / `.fg*` classes.
    fn colors(self, t: &ThemeTokens) -> (Color32, Color32, Color32, Color32) {
        let h = t.c.chat_header_bg;
        let mix = |c: Color32, pct: f32| lerp_color(h, c, pct);
        match self {
            Self::Ready | Self::Open => (
                mix(t.c.badge_done, 0.12),
                t.c.badge_done,
                mix(t.c.badge_done, 0.10),
                t.c.badge_done,
            ),
            Self::CiPending => (
                mix(t.c.badge_ask, 0.12),
                t.c.badge_ask,
                mix(t.c.badge_ask, 0.10),
                t.c.badge_ask,
            ),
            Self::CiFailed => (
                t.c.accent_error_bg,
                t.c.status_stopped,
                mix(t.c.accent_error, 0.16),
                t.c.status_stopped,
            ),
            Self::Merged => (
                mix(t.c.badge_plan, 0.14),
                t.c.badge_plan,
                mix(t.c.badge_plan, 0.10),
                t.c.badge_plan,
            ),
            Self::Draft | Self::Closed => (h, t.c.text_dim, h, t.c.divider),
        }
    }
}

/// Heights of the banner row and the tab strip under it. The banner pins
/// to `--workspace-header-h` and the strip drops to `--tab-bar-h`, so the
/// pair ends where the centre column's header + session tab strip ends;
/// with no banner the strip alone fills the header row.
pub fn header_geometry(header_h: f32, tab_bar_h: f32, banner: bool) -> (f32, f32) {
    if banner {
        (header_h, tab_bar_h)
    } else {
        (0.0, header_h)
    }
}

/// The PR the banner shows for `workspace_id`, if any.
pub fn banner_pr<'a>(s: &'a AppState, workspace_id: &str) -> Option<(&'a PrSummary, BannerStatus)> {
    let pr = s.pr.get(workspace_id)?;
    Some((pr, banner_status(pr)?))
}

fn checks_open_id(workspace_id: &str) -> Id {
    Id::unique(("pr-banner-checks-open", workspace_id))
}

/// Keep the native refresh and merge actions accessible as the panel
/// shrinks, without shortening the status to an ambiguous prefix.
struct BannerLayout {
    pill: Rect,
    external: bool,
    menu: bool,
    status: Rect,
}

impl BannerLayout {
    fn measure(rect: Rect, number: Vec2, status_w: f32, can_merge: bool) -> Self {
        let full = number.x + 18. + 2. * (14. + 4.); // inset, icon and external link
        let small = full - 18.;
        let actions = if can_merge { 44. } else { 22. };
        let w = rect.width();
        // Each action occupies 20px + a 2px gap. Try tighter insets and a
        // single menu, then stack within the same 54px header if necessary.
        let fits =
            |pill: f32, controls: f32, gap: f32| pill + 4. + controls + gap + status_w + 10. <= w;
        // Fold the actions into the menu before the pill loses its link glyph.
        let inline = fits(full, actions, 6.);
        let stacked = !inline && !fits(small, 22., 2.);
        let menu = if stacked {
            small + 4. + actions + 12. > w
        } else {
            !inline
        };
        let controls = if menu { 22. } else { actions };
        let external = if stacked {
            full + 4. + controls + 12. <= w
        } else {
            fits(full, controls, 6.)
        };
        let gap = if menu { 2. } else { 6. };
        let pill_w = (if external { full } else { small }).min((w - controls - 16.).max(1.));
        let first = pill_w + 4. + controls;
        let needed = if stacked {
            first.max(status_w)
        } else {
            first + gap + status_w
        };
        let pad = ((w - needed) * 0.5).clamp(5., 20.);
        let left = rect.left() + pad;
        let right = rect.right() - pad;
        let cy = if stacked {
            rect.top() + 14.
        } else {
            rect.center().y
        };
        let pill_h = number.y.max(14.) + 8.;
        let pill = Rect::from_min_size(pos2(left, cy - pill_h * 0.5), vec2(pill_w, pill_h));
        let status_y = if stacked { rect.bottom() - 13. } else { cy };
        let status_left = if stacked { left } else { left + first + gap };
        let status = Rect::from_min_max(
            pos2(status_left, status_y - 11.),
            pos2(right, status_y + 11.),
        );
        Self {
            pill,
            external,
            menu,
            status,
        }
    }
}

/// Draw the banner (when the workspace has a PR). Returns whether it drew.
pub fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, workspace_id: &str) -> bool {
    let Some((pr, status)) = banner_pr(s, workspace_id) else {
        return false;
    };
    let pr = pr.clone();
    let (h, _) = header_geometry(t.layout.workspace_header_h, t.layout.tab_bar_h, true);
    // Click sense for the context menu; allocated first so the pill and
    // buttons drawn over it win their clicks.
    let (rect, banner_resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let (bg, fg, panel_bg, pill_border) = status.colors(t);
    let p = ui.painter().clone();
    p.rect_filled(rect, 0.0, bg);
    p.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );

    let body = Type::Body.size();
    let number = pr.number.unwrap_or_default();
    let checks = sort_checks(&pr.checks);
    let summary = ChecksSummary::of(&checks);
    let num_g = p.layout_no_wrap(format!("#{number}"), sans(body, Weight::SemiBold), fg);
    let count_g = p.layout_no_wrap(summary.total.to_string(), sans(10., Weight::Bold), fg);
    let count_w = (count_g.size().x + 10.).max(16.);
    let status_w = p
        .layout_no_wrap(status.text().into(), sans(body, Weight::Medium), fg)
        .size()
        .x
        + if checks.is_empty() { 0. } else { 34. + count_w };

    let layout = BannerLayout::measure(
        rect,
        num_g.size(),
        status_w,
        crate::backend::scm::mergeable(&pr),
    );
    let pill = layout.pill;
    let cy = pill.center().y;
    let pill_resp = ui
        .interact(
            pill,
            ui.scope_id().with(("pr-pill", workspace_id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if pill_resp.hovered() {
        p.rect_filled(pill, radius(6.0), t.c.hover_bg);
    }
    p.rect_stroke(
        pill,
        radius(6.0),
        Stroke::new(1.0, pill_border),
        egui::StrokeKind::Inside,
    );
    let mut x = pill.left() + 9.0;
    icons::paint(
        &p,
        Rect::from_min_size(pos2(x, cy - 7.0), Vec2::splat(14.0)),
        status.icon(),
        fg,
    );
    x += 14.0 + 4.0;
    let number_w = pill.width() - 36. - if layout.external { 18. } else { 0. };
    let num_g = if num_g.size().x > number_w {
        truncated(
            ui,
            &format!("#{number}"),
            sans(body, Weight::SemiBold),
            fg,
            number_w,
        )
    } else {
        num_g
    };
    let num_w = num_g.size().x;
    p.galley(pos2(x, cy - num_g.size().y / 2.0), num_g, fg);
    if layout.external {
        x += num_w + 4.0;
        icons::paint(
            &p,
            Rect::from_min_size(pos2(x, cy - 7.0), Vec2::splat(14.0)),
            "open-external",
            fg.gamma_multiply(0.6),
        );
    }
    let tip = tf(
        "common",
        "pr_banner_open_in_browser",
        &[("number", &number)],
    );
    let tip = match pr.title.as_deref().filter(|t| !t.is_empty()) {
        Some(title) => format!("{title}\n{tip}"),
        None => tip,
    };
    if pill_resp.on_hover_text(tip).clicked()
        && let Some(url) = pr.url.clone().filter(|u| !u.is_empty())
    {
        s.act(Action::OpenUrl(url));
    }

    actions(ui, s, t, workspace_id, &pr, &banner_resp, &layout);

    // Right side: status text (+ count pill and chevron when there are checks).
    let cy = layout.status.center().y;
    let right = layout.status.right();
    let open_id = checks_open_id(workspace_id);
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false) && !checks.is_empty();
    let avail = layout.status.width().max(0.);
    if checks.is_empty() {
        // `.statusSolo`: right-aligned, ellipsized.
        let g = truncated(ui, status.text(), sans(body, Weight::Medium), fg, avail);
        p.galley(pos2(right - g.size().x, cy - g.size().y / 2.0), g, fg);
    } else {
        let text_g = truncated(
            ui,
            status.text(),
            sans(body, Weight::Medium),
            fg,
            (avail - 8.0 - count_w - 6.0 - 14.0 - 6.0).max(1.0),
        );
        let btn_w = 8.0 + text_g.size().x + 6.0 + count_w + 6.0 + 14.0;
        let btn = Rect::from_min_max(pos2(right - btn_w, cy - 11.0), pos2(right, cy + 11.0));
        let resp = ui
            .interact(
                btn,
                ui.scope_id().with(("pr-checks", workspace_id)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let text_c = if resp.hovered() { t.c.text_primary } else { fg };
        let mut x = btn.left() + 8.0;
        let tw = text_g.size().x;
        p.galley(pos2(x, cy - text_g.size().y / 2.0), text_g, text_c);
        x += tw + 6.0;
        let count = Rect::from_min_size(pos2(x, cy - 8.0), vec2(count_w, 16.0));
        p.rect_filled(count, radius(8.0), fg.gamma_multiply(0.16));
        p.galley(
            pos2(
                count.center().x - count_g.size().x / 2.0,
                cy - count_g.size().y / 2.0,
            ),
            count_g,
            fg,
        );
        x += count_w + 6.0;
        let chev = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let chev_c = if resp.hovered() {
            fg
        } else {
            fg.gamma_multiply(0.72)
        };
        icons::paint(
            &p,
            Rect::from_min_size(pos2(x, cy - 7.0), Vec2::splat(14.0)),
            chev,
            chev_c,
        );
        if resp.on_hover_text(summary.title()).clicked() {
            open = !open;
        }
        ui.data_mut(|d| d.insert_temp(open_id, open));
    }
    if open {
        checks_panel(ui, s, t, rect, panel_bg, &summary, &checks);
    }
    true
}

/// egui-only banner actions after the `#N` pill: Refresh and (for an open,
/// non-draft PR) Merge…, plus a context menu with both and Create PR for a
/// closed one. On compact rows a single menu also exposes these actions.
fn actions(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    workspace_id: &str,
    pr: &PrSummary,
    banner: &egui::Response,
    layout: &BannerLayout,
) {
    use crate::scm_state::ScmAction;
    let cy = layout.pill.center().y;
    let menu = layout.menu;
    let refreshing = s.scm.refreshing.contains(workspace_id);
    let merging = s.scm.merging.contains(workspace_id);
    let mergeable = crate::backend::scm::mergeable(pr);
    let mut x = layout.pill.right() + 4.;
    let mut button = |ui: &mut Ui, glyph: &str, tip: &str, busy: bool| {
        let r = Rect::from_min_size(pos2(x, cy - 10.0), Vec2::splat(20.0));
        x = r.right() + 2.0;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        crate::ui::primitives::icon_button_sized(&mut child, t, glyph, tip, busy, 12.0, 4.0)
    };
    let refresh_tip = match s.scm.errors.get(workspace_id) {
        Some(e) => format!("Refresh pull request status\nLast error: {e}"),
        None => "Refresh pull request status".to_string(),
    };
    if !menu && button(ui, "refresh", &refresh_tip, refreshing).clicked() && !refreshing {
        s.act(Action::Scm(ScmAction::Refresh(workspace_id.to_string())));
    }
    if !menu
        && mergeable
        && button(ui, "merge", "Merge pull request…", merging).clicked()
        && !merging
    {
        s.act(Action::Scm(ScmAction::AskMerge(workspace_id.to_string())));
    }
    let mut entries = |ui: &mut Ui| {
        if ui
            .add_enabled(!refreshing, egui::Button::new("Refresh"))
            .on_hover_text(&refresh_tip)
            .clicked()
        {
            s.act(Action::Scm(ScmAction::Refresh(workspace_id.to_string())));
            ui.close();
        }
        if mergeable
            && ui
                .add_enabled(!merging, egui::Button::new("Merge pull request…"))
                .clicked()
        {
            s.act(Action::Scm(ScmAction::AskMerge(workspace_id.to_string())));
            ui.close();
        }
        if pr.state.as_deref() == Some("closed") && ui.button("Create pull request…").clicked() {
            s.act(Action::Scm(ScmAction::OpenCreate(workspace_id.to_string())));
            ui.close();
        }
        if let Some(url) = pr.url.clone().filter(|u| !u.is_empty())
            && ui.button(tr("common", "repo_open_in_browser")).clicked()
        {
            s.act(Action::OpenUrl(url));
            ui.close();
        }
    };
    crate::ui::menu::context(banner, t, &mut entries);
    if menu {
        let more = button(ui, "more", "Pull request actions", refreshing || merging);
        crate::ui::menu::show(egui::Popup::menu(&more), t, entries);
    }
}

/// `.checksPanel`: drops over the tabs under the banner, full width.
fn checks_panel(
    ui: &Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    banner: Rect,
    bg: Color32,
    summary: &ChecksSummary,
    checks: &[PrCheck],
) {
    let body = Type::Body.size();
    let pad = if banner.width() < 250. { 8 } else { 20 };
    let available = (ui.ctx().content_rect().bottom() - banner.bottom() - 64.).max(48.);
    egui::Area::new(ui.scope_id().with("pr-checks-panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(banner.left(), banner.bottom()))
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(bg)
                .shadow(t.shadow_md.to_egui())
                .inner_margin(egui::Margin {
                    left: pad,
                    right: pad,
                    top: 10,
                    bottom: 12,
                })
                .show(ui, |ui| {
                    let w = banner.width() - 2. * f32::from(pad);
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                    // `.checksHeader`: 18px icon column, then the title (600).
                    let (row, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
                    paint_check_icon(ui, t, row, summary.status());
                    let g = truncated(
                        ui,
                        &summary.title(),
                        sans(body, Weight::SemiBold),
                        t.c.text_primary,
                        w - 26.0,
                    );
                    ui.painter().galley(
                        pos2(row.left() + 26.0, row.center().y - g.size().y / 2.0),
                        g,
                        t.c.text_primary,
                    );
                    ui.add_space(5.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pr-checks-list")
                        .max_height(available)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for c in checks {
                                check_row(ui, s, t, w, c);
                            }
                        });
                });
            let r = ui.min_rect();
            ui.painter()
                .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t.c.divider));
        });
}

/// `.checkRow`: icon, name, status label (11px dim), external glyph on hover.
fn check_row(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, w: f32, c: &PrCheck) {
    let sense = if c.url.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (row, resp) = ui.allocate_exact_size(vec2(w, 27.0), sense);
    let hovered = c.url.is_some() && resp.hovered();
    let fg = if hovered {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    paint_check_icon(ui, t, row, c.status);
    let p = ui.painter();
    let status_g = p.layout_no_wrap(
        c.status.label().to_string(),
        sans(Type::Micro.size(), Weight::Regular),
        t.c.text_dim,
    );
    let ext_x = row.right() - 14.0;
    let status_x = ext_x - 8.0 - status_g.size().x;
    let name_g = truncated(
        ui,
        &c.name,
        sans(Type::Body.size(), Weight::Regular),
        fg,
        (status_x - 8.0 - (row.left() + 26.0)).max(1.0),
    );
    p.galley(
        pos2(row.left() + 26.0, row.center().y - name_g.size().y / 2.0),
        name_g,
        fg,
    );
    p.galley(
        pos2(status_x, row.center().y - status_g.size().y / 2.0),
        status_g,
        t.c.text_dim,
    );
    if hovered {
        icons::paint(
            p,
            Rect::from_min_size(pos2(ext_x, row.center().y - 7.0), Vec2::splat(14.0)),
            "open-external",
            t.c.text_dim.gamma_multiply(0.75),
        );
    }
    let Some(url) = c.url.clone() else { return };
    let tip = tf("common", "pr_banner_check_details", &[("name", &c.name)]);
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
        .clicked()
    {
        s.act(Action::OpenUrl(url));
    }
}

/// `CheckStatusIcon`: 12px glyphs; only a pass or a failure carries colour.
fn paint_check_icon(ui: &Ui, t: &ThemeTokens, row: Rect, status: CheckStatus) {
    let (glyph, color) = match status {
        CheckStatus::Success => ("check", t.c.badge_done),
        CheckStatus::Failure => ("close", t.c.status_stopped),
        CheckStatus::Cancelled => ("remove", t.c.text_dim),
        CheckStatus::Pending => ("ci-running", t.c.text_dim),
        CheckStatus::Skipped => ("ci-skipped", t.c.text_dim),
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(row.left() + 9.0, row.center().y), Vec2::splat(12.0)),
        glyph,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(state: &str) -> PrSummary {
        PrSummary {
            number: Some(42),
            state: Some(state.into()),
            title: Some("Fix it".into()),
            url: Some("https://example.com/pr/42".into()),
            ..PrSummary::default()
        }
    }

    fn check(name: &str, status: CheckStatus) -> PrCheck {
        PrCheck {
            name: name.into(),
            status,
            url: None,
        }
    }

    #[test]
    fn pr_banner_tab_height_alignment() {
        let (header, tab) = (54.0, 39.0);
        // No banner: the strip fills the header row, level with the centre
        // column's 54px header.
        assert_eq!(header_geometry(header, tab, false), (0.0, header));
        // Banner: banner + strip ends where header + session tab strip ends.
        let (banner_h, strip_h) = header_geometry(header, tab, true);
        assert_eq!(banner_h, header);
        assert_eq!(strip_h, tab);
        assert_eq!(banner_h + strip_h, header + tab);
    }

    #[test]
    fn banner_status_follows_state_then_ci() {
        assert_eq!(banner_status(&pr("draft")), Some(BannerStatus::Draft));
        assert_eq!(banner_status(&pr("merged")), Some(BannerStatus::Merged));
        assert_eq!(banner_status(&pr("closed")), Some(BannerStatus::Closed));
        assert_eq!(banner_status(&pr("open")), Some(BannerStatus::Open));
        let mut p = pr("open");
        p.ci_status = Some("success".into());
        assert_eq!(banner_status(&p), Some(BannerStatus::Ready));
        p.ci_status = Some("failure".into());
        assert_eq!(banner_status(&p), Some(BannerStatus::CiFailed));
        // Without an overall status the checks decide.
        p.ci_status = None;
        p.checks = vec![
            check("a", CheckStatus::Success),
            check("b", CheckStatus::Pending),
        ];
        assert_eq!(banner_status(&p), Some(BannerStatus::CiPending));
        p.checks = vec![check("a", CheckStatus::Skipped)];
        assert_eq!(banner_status(&p), Some(BannerStatus::Ready));
        p.checks = vec![check("a", CheckStatus::Cancelled)];
        assert_eq!(banner_status(&p), Some(BannerStatus::Open));
        // Open but flagged draft.
        let mut d = pr("open");
        d.draft = true;
        assert_eq!(banner_status(&d), Some(BannerStatus::Draft));
        // No number: nothing to show.
        let mut none = pr("open");
        none.number = None;
        assert_eq!(banner_status(&none), None);
    }

    #[test]
    fn checks_sort_and_summarize_like_scm_checks() {
        let checks = vec![
            check("zeta", CheckStatus::Success),
            check("Alpha", CheckStatus::Success),
            check("build", CheckStatus::Failure),
            check("lint", CheckStatus::Pending),
            check("docs", CheckStatus::Skipped),
        ];
        let names: Vec<_> = sort_checks(&checks).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["build", "lint", "docs", "Alpha", "zeta"]);
        let s = ChecksSummary::of(&checks);
        assert_eq!(
            (s.total, s.failed, s.pending, s.skipped, s.passed),
            (5, 1, 1, 1, 2)
        );
        assert_eq!(s.title(), "1 check failing");
        assert_eq!(ChecksSummary::of(&[]).title(), "Checks");
    }

    #[test]
    fn parses_cached_ci_json() {
        let json = r#"[{"name":"ci/build","status":"success","url":"https://x","started_at":null},
                       {"name":"ci/skip","status":"skipped","url":null,"started_at":null}]"#;
        let checks = parse_checks(json);
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0].status, CheckStatus::Success);
        assert_eq!(checks[0].url.as_deref(), Some("https://x"));
        assert_eq!(checks[1].status, CheckStatus::Skipped);
        assert!(parse_checks("not json").is_empty());
    }

    #[test]
    fn narrow_pr_banner_shows_the_state_number_and_count_without_overlap() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut s = AppState::default();
        let mut item = pr("open");
        item.number = Some(287);
        item.checks = vec![
            check("Test", CheckStatus::Pending),
            check("Fmt", CheckStatus::Success),
            check("Skip", CheckStatus::Skipped),
        ];
        s.pr.insert("ws".into(), item);
        for width in [150., 223., 250., 320.] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 470.))),
                    ..Default::default()
                },
                |ui| {
                    assert!(show(ui, &mut s, &t, "ws"));
                },
            );
            out.textures_delta.clear();
            let mut seen = Vec::new();
            for label in ["#287", BannerStatus::CiPending.text(), "3"] {
                let r = out
                    .shapes
                    .iter()
                    .find_map(|s| {
                        let egui::Shape::Text(q) = &s.shape else {
                            return None;
                        };
                        (q.galley.job.text == label && !q.galley.elided)
                            .then(|| q.galley.rect.translate(q.pos.to_vec2()))
                    })
                    .unwrap_or_else(|| panic!("missing {label} at {width}"));
                assert!(
                    r.left() >= 0.
                        && r.right() <= width
                        && r.top() >= 0.
                        && r.bottom() <= t.layout.workspace_header_h
                );
                assert!(
                    seen.iter().all(|prev: &Rect| !prev.intersects(r)),
                    "overlapping {label} at {width}"
                );
                seen.push(r);
            }
        }
    }
}
