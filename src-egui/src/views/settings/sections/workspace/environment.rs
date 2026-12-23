//! Workspaces › Environment:
//! the captured shell-init environment applied to every subprocess, with
//! reveal toggles, the built-in denylist, extra deny patterns, reload, and
//! the disable switch. Per-repo providers live in `env_panel`.

use std::collections::HashSet;

use egui::{Id, Sense, Stroke, Ui, pos2, vec2};

use super::{Cmd, kit, send};
use crate::backend::settings::workspace::{ShellEnvSnapshot, ShellVar};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::radius;
use crate::views::Cx;
use crate::views::settings::widgets::{self, galley};

#[derive(Debug, Default)]
pub struct ShellState {
    pub requested: bool,
    pub snapshot: Option<ShellEnvSnapshot>,
    pub revealed: HashSet<String>,
    pub deny_draft: String,
    edited: bool,
    pub show_built_in: bool,
}

impl ShellState {
    pub(super) fn loaded(&mut self, snap: ShellEnvSnapshot) {
        if !self.requested {
            return;
        }
        // Even a name we've seen before may now refer to a different value.
        self.revealed.clear();
        if !self.edited {
            self.deny_draft = snap.denied_user.join("\n");
        }
        self.snapshot = Some(snap);
    }

    fn pending_patterns(&mut self) -> Option<Vec<String>> {
        if !std::mem::take(&mut self.edited) {
            return None;
        }
        let patterns = parse_draft(&self.deny_draft);
        self.deny_draft = patterns.join("\n");
        if self
            .snapshot
            .as_ref()
            .is_some_and(|snap| snap.denied_user == patterns)
        {
            None
        } else {
            Some(patterns)
        }
    }
}

/// Don't keep a revealed snapshot in the long-lived settings state.
/// Navigation can unmount the field before it observes a focus loss.
pub(crate) fn leave(s: &mut AppState) {
    let mut shell = std::mem::take(&mut s.settings_ui.workspace.shell);
    if let Some(patterns) = shell.pending_patterns() {
        send(s, Cmd::SetShellEnvDenylist(patterns));
    }
}

/// `parseDraft`: one trimmed glob per non-empty line.
pub fn parse_draft(s: &str) -> Vec<String> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// `lastRefreshed` (the React card's own English units).
pub fn last_refreshed(captured_at_ms: u128, now_ms: u128) -> String {
    if captured_at_ms == 0 {
        return "—".into();
    }
    let secs = (now_ms.saturating_sub(captured_at_ms) as f64 / 1000.0).round() as u64;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", (secs as f64 / 60.0).round() as u64)
    } else {
        format!("{}h ago", (secs as f64 / 3600.0).round() as u64)
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    if !s.settings_ui.workspace.shell.requested {
        s.settings_ui.workspace.shell.requested = true;
        send(s, Cmd::ShellEnv);
    }
    let deny_id = Id::unique("shell-env-deny");
    let g = &mut s.settings_ui.workspace.shell;
    let mut reload = false;
    let mut commit_deny = None;
    let mut toggle_disabled = None;
    egui::Frame::NONE
        .fill(t_.c.chat_input_bg)
        .stroke(Stroke::new(1.0, t_.c.divider))
        .corner_radius(radius(t_.radii.lg))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let empty = ShellEnvSnapshot::default();
            let snap = g.snapshot.as_ref().unwrap_or(&empty);
            // Header: title + reload.
            ui.horizontal(|ui| {
                let tg = galley(
                    ui,
                    st("shell_env_title"),
                    sans(14.0, Weight::SemiBold),
                    t_.c.text_primary,
                );
                let (r, _) = ui.allocate_exact_size(tg.size(), Sense::hover());
                ui.painter().galley(r.min, tg, t_.c.text_primary);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    reload =
                        outline_btn(ui, t_, &format!("↻ {}", st("shell_env_reload"))).clicked();
                });
            });
            ui.add_space(4.0);
            let sources = if snap.source_files.is_empty() {
                "—".to_string()
            } else {
                snap.source_files.join(", ")
            };
            let refreshed = last_refreshed(snap.captured_at_ms, now_ms());
            subtitle(
                ui,
                t_,
                &tf(
                    "settings",
                    "shell_env_captured_from",
                    &[("sources", &sources), ("lastRefreshed", &refreshed)],
                ),
            );
            if let Some(e) = &snap.error {
                ui.add_space(8.0);
                kit::hint(ui, e, 13.0, t_.c.status_stopped);
                ui.add_space(8.0);
            }
            heading(
                ui,
                t_,
                &tf(
                    "settings",
                    "shell_env_forwarded_heading",
                    &[("count", &snap.forwarded.len())],
                ),
            );
            subtitle(ui, t_, st("shell_env_forwarded_desc"));
            var_list(ui, t_, &snap.forwarded, "", &mut g.revealed);
            if !snap.inherited.is_empty() {
                heading(
                    ui,
                    t_,
                    &tf(
                        "settings",
                        "shell_env_inherited_heading",
                        &[("count", &snap.inherited.len())],
                    ),
                );
                subtitle(ui, t_, st("shell_env_inherited_desc"));
                var_list(ui, t_, &snap.inherited, "inh:", &mut g.revealed);
            }
            if !snap.denied_built_in.is_empty() {
                let label = tf(
                    "settings",
                    "shell_env_built_in_denied",
                    &[("count", &snap.denied_built_in.len())],
                );
                let marker = if g.show_built_in { "▾" } else { "▸" };
                if kit::link_btn(
                    ui,
                    &format!("{marker} {label}"),
                    13.0,
                    t_.c.text_primary,
                    t_.c.text_primary,
                )
                .clicked()
                {
                    g.show_built_in = !g.show_built_in;
                }
                if g.show_built_in {
                    kit::mono_text(ui, &snap.denied_built_in.join(", "), 12.0, t_.c.text_muted);
                }
            }
            ui.add_space(12.0);
            kit::hint(ui, st("shell_env_deny_label"), 12.0, t_.c.text_primary);
            ui.add_space(4.0);
            let r = deny_field(ui, t_, deny_id, &mut g.deny_draft);
            g.edited |= r.changed();
            let disabled = snap.disabled;
            if r.lost_focus() {
                commit_deny = g.pending_patterns();
            }
            ui.add_space(12.0);
            let label = if disabled {
                st("shell_env_enable")
            } else {
                st("shell_env_disable")
            };
            if kit::link_btn(ui, label, 13.0, t_.c.accent_primary, t_.c.accent_text).clicked() {
                toggle_disabled = Some(!disabled);
            }
        });
    if let Some(p) = commit_deny {
        send(s, Cmd::SetShellEnvDenylist(p));
    } else if reload {
        send(s, Cmd::ReloadShellEnv);
    }
    if let Some(d) = toggle_disabled {
        if let Some(snap) = s.settings_ui.workspace.shell.snapshot.as_mut() {
            snap.disabled = d;
        }
        send(s, Cmd::SetShellEnvDisabled(d));
    }
}

/// Four 16px lines, 8px padding and a one-pixel border on each edge.
fn deny_field(ui: &mut Ui, t: &ThemeTokens, id: Id, buf: &mut String) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.), Sense::hover());
    let border = if ui.memory(|m| m.has_focus(id)) {
        t.c.focus_ring
    } else {
        t.c.divider
    };
    ui.painter().rect(
        rect,
        radius(t.radii.sm),
        t.c.sidebar_bg,
        Stroke::new(1., border),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink(9.);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child.shrink_clip_rect(inner);
    egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .max_height(inner.height())
        .min_scrolled_height(0.)
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.add_sized(
                inner.size(),
                egui::TextEdit::multiline(buf)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_rows(4)
                    .font(mono(12., Weight::Regular))
                    .text_color(t.c.text_primary)
                    .hint_text(
                        egui::RichText::new("AWS_*\nSTRIPE_*")
                            .font(mono(12., Weight::Regular))
                            .color(t.c.text_dim),
                    ),
            )
        })
        .inner
}

/// The card's `h4` (16px / 600), 8px under the block above.
fn heading(ui: &mut Ui, t_: &ThemeTokens, s: &str) {
    ui.add_space(4.0);
    let g = widgets::galley_wrapped(
        ui,
        s,
        sans(16.0, Weight::SemiBold),
        t_.c.text_primary,
        ui.available_width(),
        22.4,
    );
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    ui.painter().galley(r.min, g, t_.c.text_primary);
}

/// `.cardSubtitle`: 12px muted on an 18.6px line, 8px below.
fn subtitle(ui: &mut Ui, t_: &ThemeTokens, s: &str) {
    let g = widgets::galley_wrapped(
        ui,
        s,
        sans(12.0, Weight::Regular),
        t_.c.text_muted,
        ui.available_width(),
        18.6,
    );
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    ui.painter().galley(r.min, g, t_.c.text_muted);
    ui.add_space(8.0);
}

/// `.iconButton` in the card (1px `--divider`, radius sm, 12px).
fn outline_btn(ui: &mut Ui, t_: &ThemeTokens, label: &str) -> egui::Response {
    let g = galley(ui, label, sans(12.0, Weight::Regular), t_.c.text_primary);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 25.), Sense::click());
    let bg = if resp.hovered() {
        t_.c.hover_bg
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect(
        r,
        radius(t_.radii.sm),
        bg,
        Stroke::new(1.0, t_.c.divider),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(r.left() + 9.0, r.center().y - g.size().y / 2.),
        g,
        t_.c.text_primary,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// `.varList`: name, masked (or revealed) value, show / hide.
fn var_list(
    ui: &mut Ui,
    t_: &ThemeTokens,
    vars: &[ShellVar],
    prefix: &str,
    revealed: &mut HashSet<String>,
) {
    let font = mono(12., Weight::Regular);
    for v in vars {
        let key = format!("{prefix}{}", v.name);
        let open = revealed.contains(&key);
        let label = if open {
            st("shell_env_hide")
        } else {
            st("shell_env_show")
        };
        let button = galley(ui, label, font.clone(), t_.c.text_primary);
        let btn_w = (button.size().x + 18.).min(ui.available_width());
        let col = ((ui.available_width() - btn_w - 16.) / 2.).max(1.);
        let name = widgets::galley_wrapped(ui, &v.name, font.clone(), t_.c.text_primary, col, 18.6);
        let value = widgets::galley_wrapped(
            ui,
            if open {
                &v.value
            } else {
                "●●●●●●●●●●"
            },
            font.clone(),
            t_.c.text_muted,
            col,
            18.6,
        );
        let h = name.size().y.max(value.size().y).max(26.);
        let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        if ui.is_rect_visible(row) {
            let p = ui.painter();
            p.galley(
                row.left_center() - vec2(0., name.size().y / 2.),
                name,
                t_.c.text_primary,
            );
            p.galley(
                row.left_center() + vec2(col + 8., -value.size().y / 2.),
                value,
                t_.c.text_muted,
            );
            let rect = egui::Rect::from_center_size(
                row.right_center() - vec2(btn_w / 2., 0.),
                vec2(btn_w, 26.),
            );
            let action = ui
                .interact(rect, response.id.with(&key), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let bg = if action.hovered() {
                t_.c.hover_bg
            } else {
                egui::Color32::TRANSPARENT
            };
            p.rect(
                rect,
                radius(t_.radii.sm),
                bg,
                Stroke::new(1., t_.c.divider),
                egui::StrokeKind::Inside,
            );
            p.galley(
                rect.center() - button.size() / 2.,
                button,
                t_.c.text_primary,
            );
            if action.clicked() && !revealed.remove(&key) {
                revealed.insert(key);
            }
        }
        ui.add_space(4.);
    }
    ui.add_space(4.);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_shell_values_never_reveals_replacements_or_discards_edits() {
        let mut g = ShellState {
            requested: true,
            ..Default::default()
        };
        let snap = ShellEnvSnapshot {
            denied_user: vec!["OLD_*".into()],
            ..Default::default()
        };
        g.loaded(snap.clone());
        assert_eq!(g.deny_draft, "OLD_*");
        assert_eq!(g.pending_patterns(), None);
        g.revealed.insert("DUMMY".into());
        g.edited = true;
        g.deny_draft = " NEW_* \n\nOTHER".into();
        g.loaded(snap);
        assert!(g.revealed.is_empty());
        assert_eq!(
            g.pending_patterns(),
            Some(vec!["NEW_*".to_owned(), "OTHER".to_owned()])
        );
        assert_eq!(g.pending_patterns(), None);
    }

    #[test]
    fn deny_draft_parses_one_glob_per_line() {
        assert_eq!(
            parse_draft(" AWS_* \n\n  STRIPE_*\n"),
            ["AWS_*", "STRIPE_*"]
        );
        assert!(parse_draft("\n  \n").is_empty());
    }

    #[test]
    fn last_refreshed_uses_seconds_minutes_hours() {
        assert_eq!(last_refreshed(0, 5_000), "—");
        assert_eq!(last_refreshed(1_000, 31_000), "30s ago");
        assert_eq!(last_refreshed(1, 150_001), "3m ago");
        assert_eq!(last_refreshed(1, 7_200_001), "2h ago");
    }
}
