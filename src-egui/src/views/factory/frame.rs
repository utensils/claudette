//! Wraps the workspace view. An ordinary
//! workspace shows the chat untouched; a factory lead gets the
//! factory header (name, state, controls, stats, notes, tab strip) and the
//! chosen tab in the chat's place; a worker gets the breadcrumb
//! (`factory › task`) above its chat, plus a worker switcher.

use egui::{Align, Frame, Id, Layout, Margin, Rect, Sense, Stroke, Ui, pos2, vec2};

use claudette::model::{DeliveryMode, FactoryStatus, MembershipRole};

use crate::backend::factory::{FactoryCmd, Member};
use crate::factory_state::{FactoryAction, FactoryTab, REFRESH};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::modal::Confirm;
use crate::ui::panel_header::drag_region;
use crate::ui::primitives::{Button, label, paint_focus_ring, radius, text, text_font, truncated};
use crate::views::Cx;

use super::{Tone, act, model, para, pill, status_tone};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    super::model::set_backend_labels(
        s.agents
            .backends
            .iter()
            .map(|b| (b.id.as_str(), b.label.as_str())),
    );
    let member = s
        .selected_workspace
        .as_deref()
        .and_then(|w| s.factory.member(w))
        .cloned();
    let Some(m) = member else {
        crate::views::chat::show(ui, s, cx);
        return;
    };
    keep_fresh(ui, s, &m);
    match m.role {
        MembershipRole::Lead => {
            // The panel's rect before anything is laid out: a child that
            // overflows grows `max_rect`, and the tab body and drawer must
            // stay inside the visible panel regardless.
            let panel = ui.max_rect();
            header(ui, s, cx, &m);
            let tab = s.factory.tab(&m.factory_id);
            if tab != FactoryTab::Recipe {
                ui.data_mut(|d| d.insert_temp(behind_id(&m.factory_id), tab));
            }
            let body = Rect::from_min_max(
                egui::pos2(panel.left(), ui.cursor().min.y),
                panel.right_bottom(),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| match tab {
                FactoryTab::Chat => crate::views::chat::show(ui, s, cx),
                FactoryTab::Overview => super::overview::show(ui, s, cx, &m.factory_id),
                FactoryTab::Board => super::board::show(ui, s, cx, &m.factory_id),
                FactoryTab::Tracks => super::tracks::show(ui, s, cx, &m.factory_id),
                FactoryTab::ReviewLoop => super::review_loop::show(ui, s, cx, &m.factory_id),
                FactoryTab::Proposals => super::proposals::show(ui, s, cx, &m.factory_id),
                FactoryTab::Recipe => {
                    // The recipe is a modal over the tab it was opened from.
                    let behind = tab_behind(ui.ctx(), &m.factory_id);
                    match behind {
                        FactoryTab::Board => super::board::show(ui, s, cx, &m.factory_id),
                        FactoryTab::Tracks => super::tracks::show(ui, s, cx, &m.factory_id),
                        FactoryTab::Report => super::report::show(ui, s, cx, &m.factory_id),
                        _ => super::overview::show(ui, s, cx, &m.factory_id),
                    }
                    super::recipe_view::show(ui, s, cx, &m.factory_id);
                }
                FactoryTab::Report => super::report::show(ui, s, cx, &m.factory_id),
            });
            if tab != FactoryTab::Chat
                && s.factory
                    .drawer
                    .as_ref()
                    .is_some_and(|d| d.factory_id == m.factory_id)
            {
                super::drawer::show(ui, s, cx, body);
            }
        }
        MembershipRole::Worker => {
            breadcrumb(ui, s, cx, &m);
            crate::views::chat::show(ui, s, cx);
        }
    }
}

fn behind_id(factory_id: &str) -> Id {
    Id::unique(("factory-tab-behind", factory_id))
}

/// The tab the recipe modal was opened over.
pub(super) fn tab_behind(ctx: &egui::Context, factory_id: &str) -> FactoryTab {
    ctx.data(|d| d.get_temp(behind_id(factory_id)))
        .unwrap_or(FactoryTab::Overview)
}

/// Re-read a visible factory every [`REFRESH`] while it can still change.
fn keep_fresh(ui: &Ui, s: &mut AppState, m: &Member) {
    let live = !matches!(m.status, FactoryStatus::Archived | FactoryStatus::Completed)
        || s.factory.snapshot(&m.factory_id).is_none();
    if !live {
        return;
    }
    if let Some(c) = s.factory.want_snapshot(&m.factory_id, REFRESH) {
        s.send(c);
    }
    ui.ctx().request_repaint_after(REFRESH);
}

/// The factory header.
fn header(ui: &mut Ui, s: &mut AppState, cx: &Cx, m: &Member) {
    let t = cx.t;
    let id = Id::unique(("factory-header-h", &m.factory_id));
    let last_h: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(120.0);
    let top = ui.cursor().min;
    let full_w = ui.available_width();
    drag_region(
        ui,
        Rect::from_min_size(top, vec2(full_w, last_h)),
        Id::unique(("factory-header-drag", &m.factory_id)),
    );
    let snap = s.factory.snapshot(&m.factory_id).cloned();
    let left_pad = cx.chrome.left_padding(t);
    let resp = Frame::NONE
        .fill(t.c.chat_header_bg)
        .inner_margin(Margin {
            left: 0,
            right: 20,
            top: 12,
            bottom: 0,
        })
        .show(ui, |ui| {
            indented(ui, left_pad, full_w - left_pad - 20.0, |ui| {
                if folded(ui.ctx(), s, &m.factory_id) {
                    // The lead has a workspace header and a tab row of its
                    // own. Keep the Send button reachable at large text sizes.
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.;
                        let controls = Button::new(crate::i18n::t("factory", "title"))
                            .small()
                            .icon("chevron-down")
                            .show(ui, t)
                            .on_hover_text(format!(
                                "{} · Factory controls and usage",
                                m.factory_name
                            ));
                        let width = (ui.ctx().content_rect().width() - 52.).clamp(260., 580.);
                        egui::Popup::menu(&controls)
                            .width(width)
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                            .show(|ui| {
                                ui.set_width(width);
                                egui::ScrollArea::vertical()
                                    .max_height(ui.ctx().content_rect().height() * 0.65)
                                    .show(ui, |ui| {
                                        details(ui, s, t, m, snap.as_deref());
                                    });
                            });
                        let width = (ui.available_width() - 6.).max(1.);
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            tab_strip(ui, s, t, &m.factory_id);
                        });
                    });
                    return;
                }
                details(ui, s, t, m, snap.as_deref());
                tab_strip(ui, s, t, &m.factory_id);
            });
        });
    let r = resp.response.rect;
    ui.painter()
        .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t.c.divider));
    ui.data_mut(|d| d.insert_temp(id, r.height()));
}

/// On a short window the lead's chat keeps only the tab strip of the header;
/// the rest is behind a menu.
fn folded(ctx: &egui::Context, s: &AppState, factory_id: &str) -> bool {
    ctx.content_rect().height() < 520. && s.factory.tab(factory_id) == FactoryTab::Chat
}

/// Whether the factory header above `workspace_id`'s chat already carries the
/// right sidebar's toggle, so the chat's own header must not repeat it.
pub(in crate::views) fn has_right_toggle(
    ctx: &egui::Context,
    s: &AppState,
    workspace_id: &str,
) -> bool {
    s.factory
        .member(workspace_id)
        .is_some_and(|m| m.role == MembershipRole::Lead && !folded(ctx, s, &m.factory_id))
}

fn details(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    m: &Member,
    snap: Option<&crate::backend::factory::Snapshot>,
) {
    top_row(ui, s, t, m, snap);
    ui.add_space(8.0);
    if let Some(snap) = snap {
        stats_row(ui, t, snap);
        notes(ui, t, snap);
    }
    super::refused(ui, t, s, &m.factory_id);
    ui.add_space(8.0);
}

fn top_row(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    m: &Member,
    snap: Option<&crate::backend::factory::Snapshot>,
) {
    let status = snap.map(|x| x.factory.status).unwrap_or(m.status);
    let never_started = snap.is_some_and(|x| x.status.never_started);
    let integration = snap
        .map(|x| &x.factory)
        .filter(|f| f.delivery_mode == DeliveryMode::IntegrationBranch);
    let width = ui.available_width();
    let editing = s.factory.link_pr.contains_key(&m.factory_id);
    let toggle =
        has_right_toggle(ui.ctx(), s, &m.lead_workspace_id) && !s.is_archived(&m.lead_workspace_id);
    // The toggle and the gap before it.
    let extra = if toggle { 34. } else { 0. };
    let split = integration.is_some() && (width < 710. + extra || editing);
    let stack = width < 325. + extra;
    let name_limit = (width
        - 95.
        - extra
        - if stack { 0. } else { 180. }
        - if integration.is_some() && !split {
            350.
        } else {
            0.
        })
    .clamp(36., 360.);
    let title = |ui: &mut Ui| {
        let name = truncated(
            ui,
            &m.factory_name,
            mono(14.0, Weight::SemiBold),
            t.c.text_primary,
            name_limit,
        );
        let (r, resp) = ui.allocate_exact_size(name.size(), Sense::hover());
        ui.painter().galley(r.min, name, t.c.text_primary);
        resp.on_hover_text(&m.factory_name);
        pill(ui, t, model::status_label(status), status_tone(status));
    };
    if stack {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            title(ui);
        });
    }
    ui.horizontal(|ui| {
        ui.set_min_height(36.);
        ui.spacing_mut().item_spacing.x = 8.;
        if !stack {
            title(ui);
        }
        if let Some(f) = integration
            && !split
        {
            integration_row(ui, s, t, f);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if toggle {
                crate::views::workspace_meta::right_sidebar_toggle(ui, s, t);
            }
            end_menu(ui, s, t, m, status);
            if header_btn(ui, t, crate::i18n::t("factory", "create.recipe")) {
                act(
                    s,
                    FactoryAction::SetTab {
                        factory_id: m.factory_id.clone(),
                        tab: FactoryTab::Recipe,
                    },
                );
            }
            let fid = m.factory_id.clone();
            let cmd = match status {
                FactoryStatus::Active => {
                    header_btn(ui, t, crate::i18n::t("factory", "header.pause"))
                        .then_some(FactoryCmd::Pause { factory_id: fid })
                }
                FactoryStatus::Paused if never_started => {
                    Button::new(crate::i18n::t("factoryStart", "header.start"))
                        .small()
                        .icon("play")
                        .show(ui, t)
                        .on_hover_text("Starting sends the lead its first brief.")
                        .clicked()
                        .then_some(FactoryCmd::Resume { factory_id: fid })
                }
                FactoryStatus::Paused => {
                    header_btn(ui, t, crate::i18n::t("factory", "header.resume"))
                        .then_some(FactoryCmd::Resume { factory_id: fid })
                }
                _ => None,
            };
            if let Some(cmd) = cmd {
                act(s, FactoryAction::Run(cmd));
            }
        });
    });
    if let Some(f) = integration
        && split
    {
        ui.add_space(4.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            integration_row(ui, s, t, f);
        });
    }
}

fn integration_row(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, f: &claudette::model::Factory) {
    if !s.factory.link_pr.contains_key(&f.id) {
        if let Some(b) = &f.integration_branch {
            let room = if f.pr_url.is_some() || f.pr_number.is_some() {
                184.
            } else {
                102.
            };
            let width = (ui.available_width() - room).clamp(34., 150.);
            super::bounded_pill(ui, t, b, Tone::Muted, width).on_hover_text(crate::i18n::tf(
                "factory",
                "header.integration_branch_title",
                &[("branch", &(b))],
            ));
        }
        match (&f.pr_url, f.pr_number) {
            (Some(url), n) => {
                let label = n.map_or(
                    crate::i18n::t("factory", "header.open_pr").to_string(),
                    pr_label,
                );
                if Button::new(&label).small().show(ui, t).clicked() {
                    s.act(Action::OpenUrl(url.clone()));
                }
            }
            (None, Some(n)) => {
                pill(ui, t, &pr_label(n), Tone::Muted);
            }
            _ => {}
        }
    }
    if f.status != FactoryStatus::Archived {
        super::live_controls::link_pr(ui, s, t, f);
    }
}

pub(super) fn pr_label(n: impl std::fmt::Display) -> String {
    crate::i18n::tf("factory", "card.pr", &[("number", &n)])
}

/// A bordered 36px button.
pub(super) fn header_btn(ui: &mut Ui, t: &ThemeTokens, s: &str) -> bool {
    let g = ui.painter().layout_no_wrap(
        s.to_string(),
        sans(Type::Caption.size(), Weight::Regular),
        t.c.text_primary,
    );
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 34., 36.), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, s));
    let fill = if resp.hovered() {
        t.c.hover_bg
    } else {
        t.c.selected_bg
    };
    ui.painter().rect(
        r,
        radius(t.radii.md),
        fill,
        Stroke::new(1.0, t.c.divider),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(r.center() - g.size() / 2., g, t.c.text_primary);
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), r, t.radii.md, t);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The ⋯ menu: Mark complete / Archive, each behind a confirm.
fn end_menu(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, m: &Member, status: FactoryStatus) {
    let resp = crate::ui::primitives::icon_button(ui, t, "more", "More factory actions", false);
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(180.0);
        for tab in [FactoryTab::ReviewLoop, FactoryTab::Proposals] {
            if ui.button(tab.label()).clicked() {
                act(
                    s,
                    FactoryAction::SetTab {
                        factory_id: m.factory_id.clone(),
                        tab,
                    },
                );
                ui.close();
            }
        }
        if status == FactoryStatus::Archived {
            return;
        }
        ui.separator();
        if status != FactoryStatus::Completed && ui.button("Mark complete…").clicked() {
            s.confirm = Some(Confirm {
                title: format!("Complete {}?", m.factory_name),
                body: "The lead run is settled as completed and the factory stops starting \
                       work. Tasks and history stay readable."
                    .into(),
                confirm: "Complete".into(),
                danger: false,
                action: Action::Factory(FactoryAction::Run(FactoryCmd::Complete {
                    factory_id: m.factory_id.clone(),
                })),
            });
        }
        if ui.button("Archive…").clicked() {
            s.confirm = Some(Confirm {
                title: format!("Archive {}?", m.factory_name),
                body: "Archiving is refused while a worker or reviewer run is unsettled. \
                       Worker workspaces are kept."
                    .into(),
                confirm: crate::i18n::t("documents", "library.archive").into(),
                danger: true,
                action: Action::Factory(FactoryAction::Run(FactoryCmd::Archive {
                    factory_id: m.factory_id.clone(),
                    archive_workers: false,
                })),
            });
        }
        if ui.button("Archive with workers…").clicked() {
            s.confirm = Some(Confirm {
                title: format!("Archive {} and its workers?", m.factory_name),
                body: "Archiving is refused while a worker or reviewer run is unsettled. \
                       Every worker workspace is archived too: agents stopped, branches kept."
                    .into(),
                confirm: "Archive all".into(),
                danger: true,
                action: Action::Factory(FactoryAction::Run(FactoryCmd::Archive {
                    factory_id: m.factory_id.clone(),
                    archive_workers: true,
                })),
            });
        }
    });
}

/// One stat: an optional glyph, muted caption and mono figure.
type Stat = (
    Option<crate::ui::agent_status::AgentState>,
    Option<&'static str>,
    String,
);

/// Whole stats that wrap, 20px apart and 8px between lines.
fn stats_row(ui: &mut Ui, t: &ThemeTokens, snap: &crate::backend::factory::Snapshot) {
    use crate::ui::agent_status::{self, AgentState, GlyphSize};
    let st = &snap.status;
    let (line, lead) = model::lead_line(st, &snap.overview);
    let done = st
        .stages
        .iter()
        .find(|c| c.stage == claudette::model::TaskStage::Done)
        .map_or(0, |c| c.total);
    let total: usize = st.stages.iter().map(|c| c.total).sum();
    let busy = if st.spend.active_workers > 0 {
        AgentState::Running
    } else {
        AgentState::Idle
    };
    let stats: [Stat; 4] = [
        (
            Some(busy),
            None,
            crate::i18n::tf(
                "factoryOverview",
                "header.workers_busy",
                &[
                    ("busy", &(st.spend.active_workers)),
                    ("max", &(st.spend.max_workers)),
                ],
            ),
        ),
        (
            Some(lead),
            Some(crate::i18n::t("factory", "role_kind.lead")),
            line.to_string(),
        ),
        (None, None, {
            let args = [("done", &done as &dyn std::fmt::Display), ("total", &total)];
            crate::i18n::tf("factoryOverview", "header.done", &args)
        }),
        (
            None,
            None,
            model::spend_stat(
                snap.usage.cost,
                snap.factory.budget_usd,
                snap.usage.estimated_cost > 0.0,
            ),
        ),
    ];
    let side = GlyphSize::X1.side();
    let room = ui.available_width();
    // The first row takes its height from here, not from inside the closure.
    let interact = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 20.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(20.0, 8.0);
        for (state, caption, value) in stats {
            let body = Type::Body.size();
            let value_c = t.c.text_primary;
            let caption = caption.map(|c| {
                let font = sans(body, Weight::Regular);
                ui.painter().layout_no_wrap(c.into(), font, t.c.text_muted)
            });
            let value = ui
                .painter()
                .layout_no_wrap(value, mono(body, Weight::SemiBold), value_c);
            // A caption leads the lead's glyph; the workers' glyph leads.
            let glyph_w = state.map_or(0., |_| side + 6.);
            let caption_w = caption.as_ref().map_or(0., |g| g.size().x + 6.);
            let width = (glyph_w + caption_w + value.size().x).min(room);
            let (r, _) = ui.allocate_exact_size(vec2(width, 20.), Sense::hover());
            let mut x = r.left();
            if let Some(g) = caption {
                let w = g.size().x;
                ui.painter()
                    .galley(pos2(x, r.center().y - g.size().y / 2.), g, t.c.text_muted);
                x += w + 6.;
            }
            if let Some(state) = state {
                let at =
                    Rect::from_min_size(pos2(x, r.center().y - side / 2.), egui::Vec2::splat(side));
                agent_status::paint(ui, at, t, state, GlyphSize::X1, false);
                x += side + 6.;
            }
            ui.painter()
                .galley(pos2(x, r.center().y - value.size().y / 2.), value, value_c);
        }
    });
    ui.spacing_mut().interact_size.y = interact;
}

fn notes(ui: &mut Ui, t: &ThemeTokens, snap: &crate::backend::factory::Snapshot) {
    let st = &snap.status;
    if st.budget_wakes_held {
        ui.add_space(8.0);
        budget_held(ui, t, snap, "header.budget_held");
    }
    if let Some(n) = model::blocked_note(st) {
        ui.add_space(6.0);
        para(ui, n, Type::Body, t.c.accent_warning);
    }
    if st.lead_wakes_held {
        ui.add_space(6.0);
        para(
            ui,
            crate::i18n::t("factory", "header.wakes_held"),
            Type::Body,
            t.c.text_muted,
        );
    }
}

/// The budget-held note, in the header's or the owner panel's words.
pub fn budget_held(
    ui: &mut Ui,
    t: &ThemeTokens,
    snap: &crate::backend::factory::Snapshot,
    key: &'static str,
) {
    let spent = model::usd(snap.status.spend.spent_usd);
    let budget = snap
        .factory
        .budget_usd
        .map(model::budget)
        .unwrap_or_else(|| "—".into());
    para(
        ui,
        crate::i18n::tf("factory", key, &[("spent", &spent), ("budget", &budget)]),
        Type::Caption,
        t.c.accent_warning,
    );
    ui.add(
        egui::Label::new(text_font(
            format!(
                "claudette factory settings {} --budget <USD>",
                snap.factory.id
            ),
            mono(Type::Meta.size(), Weight::Regular),
            t.c.text_primary,
        ))
        .selectable(true),
    );
    ui.horizontal(|ui| {
        label(
            ui,
            text(
                crate::i18n::t("factory", "header.budget_held_clear"),
                Type::Caption,
                t.c.accent_warning,
            ),
        );
        ui.add(
            egui::Label::new(text_font(
                "--clear-budget",
                mono(Type::Meta.size(), Weight::Regular),
                t.c.text_primary,
            ))
            .selectable(true),
        );
    });
}

// Keep the selected tab in view and reserve a complete More button.
fn tab_range(widths: &[f32], active: usize, room: f32) -> std::ops::Range<usize> {
    if widths.iter().sum::<f32>() <= room {
        return 0..widths.len();
    }
    let mut left = active;
    let mut right = active + 1;
    let mut rest = room - 72. - widths[active];
    while left > 0 && widths[left - 1] <= rest {
        left -= 1;
        rest -= widths[left];
    }
    while right < widths.len() && widths[right] <= rest {
        rest -= widths[right];
        right += 1;
    }
    left..right
}

/// The tab strip: 8/16 padding, 13px, 2px underline (`--accent-primary`
/// on the selected tab). ←/→ cycle tabs while nothing has focus.
/// The tabs in the strip. Recipe opens from the
/// header button; Review loop and Proposals from the ⋯ menu.
const TABS: [FactoryTab; 5] = [
    FactoryTab::Overview,
    FactoryTab::Board,
    FactoryTab::Tracks,
    FactoryTab::Report,
    FactoryTab::Chat,
];

fn tab_strip(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, factory_id: &str) {
    let current = s.factory.tab(factory_id);
    let mut next = None;
    let room = ui.available_width();
    const GAP: f32 = 4.;
    let labels = TABS.map(|tab| {
        ui.painter().layout_no_wrap(
            tab.label().into(),
            sans(13., Weight::Medium),
            egui::Color32::PLACEHOLDER,
        )
    });
    // Tabs pad 16px; tighten only when the strip would not fit.
    let full = labels.iter().map(|g| g.size().x + 32. + GAP).sum::<f32>();
    let pad = if full <= room { 16. } else { 10. };
    let widths = labels.each_ref().map(|g| g.size().x + 2. * pad + GAP);
    // A view outside the strip leaves every tab unselected.
    let selected = TABS.iter().position(|&tab| tab == current).unwrap_or(0);
    let visible = tab_range(&widths, selected, room);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for index in visible.clone() {
            let tab = TABS[index];
            let selected = tab == current;
            let color = if selected {
                t.c.text_primary
            } else {
                t.c.text_muted
            };
            let g = labels[index].clone();
            let (rect, resp) =
                ui.allocate_exact_size(vec2(widths[index] - GAP, 36.), Sense::click());
            ui.add_space(GAP);
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let fg = if resp.hovered() && !selected {
                t.c.text_primary
            } else {
                color
            };
            ui.painter().galley(
                pos2(rect.left() + pad, rect.center().y - g.size().y / 2.0 - 1.0),
                g,
                fg,
            );
            if selected {
                ui.painter().rect_filled(
                    Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom()),
                    0.0,
                    t.c.accent_primary,
                );
            }
            if resp.clicked() {
                next = Some(tab);
            }
        }
        if visible.len() != labels.len() {
            let more = Button::ghost(crate::i18n::t("common", "more"))
                .icon("chevron-down")
                .small()
                .show(ui, t);
            egui::Popup::menu(&more).show(|ui| {
                for tab in TABS {
                    if ui.selectable_label(tab == current, tab.label()).clicked() {
                        next = Some(tab);
                        ui.close();
                    }
                }
            });
        }
    });
    let nothing_focused = ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none())
        && !egui::Popup::is_any_open(ui.ctx());
    if nothing_focused && s.factory.drawer.is_none() {
        let i = TABS.iter().position(|x| *x == current).unwrap_or(0);
        let n = TABS.len();
        if ui.input(|i| i.key_pressed(egui::Key::ArrowRight) && i.modifiers.is_none()) {
            next = Some(TABS[(i + 1) % n]);
        } else if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft) && i.modifiers.is_none()) {
            next = Some(TABS[(i + n - 1) % n]);
        }
    }
    if let Some(tab) = next
        && tab != current
    {
        act(
            s,
            FactoryAction::SetTab {
                factory_id: factory_id.to_string(),
                tab,
            },
        );
    }
}

/// `<factory> › <task>` (8/20 padding, 12px muted),
/// the factory name a link to its board, plus a switcher across the
/// factory's other worker chats.
fn breadcrumb(ui: &mut Ui, s: &mut AppState, cx: &Cx, m: &Member) {
    let t = cx.t;
    let left_pad = cx.chrome.left_padding(t);
    let full_w = ui.available_width();
    let resp = Frame::NONE
        .fill(t.c.chat_header_bg)
        .inner_margin(Margin {
            left: 0,
            right: 20,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            indented(ui, left_pad, full_w - left_pad - 20.0, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if super::link(ui, t, &m.factory_name, t.c.accent_text, Type::Caption)
                        .on_hover_text(crate::i18n::tf(
                            "factory",
                            "breadcrumb.open_board",
                            &[("name", &(m.factory_name))],
                        ))
                        .clicked()
                    {
                        act(
                            s,
                            FactoryAction::OpenFactory {
                                factory_id: m.factory_id.clone(),
                                lead_workspace_id: m.lead_workspace_id.clone(),
                                tab: FactoryTab::Board,
                            },
                        );
                    }
                    label(ui, text("›", Type::Caption, t.c.text_dim));
                    let title = m.task_title.clone().unwrap_or_else(|| "Worker".into());
                    let w = (ui.available_width() - 180.0).max(40.0);
                    super::line(ui, &title, Type::Caption, t.c.text_primary, w);
                    if let Some(stage) = m.stage {
                        super::chip(ui, t, model::stage_label(stage));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let workers: Vec<(String, String)> = s
                            .factory
                            .workers_of(&m.factory_id)
                            .into_iter()
                            .map(|(ws, w)| (ws.clone(), w.task_title.clone().unwrap_or_default()))
                            .collect();
                        if workers.len() > 1 {
                            let r = Button::new(crate::i18n::t("factoryOverview", "tiles.workers"))
                                .small()
                                .icon("chevron-down")
                                .show(ui, t);
                            egui::Popup::menu(&r).show(|ui| {
                                ui.set_min_width(220.0);
                                for (ws, title) in workers {
                                    if ui.button(title).clicked() {
                                        act(
                                            s,
                                            FactoryAction::OpenSession {
                                                workspace_id: ws,
                                                chat_session_id: None,
                                            },
                                        );
                                    }
                                }
                            });
                        }
                        if let Some(task) = m.task_id.clone()
                            && Button::new(crate::i18n::t("factoryOverview", "needs.open_task"))
                                .small()
                                .show(ui, t)
                                .clicked()
                        {
                            act(
                                s,
                                FactoryAction::OpenFactory {
                                    factory_id: m.factory_id.clone(),
                                    lead_workspace_id: m.lead_workspace_id.clone(),
                                    tab: FactoryTab::Board,
                                },
                            );
                            act(
                                s,
                                FactoryAction::OpenTask {
                                    factory_id: m.factory_id.clone(),
                                    task_id: task,
                                },
                            );
                        }
                    });
                })
            });
        });
    let r = resp.response.rect;
    ui.painter()
        .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t.c.divider));
}

/// Lay `add` out `left` px in from the frame's left edge, `width` wide.
/// (A `Margin` is `i8`, and the macOS traffic-light clearance is 128.)
fn indented<R>(ui: &mut Ui, left: f32, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.add_space(left);
        ui.vertical(|ui| {
            ui.set_width(width.max(40.0));
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            add(ui)
        })
        .inner
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_tab_strip_keeps_all_views_reachable() {
        let widths = [80., 60., 64., 100., 84., 67., 61., 82.];
        for room in [210., 315., 455., 610., 800.] {
            for i in 0..widths.len() {
                let range = tab_range(&widths, i, room);
                assert!(range.contains(&i));
                let extra = if range.len() < widths.len() { 72. } else { 0. };
                assert!(widths[range].iter().sum::<f32>() + extra <= room);
            }
        }
    }

    fn state(role: MembershipRole, tab: FactoryTab) -> AppState {
        use crate::state::tests_support::{repository, workspace};
        let mut s = AppState {
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        s.repos.push(repository("r"));
        s.workspaces.push(workspace("w"));
        s.workspaces.push(workspace("lead"));
        let lead = if role == MembershipRole::Lead {
            "w"
        } else {
            "lead"
        };
        let member = Member {
            factory_id: "f".into(),
            factory_name: "A factory with a rather long name".into(),
            status: FactoryStatus::Active,
            role,
            lead_workspace_id: lead.into(),
            task_id: None,
            task_title: None,
            order: None,
            stage: None,
            running: 0,
            awaiting: 0,
        };
        s.factory.members.insert("w".into(), member);
        s.factory.tabs.insert("f".into(), tab);
        s
    }

    /// The named buttons a frame of the workspace exposes, with their rects.
    fn buttons(s: &mut AppState, size: egui::Vec2) -> Vec<(String, Rect)> {
        let themes = crate::theme::ThemeRegistry::load();
        let tokens = themes.get(crate::theme::DEFAULT_LIGHT);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
        ctx.enable_accesskit();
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
        let input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input(), |ui| show(ui, s, &cx));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::accesskit::Role::Button)
            .filter_map(|(_, n)| {
                let b = n.bounds()?;
                let rect = Rect::from_min_max(
                    pos2(b.x0 as f32, b.y0 as f32),
                    pos2(b.x1 as f32, b.y1 as f32),
                );
                Some((n.label()?.to_owned(), rect))
            })
            .collect()
    }

    #[test]
    fn every_workspace_view_has_one_right_sidebar_toggle() {
        use MembershipRole::{Lead, Worker};
        let name = crate::i18n::t("common", "panel_toggle_changes");
        for (role, tab, h) in [
            (Lead, FactoryTab::Overview, 800.),
            (Lead, FactoryTab::Board, 800.),
            (Lead, FactoryTab::Overview, 480.),
            (Lead, FactoryTab::Chat, 800.),
            (Lead, FactoryTab::Chat, 480.),
            (Worker, FactoryTab::Overview, 800.),
        ] {
            for w in [380., 720., 1100.] {
                let all = buttons(&mut state(role, tab), vec2(w, h));
                let (toggles, rest): (Vec<_>, Vec<_>) =
                    all.into_iter().partition(|(n, _)| n.starts_with(name));
                assert_eq!(toggles.len(), 1, "{role:?} {tab:?} {w}x{h}: {toggles:?}");
                let toggle = toggles[0].1;
                assert!(toggle.right() <= w, "{role:?} {tab:?} {w}x{h}: {toggle:?}");
                if role == Lead {
                    for (n, r) in &rest {
                        assert!(
                            !r.shrink(0.5).intersects(toggle),
                            "{tab:?} {w}x{h}: over {n}"
                        );
                    }
                }
            }
        }
    }
}
