//! The files a finished turn changed, with a short diff of each
//! (the turn edit summary card).

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use claudette::model::TurnToolActivity;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, CursorIcon, Frame, Id, Margin, Rect, Response, ScrollArea, Sense, Stroke, Ui, Vec2,
    pos2, vec2,
};

use super::tool_chip::{relative, stats};
use super::transcript::hold::hold;
use crate::chat_state::edits::{self, Edits, File, Kind};
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{paint_focus_ring, radius};
use crate::ui::syntax::{self, Flavor, Lang, LineState};
use crate::ui::{icons, text_search};

/// A finished turn's own calls never change, so their ids identify them. A
/// background agent's calls can still arrive, hence their length.
#[derive(Clone, Copy)]
struct Key<'a>(&'a [TurnToolActivity]);

impl Hash for Key<'_> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        for a in self.0 {
            (&a.id, a.input_json.len(), a.agent_tool_calls_json.len()).hash(h);
        }
    }
}

#[derive(Default)]
struct Summarizer;

impl egui::cache::ComputerMut<Key<'_>, Option<Arc<Edits>>> for Summarizer {
    fn compute(&mut self, Key(activities): Key<'_>) -> Option<Arc<Edits>> {
        let files = activities.iter().flat_map(|a| {
            let input = serde_json::from_str(&a.input_json).unwrap_or_default();
            let mut files = edits::of(&a.tool_name, &input);
            files.extend(by_agent(&a.agent_tool_calls_json));
            files
        });
        Edits::merge(files).map(Arc::new)
    }
}

/// The edits a subagent made, from the calls saved with its activity.
fn by_agent(calls_json: &str) -> Vec<File> {
    let calls: Vec<serde_json::Value> = serde_json::from_str(calls_json).unwrap_or_default();
    calls
        .iter()
        .flat_map(|c| edits::of(c["toolName"].as_str().unwrap_or_default(), &c["input"]))
        .collect()
}

pub fn show(ui: &mut Ui, t: &ThemeTokens, key: &str, activities: &[TurnToolActivity]) {
    let summary = ui.ctx().memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Option<Arc<Edits>>, Summarizer>>()
            .get(Key(activities))
            .clone()
    });
    let Some(edits) = summary else { return };
    let host = crate::ui::blocks::current_host(ui.ctx());
    let c = &t.c;
    let id = Id::unique(("turn-edits", key));
    let found = |f: &File| text_search::reveal(relative(host.as_ref(), &f.path));
    let forced = text_search::active() && edits.files.iter().any(found);
    let open = forced || ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    ui.add_space(4.);
    Frame::NONE
        .fill(c.chat_input_bg)
        .stroke(Stroke::new(1., c.divider))
        .corner_radius(radius(6.))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.set_width(ui.available_width());
            let count = edits.files.len();
            let title = tf("chat", "edit_summary_files_changed", &[("count", &count)]);
            let (rect, resp) = row(ui, t, id.with("header"), 34.);
            if resp.hovered() {
                ui.painter().rect_filled(rect, radius(5.), c.hover_bg);
            }
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &title));
            ui.painter().text(
                pos2(rect.left() + 10., rect.center().y),
                Align2::LEFT_CENTER,
                &title,
                sans(13., Weight::Medium),
                c.text_primary,
            );
            let totals = stats(ui, t, edits.added(), edits.removed(), 13.);
            let mut x = rect.right() - 10. - 14.;
            chevron(ui, pos2(x + 7., rect.center().y), open, c.text_primary);
            x -= 8. + totals.size().x;
            let y = rect.center().y - totals.size().y / 2.;
            ui.painter().galley(pos2(x, y), totals, c.text_dim);
            if resp.clicked() && !forced {
                hold(ui);
                ui.data_mut(|d| d.insert_temp(id, !open));
            }
            if !open {
                return;
            }
            for f in &edits.files {
                let y = ui.cursor().top();
                let x = ui.max_rect().x_range();
                ui.painter().hline(x, y, Stroke::new(1., c.divider));
                file(ui, t, id, f, host.as_ref());
            }
        });
    ui.add_space(4.);
}

fn row(ui: &mut Ui, t: &ThemeTokens, id: Id, height: f32) -> (Rect, Response) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect.shrink(3.), 4., t);
    }
    (rect, resp)
}

fn chevron(ui: &Ui, center: egui::Pos2, open: bool, color: egui::Color32) {
    let name = if open { "chevron-up" } else { "chevron-down" };
    let rect = Rect::from_center_size(center, Vec2::splat(14.));
    icons::paint(ui.painter(), rect, name, color);
}

fn file(
    ui: &mut Ui,
    t: &ThemeTokens,
    card: Id,
    file: &File,
    host: Option<&crate::ui::blocks::BlockHost>,
) {
    let c = &t.c;
    // One preview is open at a time.
    let shown = card.with("file");
    let id = card.with(&file.path);
    let open = ui.data(|d| d.get_temp::<Id>(shown)) == Some(id);
    let (rect, resp) = row(ui, t, id, 32.);
    let path = relative(host, &file.path);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, path));
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 0., c.hover_bg_subtle);
    }
    let y = rect.center().y;
    let toggle = pos2(rect.right() - 18., y);
    chevron(ui, toggle, open, c.text_faint);
    let mut end = rect.right() - 32.;
    let target = host.and_then(|h| {
        crate::file_links::resolve(h, &file.path, crate::file_links::Origin::Tool).zip(Some(h))
    });
    if let Some((target, host)) = target {
        let button = Rect::from_center_size(pos2(end - 12., y), Vec2::splat(24.));
        let resp = ui
            .interact(button, id.with("open"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(tr("chat", "edit_summary_open_in_editor"));
        let aria = tf(
            "chat",
            "edit_summary_open_in_editor_aria",
            &[("path", &file.path)],
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &aria));
        let mut fg = c.text_faint;
        if resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(button, radius(4.), c.hover_bg);
            fg = c.text_primary;
        }
        icons::paint(ui.painter(), button.shrink(5.), "file-edit", fg);
        if resp.clicked() {
            target.open(ui, host, false);
        }
        end -= 26.;
    }
    let count = stats(ui, t, file.added, file.removed, 12.);
    end -= 10. + count.size().x;
    let at = pos2(end, y - count.size().y / 2.);
    ui.painter().galley(at, count, c.text_dim);
    let fg = if hovered { c.text_primary } else { c.text_dim };
    let left = rect.left() + 10.;
    let font = mono(12., Weight::Regular);
    let name = text_search::truncated(ui, path, font, fg, end - 8. - left, y);
    let at = pos2(left, y - name.size().y / 2.);
    ui.painter().galley(at, name, fg);
    if resp.clicked() {
        hold(ui);
        ui.data_mut(|d| {
            if open {
                d.remove::<Id>(shown);
            } else {
                d.insert_temp(shown, id);
            }
        });
    }
    if open {
        preview(ui, t, id, file);
    }
}

fn preview(ui: &mut Ui, t: &ThemeTokens, id: Id, file: &File) {
    let c = &t.c;
    let x = ui.max_rect().x_range();
    let line = Stroke::new(1., c.divider);
    ui.painter().hline(x, ui.cursor().top(), line);
    if file.lines.is_empty() {
        Frame::NONE
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = tr("chat", "edit_summary_no_preview_lines");
                let font = mono(12., Weight::Regular);
                ui.label(crate::ui::primitives::text_font(text, font, c.text_faint));
            });
        return;
    }
    let lang = Lang::from_path(&file.path);
    ScrollArea::vertical()
        .id_salt(id)
        .max_height(320.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for l in &file.lines {
                diff_line(ui, t, lang, l);
            }
        });
}

fn diff_line(ui: &mut Ui, t: &ThemeTokens, lang: Lang, line: &edits::Line) {
    let c = &t.c;
    let width = ui.available_width();
    let font = |size| mono(size, Weight::Regular);
    let rule = Stroke::new(1., c.divider);
    if line.kind == Kind::Hunk {
        let height = if line.text.is_empty() { 8. } else { 25. };
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        p.rect_filled(rect, 0., c.hover_bg_subtle);
        p.hline(rect.x_range(), rect.top() + 0.5, rule);
        p.hline(rect.x_range(), rect.bottom() - 0.5, rule);
        let at = pos2(rect.left() + 12., rect.center().y);
        p.text(
            at,
            Align2::LEFT_CENTER,
            &line.text,
            font(11.),
            c.diff_hunk_header,
        );
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(width, 22.), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let (sign, fg) = match line.kind {
        Kind::Added => ("+", c.diff_added_text),
        Kind::Removed => ("-", c.diff_removed_text),
        _ => ("", c.text_faint),
    };
    match line.kind {
        Kind::Added => _ = p.rect_filled(rect, 0., c.diff_added_bg),
        Kind::Removed => _ = p.rect_filled(rect, 0., c.diff_removed_bg),
        _ => {}
    }
    let y = rect.center().y;
    for (i, n) in [line.old, line.new].into_iter().enumerate() {
        let right = rect.left() + 40. * (i + 1) as f32;
        p.vline(right - 0.5, rect.y_range(), rule);
        if let Some(n) = n {
            let at = pos2(right - 8., y);
            p.text(at, Align2::RIGHT_CENTER, n, font(12.), c.diff_line_number);
        }
    }
    let at = pos2(rect.left() + 89., y);
    p.text(
        at,
        Align2::CENTER_CENTER,
        sign,
        mono(12., Weight::SemiBold),
        fg,
    );
    let mut job = LayoutJob {
        wrap: egui::text::TextWrapping::truncate_at_width((width - 102.).max(0.)),
        ..Default::default()
    };
    // Each row stands alone: the diff may start inside a comment or string.
    for (kind, text) in syntax::highlight_line(&line.text, lang, &mut LineState::default()) {
        let color = syntax::style(kind, lang, Flavor::Markdown, t).color;
        job.append(&text, 0., TextFormat::simple(font(12.), color));
    }
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let at = pos2(rect.left() + 102., y - galley.size().y / 2.);
    p.galley(at, galley, c.text_primary);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_with_edits_draws_and_one_without_takes_no_room() {
        let call = |id: &str, tool: &str, input: serde_json::Value| TurnToolActivity {
            input_json: input.to_string(),
            ..crate::backend::turn::new_activity(id, tool, 0, 0)
        };
        let edit = serde_json::json!({"file_path": "a.rs", "old_string": "x", "new_string": "y"});
        let edits = [call("1", "Edit", edit.clone()), call("2", "Edit", edit)];
        let read = [call("3", "Read", serde_json::json!({"file_path": "a.rs"}))];
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let ctx = egui::Context::default();
        let height = |calls: &[TurnToolActivity]| {
            let mut height = 0.;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let top = ui.cursor().top();
                show(ui, &t, "turn", calls);
                height = ui.cursor().top() - top;
            });
            out.textures_delta.clear();
            height
        };
        assert_eq!(height(&read), 0.);
        let closed = height(&edits);
        assert!(closed > 34.);
        ctx.data_mut(|d| d.insert_temp(Id::unique(("turn-edits", "turn")), true));
        assert!(height(&edits) > closed + 30.);
    }

    #[test]
    fn files_edited_by_a_subagent_count_with_the_turns_own() {
        let edit = |path: &str| serde_json::json!({"file_path": path, "old_string": "x", "new_string": "y"});
        let call = |id: &str, tool: &str, input: serde_json::Value| TurnToolActivity {
            input_json: input.to_string(),
            ..crate::backend::turn::new_activity(id, tool, 0, 0)
        };
        let mut calls = [
            call("1", "Edit", edit("a.rs")),
            call("2", "Agent", serde_json::json!({"prompt": "go"})),
        ];
        let key = |calls: &[TurnToolActivity]| {
            let mut h = std::hash::DefaultHasher::new();
            Key(calls).hash(&mut h);
            h.finish()
        };
        let summary = |calls: &[TurnToolActivity]| {
            egui::cache::ComputerMut::compute(&mut Summarizer, Key(calls)).unwrap()
        };
        let before = key(&calls);
        assert_eq!(summary(&calls).files.len(), 1);

        calls[1].agent_tool_calls_json = serde_json::json!([
            {"toolUseId": "n1", "toolName": "Edit", "input": edit("a.rs"), "status": "completed"},
            {"toolUseId": "n2", "toolName": "Write", "input": {"file_path": "b.rs", "content": "1\n2"}, "status": "completed"},
            {"toolUseId": "n3", "toolName": "Read", "input": {"file_path": "c.rs"}, "status": "completed"},
            {"toolUseId": "n4"},
        ])
        .to_string();
        assert_ne!(key(&calls), before, "late calls refresh the cached card");
        let edits = summary(&calls);
        let paths: Vec<_> = edits.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.rs", "b.rs"]);
        assert_eq!((edits.files[0].added, edits.files[0].removed), (2, 2));
        assert_eq!((edits.added(), edits.removed()), (4, 2));
    }
}
