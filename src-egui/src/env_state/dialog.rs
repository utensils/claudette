use super::{
    Action, AppState, EnvSourceInfo, Provider, Request, Target, selected, start, trust_error,
};
use crate::backend::settings::workspace::providers::excerpt;
use crate::i18n::{t, tf};
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, mono, sans},
};
use crate::ui::modal;
use crate::views::settings::sections::workspace::kit;
use egui::{Align, Color32, Frame, Label, Layout, RichText, Stroke, Ui, vec2};
use std::time::{Duration, Instant};

fn tr(key: &'static str) -> &'static str {
    t("modals", key)
}

#[derive(Debug)]
pub(super) struct Dialog {
    pub(super) target: Target,
    rows: Vec<Row>,
    opened: Instant,
    close_after: Option<Instant>,
}

#[derive(Debug)]
enum Status {
    Idle,
    Running {
        id: String,
        trust: bool,
        start: Instant,
    },
    Failed(String),
    Trusted,
    Disabled,
}

#[derive(Debug)]
struct Row {
    provider: Provider,
    message: String,
    path: Option<String>,
    error: String,
    expanded: bool,
    status: Status,
}

fn summary(provider: Provider, error: &str) -> (String, Option<String>) {
    let parts = match provider {
        Provider::Direnv => error
            .split_once("direnv: error ")
            .and_then(|(_, s)| s.split_once(" is blocked")),
        Provider::Mise => error
            .split_once("Config files in ")
            .and_then(|(_, s)| s.split_once(" are not trusted")),
    };
    let path = parts
        .map(|(p, _)| p.trim().to_owned())
        .filter(|p| !p.is_empty());
    let file = path.as_deref().and_then(|p| p.rsplit(['/', '\\']).next());
    let message = match provider {
        Provider::Direnv => format!("{} is blocked.", file.unwrap_or(".envrc")),
        Provider::Mise => format!("{} is not trusted.", file.unwrap_or("mise.toml")),
    };
    (message, path)
}

impl Dialog {
    pub(super) fn new(target: Target, rows: &[EnvSourceInfo]) -> Option<Self> {
        let rows: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                let provider = trust_error(row)?;
                let error = excerpt(row.error.as_deref()?);
                let (message, path) = summary(provider, &error);
                Some(Row {
                    provider,
                    message,
                    path,
                    error,
                    expanded: false,
                    status: Status::Idle,
                })
            })
            .collect();
        (!rows.is_empty()).then_some(Self {
            target,
            rows,
            opened: Instant::now(),
            close_after: None,
        })
    }

    pub(super) fn finish(
        &mut self,
        req: &Request,
        result: &Result<Vec<EnvSourceInfo>, String>,
    ) -> bool {
        let Some(row) = self
            .rows
            .iter_mut()
            .find(|r| matches!(&r.status,Status::Running{id,..} if id==&req.id))
        else {
            return false;
        };
        row.status = match result {
            Err(e) => Status::Failed(excerpt(e)),
            Ok(rows) => {
                let source = rows
                    .iter()
                    .find(|src| src.plugin_name == row.provider.key());
                match source {
                    Some(src) if !src.enabled => Status::Disabled,
                    Some(src)
                        if src.enabled
                            && src.detected
                            && !src.unavailable
                            && src.error.is_none() =>
                    {
                        Status::Trusted
                    }
                    src => Status::Failed(excerpt(
                        src.and_then(|src| src.error.as_deref())
                            .unwrap_or(tr("env_trust_action_failed")),
                    )),
                }
            }
        };
        if self.settled() {
            self.close_after = Some(Instant::now() + Duration::from_millis(600));
        }
        true
    }

    pub(super) fn settled(&self) -> bool {
        self.rows
            .iter()
            .all(|r| matches!(r.status, Status::Trusted | Status::Disabled))
    }
}

fn line(ui: &mut Ui, label: &str, size: f32, height: f32, color: Color32) {
    ui.add(
        Label::new(
            RichText::new(label)
                .font(sans(size, Weight::Regular))
                .line_height(Some(height))
                .color(color),
        )
        .wrap(),
    );
}

fn row_ui(
    ui: &mut Ui,
    theme: &ThemeTokens,
    row: &mut Row,
    busy: bool,
    reloading: bool,
) -> Option<Action> {
    let c = &theme.c;
    let mut action = None;
    ui.set_min_width(ui.available_width());
    ui.spacing_mut().interact_size.y = 20.;
    ui.horizontal(|ui| {
        ui.set_min_height(20.);
        ui.label(
            RichText::new(row.provider.program())
                .font(sans(13., Weight::SemiBold))
                .color(c.text_primary),
        );
        let badge = match row.status {
            Status::Trusted => Some(("env_trust_action_trusted", c.badge_done)),
            Status::Disabled => Some(("env_trust_action_disabled", c.text_dim)),
            Status::Failed(_) => Some(("env_trust_action_failed", c.status_stopped)),
            _ => None,
        };
        if let Some((key, color)) = badge {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                kit::pill(
                    ui,
                    theme,
                    &tr(key).to_uppercase(),
                    11.,
                    color,
                    None,
                    Some(c.hover_bg),
                );
            });
        }
    });
    ui.add_space(8.);
    line(ui, &row.message, 13., 18., c.text_primary);
    if let Some(path) = &row.path {
        ui.add_space(4.);
        ui.add(
            Label::new(
                RichText::new(path)
                    .font(mono(11., Weight::Regular))
                    .color(c.text_dim)
                    .line_height(Some(17.)),
            )
            .truncate(),
        )
        .on_hover_text(path);
        ui.add_space(10.);
    }
    ui.add_space(4.);
    let key = if row.expanded {
        "env_trust_details_hide"
    } else {
        "env_trust_details_show"
    };
    if ui
        .add(
            Label::new(
                RichText::new(tr(key))
                    .font(sans(11., Weight::Regular))
                    .line_height(Some(14.))
                    .underline()
                    .color(c.text_dim),
            )
            .sense(egui::Sense::click()),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        row.expanded = !row.expanded;
    }
    ui.add_space(8.);
    if row.expanded {
        Frame::NONE
            .fill(c.app_bg)
            .stroke(Stroke::new(1., c.divider))
            .corner_radius(4.)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("provider-error")
                    .max_height(160.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(&row.error)
                                    .font(mono(11., Weight::Regular))
                                    .color(c.text_muted),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
            });
        ui.add_space(10.);
    }
    let mut trust = tr("env_trust_action_trust").to_owned();
    let mut disable = tr("env_trust_action_disable").to_owned();
    match &row.status {
        Status::Running {
            trust: on, start, ..
        } => {
            let elapsed = format!("{}s", start.elapsed().as_secs());
            let args: &[(&str, &dyn std::fmt::Display)] = &[("seconds", &elapsed)];
            if *on {
                trust = tf("modals", "env_trust_action_trusting_progress", args)
            } else {
                disable = tf("modals", "env_trust_action_disabling_progress", args)
            }
        }
        Status::Trusted => trust = tr("env_trust_action_trusted").into(),
        Status::Disabled => disable = tr("env_trust_action_disabled").into(),
        _ => {}
    }
    let enabled = !busy && matches!(row.status, Status::Idle | Status::Failed(_));
    let natural = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.into(), sans(13., Weight::Regular), c.text_primary)
            .size()
            .x
            + 34.
    };
    let layout = if natural(&trust) + natural(&disable) + 8. <= ui.available_width() {
        Layout::left_to_right(Align::Center)
    } else {
        Layout::top_down(Align::Min)
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(8., 6.);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.), layout, |ui| {
            if modal::primary_button(ui, theme, &trust, enabled).clicked() {
                action = Some(Action::Trust(row.provider));
            }
            if modal::button(ui, theme, &disable, false, enabled).clicked() {
                action = Some(Action::Toggle {
                    plugin: row.provider.key().into(),
                    enabled: false,
                });
            }
        });
    });
    let command = row.provider.command();
    if let Status::Running { start, trust, .. } = &row.status {
        ui.add_space(6.);
        let msg = if reloading || !trust {
            tr("env_trust_progress_phase_reloading").to_owned()
        } else {
            tf(
                "modals",
                "env_trust_progress_phase_running",
                &[("command", &command)],
            )
        };
        line(ui, &msg, 12., 17., c.text_muted);
        if start.elapsed() >= Duration::from_secs(3) {
            line(
                ui,
                tr("env_trust_progress_long_running"),
                11.,
                15.5,
                c.text_dim,
            );
        }
    } else if let Status::Failed(e) = &row.status {
        ui.add_space(6.);
        line(ui, e, 12., 17., c.status_stopped);
    }
    ui.add_space(6.);
    line(
        ui,
        &tf("modals", "env_trust_trust_hint", &[("command", &command)]),
        11.,
        15.5,
        c.text_dim,
    );
    ui.add_space(6.);
    line(ui, tr("env_trust_disable_hint"), 11., 15.5, c.text_dim);
    action
}
pub(crate) fn show(ctx: &egui::Context, theme: &ThemeTokens, s: &mut AppState) {
    let Some(mut dialog) = s.environment.dialog.take() else {
        return;
    };
    if let Some(deadline) = dialog.close_after {
        let Some(delay) = deadline.checked_duration_since(Instant::now()) else {
            return;
        };
        ctx.request_repaint_after(delay);
    }
    let target = dialog.target.clone();
    let name = s
        .repo(&target.repo)
        .map_or(target.repo.as_str(), |r| r.name.as_str());
    let current = s.environment.running.get(&target.key());
    let (width, height) = modal::bounds(ctx, 640.);
    let mut clicked = None;
    let response = crate::ui::modal::new(egui::Id::unique(("env-trust", &target)))
        .backdrop_color(theme.c.overlay_bg_heavy)
        .frame(modal::frame(theme))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            ui.spacing_mut().interact_size.y = 18.5;
            ui.set_width((width - 42.).max(1.));
            ui.set_max_height((height - 38.).max(1.));
            ui.add(
                Label::new(
                    RichText::new(tr("env_trust_title"))
                        .font(sans(16., Weight::SemiBold))
                        .color(theme.c.text_primary)
                        .line_height(Some(22.5)),
                )
                .truncate(),
            );
            ui.add_space(16.);
            egui::ScrollArea::vertical()
                .id_salt(("env-body", dialog.opened))
                .min_scrolled_height(1.)
                .max_height((height - 122.5).max(1.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    line(ui, tr("env_trust_intro"), 13., 19.5, theme.c.text_muted);
                    ui.add_space(16.);
                    ui.horizontal(|ui| {
                        ui.set_min_height(18.5);
                        line(
                            ui,
                            &format!("{}:", tr("env_trust_repo_label")),
                            12.,
                            18.5,
                            theme.c.text_dim,
                        );
                        ui.add_space(6.);
                        ui.add(
                            Label::new(
                                RichText::new(name)
                                    .font(sans(12., Weight::Medium))
                                    .color(theme.c.text_primary),
                            )
                            .truncate(),
                        )
                        .on_hover_text(name);
                    });
                    for (i, row) in dialog.rows.iter_mut().enumerate() {
                        ui.add_space(12.);
                        ui.push_id(row.provider.key(), |ui| {
                            Frame::NONE
                                .corner_radius(8.)
                                .inner_margin(12.)
                                .fill(theme.c.chat_input_bg)
                                .stroke(Stroke::new(1., theme.c.divider))
                                .show(ui, |ui| {
                                    if let Some(action) = row_ui(
                                        ui,
                                        theme,
                                        row,
                                        current.is_some(),
                                        current.is_some_and(|a| a.plugin.is_some()),
                                    ) {
                                        clicked = Some((i, action));
                                    }
                                });
                        });
                    }
                });
            ui.add_space(16.);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 30.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let label = if dialog.settled() {
                        "env_trust_done"
                    } else {
                        "env_trust_cancel"
                    };
                    modal::button(ui, theme, tr(label), false, true).clicked()
                },
            )
            .inner
        });
    if response.inner || response.should_close() {
        return;
    }
    if let Some((i, action)) = clicked {
        let req = Request::new(target, action);
        dialog.rows[i].status = Status::Running {
            id: req.id.clone(),
            trust: matches!(req.action, Action::Trust(_)),
            start: Instant::now(),
        };
        start(s, req);
    }
    s.environment.dialog = Some(dialog);
}

pub(crate) fn banner(ui: &mut Ui, s: &mut AppState, theme: &ThemeTokens, ws: &str) {
    let Some(err) = s.environment.errors.get(ws) else {
        return;
    };
    if ui.available_height() < 100. {
        return;
    }
    let retry = t("chat", "retry_environment");
    let narrow = ui.available_width() < 320.;
    let action = Frame::NONE
        .fill(theme.c.accent_error_bg)
        .stroke(Stroke::new(1., theme.c.accent_error_border))
        .corner_radius(8.)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            let width = ui.available_width();
            let layout = if narrow {
                Layout::top_down(Align::Min)
            } else {
                Layout::right_to_left(Align::Center)
            };
            ui.allocate_ui_with_layout(vec2(width, 26.), layout, |ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                let clicked = ui
                    .add(
                        egui::Button::new(
                            RichText::new(retry)
                                .font(sans(12., Weight::Regular))
                                .color(theme.c.text_primary),
                        )
                        .fill(theme.c.chat_input_bg)
                        .stroke(Stroke::new(1., theme.c.accent_error_border))
                        .corner_radius(6.),
                    )
                    .clicked();
                ui.add(
                    Label::new(
                        RichText::new(err.lines().next().unwrap_or_default())
                            .font(sans(13., Weight::Regular))
                            .color(theme.c.accent_error),
                    )
                    .truncate(),
                )
                .on_hover_text(excerpt(err));
                clicked
            })
            .inner
        })
        .inner;
    if action && let Some(target) = selected(s) {
        start(s, Request::new(target, Action::Reload(None)));
    }
}
