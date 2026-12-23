//! The count of problems and the server's state, in the row with the path.

use claudette::lsp::{self, Severity, State, Status};
use egui::{Rect, Sense, Ui, pos2, vec2};

use super::super::key;
use super::super::problems::tint;
use super::Do;
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::truncated;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chip {
    pub errors: usize,
    pub warnings: usize,
    /// The server, and what it does.
    pub server: String,
    pub trouble: bool,
    pub tip: String,
}

/// A server's state in words.
pub fn words(status: &Status) -> String {
    match &status.state {
        State::Starting => tr("settings", "editor_server_starting").to_owned(),
        State::Ready => status
            .busy
            .clone()
            .unwrap_or_else(|| tr("settings", "editor_server_running").to_owned()),
        State::Idle => tr("settings", "editor_server_idle").to_owned(),
        State::NotFound => tr("settings", "editor_server_not_found").to_owned(),
        State::Untrusted => tr("settings", "editor_server_untrusted").to_owned(),
        State::Failed(why) => tf("settings", "editor_server_failed", &[("error", why)]),
    }
}

/// What to show for a file, if anything.
pub fn of(s: &AppState, ws: &str, path: &str) -> Option<Chip> {
    let d = s.docs.get(&key(ws, path)).filter(|d| d.source_visible())?;
    let (errors, warnings) = d.problems.count();
    let mut chip = Chip {
        errors,
        warnings,
        ..Chip::default()
    };
    if let Some((server, _)) = lsp::for_path(path)
        && let Some(root) = &d.intel.root
        && let Some(status) = {
            let k = (ws.to_owned(), server.id, root.clone());
            s.language.status.get(&k)
        }
        // Whoever has no server for a language does not need to hear it in
        // each file. Settings says so.
        && status.state != State::NotFound
    {
        let words = words(status);
        let program = status.program.as_ref().and_then(|p| p.file_stem());
        let name = program.map_or(server.label.into(), |p| p.to_string_lossy());
        chip.trouble = matches!(status.state, State::Failed(_) | State::Untrusted);
        chip.server = match &status.state {
            State::Ready if status.busy.is_none() => name.to_string(),
            State::Failed(_) | State::Untrusted | State::Idle => name.to_string(),
            _ => format!("{name} · {words}"),
        };
        chip.tip = format!("{name} · {words}");
        if let Some(note) = &status.note {
            chip.tip = format!("{}\n{note}", chip.tip);
        }
    }
    (chip != Chip::default()).then_some(chip)
}

/// Draw it so that it ends at `end`. Returns where it starts, and what was
/// clicked.
pub fn show(ui: &Ui, t: &ThemeTokens, chip: &Chip, row: Rect, end: f32) -> (f32, Option<Do>) {
    let font = sans(11.5, Weight::Regular);
    let p = ui.painter();
    let mut x = end;
    if !chip.server.is_empty() {
        let color = if chip.trouble {
            t.c.accent_warning
        } else {
            t.c.text_dim
        };
        let room = (row.width() * 0.35).clamp(40., 260.);
        let g = truncated(ui, &chip.server, font.clone(), color, room);
        x -= g.size().x;
        let at = pos2(x, row.center().y - g.size().y / 2.);
        let hit = Rect::from_min_size(at, g.size()).expand2(vec2(4., 4.));
        p.galley(at, g, color);
        let id = ui.scope_id().with("language-server");
        ui.interact(hit, id, Sense::hover())
            .on_hover_text(&chip.tip);
        x -= 12.;
    }
    if chip.errors + chip.warnings == 0 {
        return (x, None);
    }
    let right = x;
    for (n, severity) in [
        (chip.warnings, Severity::Warning),
        (chip.errors, Severity::Error),
    ] {
        if n == 0 {
            continue;
        }
        let g = p.layout_no_wrap(n.to_string(), font.clone(), t.c.text_muted);
        x -= g.size().x;
        p.galley(pos2(x, row.center().y - g.size().y / 2.), g, t.c.text_muted);
        x -= 9.;
        p.circle_filled(pos2(x + 1., row.center().y), 3.5, tint(t, severity));
        x -= 12.;
    }
    let hit = Rect::from_min_max(pos2(x + 4., row.top()), pos2(right + 4., row.bottom()));
    let (errors, warnings) = (&chip.errors, &chip.warnings);
    let tip = tf(
        "chat",
        "editor_problem_count",
        &[("errors", errors), ("warnings", warnings)],
    );
    let resp = ui.interact(hit, ui.scope_id().with("problems"), Sense::click());
    resp.widget_info(|| {
        let role = egui::Role::Button;
        egui::WidgetInfo::labeled(role, true, tip.as_str())
    });
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip.as_str());
    (x, resp.clicked().then_some(Do::NextProblem))
}
