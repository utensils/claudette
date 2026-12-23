//! The labelled page rows at the top of the sidebar: Dashboard, Documents and
//! Scheduled. They stay put while the workspace list scrolls.

use egui::{Rect, Sense, Ui, Vec2, pos2, vec2};

use crate::documents_state::{self, DocsAction};
use crate::i18n::{t as tr, tf};
use crate::scheduler_state::{self, SchedAction};
use crate::state::{Action, AppState, View};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::chrome::ControlHint;
use crate::ui::icons;
use crate::ui::primitives::{name_control, radius, truncated};
use crate::views::scheduler::model::{Summary, live_session, summarize, task_status};

const NS: &str = "sidebar";
const ROW_H: f32 = 32.;
const ICON: f32 = 14.;
/// The running glyph and the gap after it.
const GLYPH_GAP: f32 = 6.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    /// Neutral: dim mono.
    Count,
    NeedsYou,
    /// Led by the running glyph.
    Running,
}

/// What a row says at its right edge.
#[derive(Debug, PartialEq)]
struct Status {
    shown: String,
    /// In words, for the row's name ("4 documents").
    words: String,
    tone: Tone,
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    ui.spacing_mut().item_spacing = vec2(0., 2.);
    // On the global dashboard only, not on a project page.
    let home = s.view == View::Dashboard && s.sidebar.project.is_none();
    let label = tr(NS, "nav_dashboard");
    if row(ui, t, "dashboard", label, home, None, None) {
        s.act(Action::OpenDashboard);
    }
    // Off where documents can't run (Windows).
    if claudette::documents::settings::available() {
        let open = s.view == View::Documents;
        let count = documents_status(documents_state::sidebar_count(s));
        let label = tr(NS, "nav_documents");
        if row(ui, t, "docs", label, open, count.as_ref(), None) {
            s.act(Action::Documents(DocsAction::ToggleLibrary));
        }
    }
    scheduled(ui, s, t);
}

fn scheduled(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    // The status needs the tasks before the page has ever been opened.
    if s.hydrated {
        scheduler_state::tick(s);
        ui.ctx().request_repaint_after(scheduler_state::POLL);
    }
    let summary = summary(s);
    let open = s.view == View::Scheduler;
    let status = scheduled_status(&summary);
    let title = scheduled_title(&summary);
    let label = tr(NS, "nav_scheduled");
    if !row(ui, t, "clock", label, open, status.as_ref(), Some(&title)) {
        return;
    }
    if open {
        s.view = match s.selected_workspace {
            Some(_) => View::Workspace,
            None => View::Dashboard,
        };
    } else {
        s.act(Action::Scheduler(SchedAction::Open));
    }
}

/// One row. The status gives way first, whole or not at all, so a narrow
/// sidebar never cuts "99+" to "9"; the tooltip still says it.
fn row(
    ui: &mut Ui,
    t: &ThemeTokens,
    icon: &str,
    label: &str,
    current: bool,
    status: Option<&Status>,
    title: Option<&str>,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let name = match status {
        Some(st) => tf(
            NS,
            "nav_row_name",
            &[("label", &label), ("status", &st.words)],
        ),
        None => label.to_owned(),
    };
    name_control(&resp, &name, current);
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        if current || hovered {
            let wash = if current {
                t.c.selected_bg
            } else {
                t.c.hover_bg
            };
            ui.painter().rect_filled(rect, radius(t.radii.md), wash);
        }
        // Near the minimum width the label gets the padding.
        let (left, right, gap) = if rect.width() <= 160. {
            (6., 4., 8.)
        } else {
            (10., 12., 10.)
        };
        let mid = rect.center().y;
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + left + ICON / 2., mid), Vec2::splat(ICON));
        let tint = if current || hovered {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        icons::paint(ui.painter(), icon_rect, icon, tint);
        let from = icon_rect.right() + gap;
        let to = rect.right() - right;
        let font = Type::BodyStrong.font();
        let text = truncated(ui, label, font, t.c.text_primary, to - from);
        let free = to - from - text.size().x - gap;
        ui.painter()
            .galley(pos2(from, mid - text.size().y / 2.), text, t.c.text_primary);
        if let Some(st) = status {
            paint_status(ui, t, st, pos2(to, mid), free);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .control_hint(title.unwrap_or(&name))
        .clicked()
}

fn paint_status(ui: &Ui, t: &ThemeTokens, st: &Status, end: egui::Pos2, free: f32) {
    let caption = || sans(Type::Caption.size(), Weight::Regular);
    let (font, color) = match st.tone {
        Tone::Count => (Type::Meta.font(), t.c.text_dim),
        Tone::NeedsYou => (caption(), t.c.badge_ask),
        Tone::Running => (caption(), t.c.accent_text),
    };
    let text = ui.painter().layout_no_wrap(st.shown.clone(), font, color);
    let side = GlyphSize::X1.side();
    let lead = if st.tone == Tone::Running {
        side + GLYPH_GAP
    } else {
        0.
    };
    if lead + text.size().x > free {
        return;
    }
    let at = end - vec2(text.size().x, text.size().y / 2.);
    if st.tone == Tone::Running {
        let glyph = Rect::from_min_size(pos2(at.x - lead, end.y - side / 2.), Vec2::splat(side));
        agent_status::paint(ui, glyph, t, AgentState::Running, GlyphSize::X1, true);
    }
    ui.painter().galley(at, text, color);
}

/// Nothing at zero, 99+ above 99.
fn documents_status(total: u64) -> Option<Status> {
    (total > 0).then(|| Status {
        shown: if total > 99 {
            "99+".into()
        } else {
            total.to_string()
        },
        words: tf(NS, "nav_documents_count", &[("count", &total)]),
        tone: Tone::Count,
    })
}

/// First match wins: something needs you, then a run in progress, then how
/// many are armed.
fn scheduled_status(summary: &Summary) -> Option<Status> {
    let armed = summary.looping + summary.scheduled;
    if summary.attention > 0 {
        let words = tf(
            NS,
            "nav_scheduled_needs_you",
            &[("count", &summary.attention)],
        );
        Some(Status {
            shown: words.clone(),
            words,
            tone: Tone::NeedsYou,
        })
    } else if summary.running > 0 {
        let words = AgentState::Running.label();
        Some(Status {
            shown: words.into(),
            words: words.into(),
            tone: Tone::Running,
        })
    } else {
        (armed > 0).then(|| Status {
            shown: armed.to_string(),
            words: tf(NS, "nav_scheduled_armed", &[("count", &armed)]),
            tone: Tone::Count,
        })
    }
}

fn summary(s: &AppState) -> Summary {
    let Some(snapshot) = &s.scheduler.snapshot else {
        return Summary::default();
    };
    let status: Vec<_> = snapshot
        .tasks
        .iter()
        .map(|v| {
            task_status(
                &v.task,
                live_session(v).is_some_and(|id| s.session_running(id)),
            )
        })
        .collect();
    summarize(&snapshot.tasks, &status)
}

/// The Scheduled row's tooltip: the full breakdown.
fn scheduled_title(summary: &Summary) -> String {
    let name = tr(NS, "scheduler");
    if summary.looping + summary.scheduled == 0 && summary.attention == 0 {
        return name.into();
    }
    let status = tf(
        NS,
        "scheduler_status",
        &[
            ("looping", &summary.looping),
            ("scheduled", &summary.scheduled),
            ("attention", &summary.attention),
        ],
    );
    format!("{name} — {status}")
}

#[cfg(test)]
#[path = "nav_tests.rs"]
mod tests;
