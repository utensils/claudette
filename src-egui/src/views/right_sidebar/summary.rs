//! ChangesSummary and useComposerAppend. Commit is a draft, never a send.
use super::{Action, AppState, Button, ThemeTokens, Type, Ui, Weight, mono, sans, vec2};
use crate::i18n::{t as tr, tf};
use crate::ui::primitives::truncated;

fn request() -> &'static str {
    tr("chat", "rail_changes_commit_prompt")
}

fn prefill(s: &mut AppState, ws: &str) {
    let Some(cs) = s.active_session_id(ws).map(str::to_string) else {
        return;
    };
    let composer = s.composers.entry(cs.clone()).or_default();
    composer.input.shell = false;
    let draft = &mut composer.text;
    draft.truncate(draft.trim_end().len());
    if !draft.is_empty() {
        draft.push_str("\n\n");
    }
    draft.push_str(request());
    s.agents.restored_draft = Some(cs.clone());
    s.act(Action::SelectSession {
        workspace_id: ws.into(),
        chat_session_id: cs,
    });
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str) {
    let Some(changes) = s.changes.get(ws) else {
        return;
    };
    let files = changes
        .files
        .as_ref()
        .and_then(|result| result.as_deref().ok())
        .unwrap_or_default();
    let base = s
        .workspace(ws)
        .and_then(|w| s.base_branches.get(&w.repository_id))
        .filter(|base| !base.is_empty());
    if files.is_empty() {
        return;
    }
    let mut added = 0u64;
    let mut deleted = 0u64;
    let mut counts = false;
    for f in files {
        counts |= f.additions.is_some() || f.deletions.is_some();
        added += u64::from(f.additions.unwrap_or(0));
        deleted += u64::from(f.deletions.unwrap_or(0));
    }
    let mut line = Vec::new();
    if let Some(base) = base {
        let name = tf("chat", "rail_changes_vs", &[("base", &base)]);
        line.push((name, t.c.text_muted));
    }
    if counts {
        line.push((format!("+{added}"), t.c.diff_added_text));
        line.push((format!("−{deleted}"), t.c.diff_removed_text));
    }
    let (mut commit, mut review) = (false, false);
    let labels = ["rail_changes_commit", "rail_changes_review"].map(|k| tr("chat", k));
    let pad = egui::Margin {
        left: 8,
        right: 8,
        top: 8,
        bottom: 12,
    };
    egui::Frame::NONE.inner_margin(pad).show(ui, |ui| {
        let font = mono(Type::Meta.size(), Weight::Regular);
        let measure = |s: &str, font: egui::FontId| {
            let g = ui.painter().layout_no_wrap(s.into(), font, t.c.text_muted);
            g.size().x
        };
        let info = line
            .iter()
            .map(|(s, _)| measure(s, font.clone()) + 8.)
            .sum::<f32>();
        let caption = sans(Type::Caption.size(), Weight::Medium);
        let buttons = labels
            .iter()
            .map(|s| measure(s, caption.clone()) + 18.)
            .sum::<f32>()
            + 4.;
        let width = ui.available_width();
        // `flex-wrap`: the buttons take the line's end when both fit.
        let inline = info + buttons <= width;
        let room = if inline { width - buttons - 8. } else { width };
        let h = if inline { 26. } else { 16. };
        let (r, _) = ui.allocate_exact_size(vec2(width, h), egui::Sense::hover());
        let mut x = r.left();
        for (s, color) in &line {
            let left = (r.left() + room - x).max(8.);
            let g = truncated(ui, s, font.clone(), *color, left);
            let at = egui::pos2(x, r.center().y - g.size().y / 2.);
            x += g.size().x + 8.;
            ui.painter().galley(at, g, *color);
        }
        let actions = if inline {
            egui::Rect::from_min_max(egui::pos2(r.right() - buttons, r.top()), r.max)
        } else {
            ui.add_space(8.);
            ui.allocate_exact_size(vec2(width, 26.), egui::Sense::hover())
                .0
        };
        let row = egui::UiBuilder::new()
            .max_rect(actions)
            .layout(egui::Layout::left_to_right(egui::Align::Center));
        ui.scope_builder(row, |ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            commit = Button::new(labels[0])
                .small()
                .enabled(s.active_session_id(ws).is_some())
                .show(ui, t)
                .on_hover_text(tr("chat", "rail_changes_commit_title"))
                .clicked();
            review = Button::ghost(labels[1]).small().show(ui, t).clicked();
        });
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), egui::Sense::hover());
    ui.painter().rect_filled(r, 0., t.c.border_subtle);
    ui.add_space(4.);
    if review && let Some(file) = files.first() {
        s.act(Action::OpenDiff {
            workspace_id: ws.into(),
            file: file.clone(),
            layer: None,
        });
    }
    if commit {
        prefill(s, ws);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commit_appends_to_the_existing_chat_without_submitting() {
        let mut s = AppState::default();
        prefill(&mut s, "w");
        assert!(s.actions.is_empty());
        s.active_session.insert("w".into(), "chat".into());
        s.composers.entry("chat".into()).or_default().text = "  Keep me  \n".into();
        prefill(&mut s, "w");
        assert_eq!(
            s.composers["chat"].text,
            format!("  Keep me\n\n{}", request())
        );
        assert!(
            matches!(s.actions.as_slice(),[Action::SelectSession{chat_session_id,..}] if chat_session_id=="chat")
        );
        assert!(s.outbox.is_empty());
        s.composers.get_mut("chat").unwrap().text = "  \n".into();
        prefill(&mut s, "w");
        assert_eq!(s.composers["chat"].text, request());
    }
}
