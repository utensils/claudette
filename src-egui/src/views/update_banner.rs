//! The sidebar's update banner strip, between the workspace list
//! and the footer. Reserve its height before laying out the scrollable list.
use crate::backend::updater::{Phase, UpdaterAction};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState};
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use egui::{Color32, Galley, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::sync::Arc;

const INSET: f32 = 12.;
const PAD: f32 = 8.;
const GAP: f32 = 6.;
const LINE: f32 = 18.5;

struct Control {
    rect: Rect,
    label: Arc<Galley>,
    primary: bool,
    action: UpdaterAction,
}

pub(super) struct Banner {
    message: Arc<Galley>,
    actions: Vec<Control>,
    percent: Option<u32>,
    height: f32,
    body_height: f32,
    scroll_all: bool,
    manual: bool,
}

fn layout_message(
    ui: &Ui,
    tokens: &ThemeTokens,
    width: f32,
    message: &str,
    failed: bool,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let c = &tokens.c;
    let mut push = |s: &str, version: bool| {
        let weight = if version {
            Weight::SemiBold
        } else {
            Weight::Regular
        };
        let color = if failed {
            c.status_stopped
        } else if version {
            c.accent_primary
        } else {
            c.text_primary
        };
        job.append(
            s,
            0.,
            egui::TextFormat {
                font_id: sans(12., weight),
                color,
                line_height: Some(LINE),
                extra_letter_spacing: 0.08,
                ..Default::default()
            },
        );
    };
    if !failed
        && let Some((prefix, tagged)) = message.split_once("<version>")
        && let Some((version, suffix)) = tagged.split_once("</version>")
    {
        push(prefix, false);
        push(version, true);
        push(suffix, false);
    } else {
        push(message, false);
    }
    ui.painter().layout_job(job)
}

pub(super) fn prepare(
    ui: &Ui,
    tokens: &ThemeTokens,
    s: &AppState,
    available: f32,
) -> Option<Banner> {
    use UpdaterAction::*;
    let state = &s.updater;
    let mut buttons = Vec::new();
    let mut failed = false;
    let mut manual = false;
    let mut percent = None;
    let release = t("common", "update_view_release");
    let dismiss = t("common", "update_dismiss");
    let message = if let Some((title, body)) = &state.report {
        buttons.push((dismiss, false, DismissReport));
        format!("{title}\n{body}")
    } else {
        match &state.phase {
            Phase::Waiting(st) => {
                let now = InstallNow { when_idle: false };
                buttons.push((t("common", "update_install_now"), true, now));
                buttons.push(("Cancel update", false, CancelWaiting));
                let title = tf("common", "update_ready", &[("version", &st.version)]);
                format!("{title}\n{}", t("common", "update_waiting_detail"))
            }
            Phase::Preparing { .. } => "Verifying the update and backing up Claudette…".into(),
            Phase::Downloading { .. } => {
                percent = state.phase.percent();
                t("common", "update_downloading").into()
            }
            _ if state.dismissed => return None,
            Phase::Available(o) => {
                let product = if crate::backend::updater::channel(s) == "nightly" {
                    "Claudette Nightly"
                } else {
                    "Claudette"
                };
                manual = !o.stageable;
                if o.stageable {
                    // A copy that cannot replace itself stops at verified.
                    if crate::backend::updater::install::supported() {
                        let now = InstallNow { when_idle: false };
                        let idle = InstallNow { when_idle: true };
                        buttons.push((t("common", "update_install_now"), true, now));
                        buttons.push((t("common", "update_when_idle"), false, idle));
                    } else {
                        buttons.push(("Download & verify", true, Download));
                    }
                }
                buttons.push((release, manual, ViewRelease));
                buttons.push((dismiss, false, Dismiss));
                tf(
                    "common",
                    "update_available",
                    &[("product", &product), ("version", &o.version)],
                )
            }
            Phase::Staged(st) => {
                let title = tf("common", "update_ready", &[("version", &st.version)]);
                if crate::backend::updater::install::eligible(st) {
                    let now = InstallNow { when_idle: false };
                    let idle = InstallNow { when_idle: true };
                    buttons.push((t("common", "update_install_now"), true, now));
                    buttons.push((t("common", "update_when_idle"), false, idle));
                }
                let manual = buttons.is_empty();
                buttons.push(("Show staged update", manual, Reveal));
                buttons.push((dismiss, false, Dismiss));
                if manual {
                    format!(
                        "{title}\nSignature verified. Replace Claudette with the staged copy to install it."
                    )
                } else {
                    title
                }
            }
            Phase::Failed {
                error,
                download: true,
            } => {
                failed = true;
                buttons.push((t("common", "update_try_again"), true, Download));
                buttons.push((release, false, ViewRelease));
                buttons.push((dismiss, false, Dismiss));
                tf("common", "update_failed", &[("error", error)])
            }
            _ => return None,
        }
    };
    let w = (ui.available_width() - 2. * INSET).max(1.);
    let message = layout_message(ui, tokens, w, &message, failed);
    let mut actions = Vec::new();
    let mut x = 0.;
    let mut y = 0.;
    let mut bottom = if percent.is_some() { 16. } else { 0. };
    for (name, primary, action) in buttons {
        let font = sans(
            11.,
            if primary {
                Weight::Medium
            } else {
                Weight::Regular
            },
        );
        let label = ui
            .painter()
            .layout(name.into(), font, Color32::PLACEHOLDER, (w - 18.).max(1.));
        let size = vec2(
            (label.size().x.ceil() + 18.).min(w),
            (label.size().y.ceil() + 7.).max(21.),
        );
        if x > 0. && x + size.x > w {
            x = 0.;
            y = bottom + GAP;
        }
        let rect = Rect::from_min_size(pos2(x, y), size);
        bottom = bottom.max(rect.bottom());
        x = rect.right() + GAP;
        actions.push(Control {
            rect,
            label,
            primary,
            action,
        });
    }
    // Leave room for one workspace row. Keep the controls visible even
    // for a long error, scrolling just the message above them.
    let fixed = 2. * PAD + GAP + bottom;
    let lines = ((available - 28. - fixed) / LINE).floor().clamp(1., 5.);
    let body_height = message.size().y.min(lines * LINE);
    let height = (fixed + body_height).min(available.max(0.));
    Some(Banner {
        message,
        actions,
        percent,
        height,
        body_height,
        scroll_all: available < fixed + body_height,
        manual,
    })
}

impl Banner {
    pub(super) fn height(&self) -> f32 {
        self.height
    }
    pub(super) fn show(self, ui: &mut Ui, tokens: &ThemeTokens, s: &mut AppState) {
        if self.height <= 0. {
            return;
        }
        let c = &tokens.c;
        let (strip, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::hover());
        ui.painter().rect_filled(strip, 0., c.accent_bg);
        ui.painter().hline(
            strip.x_range(),
            strip.top() + 0.5,
            Stroke::new(1., c.sidebar_border),
        );
        let rect = strip.shrink2(vec2(INSET, PAD));
        if !rect.is_positive() {
            return;
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(ui.clip_rect().intersect(rect));
        child.spacing_mut().item_spacing = egui::Vec2::ZERO;
        // On a very short window even one line and all translated button
        // rows may not fit. Only then scroll the entire strip.
        if self.scroll_all {
            egui::ScrollArea::vertical()
                .id_salt("sidebar-update")
                .min_scrolled_height(1.)
                .auto_shrink([false, false])
                .show(&mut child, |ui| self.content(ui, tokens, s));
        } else {
            self.content(&mut child, tokens, s);
        }
    }

    fn content(self, ui: &mut Ui, tokens: &ThemeTokens, s: &mut AppState) {
        let c = &tokens.c;
        let width = ui.available_width();
        let full = self.message.size().y;
        let body = if self.scroll_all {
            full
        } else {
            self.body_height
        };
        let (area, _) = ui.allocate_exact_size(vec2(width, body), Sense::hover());
        if full > body {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
            child.set_clip_rect(ui.clip_rect().intersect(area));
            egui::ScrollArea::vertical()
                .id_salt(("update-message", self.message.text()))
                .min_scrolled_height(1.)
                .auto_shrink([false, false])
                .show(&mut child, |ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(width, full), Sense::hover());
                    ui.painter().galley(r.min, self.message, c.text_primary);
                });
        } else {
            ui.painter().galley(area.min, self.message, c.text_primary);
        }
        let start = area.left_bottom() + vec2(0., GAP);
        if let Some(pct) = self.percent {
            let (r, _) = ui.allocate_exact_size(vec2(width, 16. + GAP), Sense::hover());
            let bar =
                Rect::from_min_size(start + vec2(0., 6.), vec2((r.width() - 40.).max(0.), 4.));
            ui.painter().rect_filled(bar, 2., c.divider);
            ui.painter().rect_filled(
                Rect::from_min_size(bar.min, vec2(bar.width() * pct as f32 / 100., 4.)),
                2.,
                c.accent_primary,
            );
            ui.painter().text(
                pos2(r.right(), start.y + 8.),
                egui::Align2::RIGHT_CENTER,
                format!("{pct}%"),
                sans(11., Weight::Regular),
                c.text_muted,
            );
        }
        for b in self.actions {
            let r = b.rect.translate(start.to_vec2());
            let resp = ui.allocate_rect(r, Sense::click());
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, b.label.text())
            });
            if resp.has_focus() {
                resp.scroll_to_me(None);
            }
            let bg = match (b.primary, resp.hovered()) {
                (true, true) => c.accent_dim,
                (true, false) => c.accent_primary,
                (false, true) => c.hover_bg,
                (false, false) => c.selected_bg,
            };
            let stroke = if resp.has_focus() {
                Stroke::new(2., c.text_primary)
            } else if b.primary {
                Stroke::NONE
            } else {
                Stroke::new(1., c.divider)
            };
            ui.painter().rect(r, 4., bg, stroke, StrokeKind::Inside);
            ui.painter().galley(
                r.center() - b.label.size() / 2.,
                b.label,
                if b.primary { c.app_bg } else { c.text_primary },
            );
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let resp = if b.primary && self.manual {
                resp.on_hover_text("Download the claudette-egui-preview build from GitHub Releases. The preview requires manual installation.")
            } else {
                resp
            };
            if resp.clicked() {
                s.act(Action::Updater(b.action));
            }
        }
    }
}

#[cfg(test)]
mod tests;
