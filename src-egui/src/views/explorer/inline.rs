use crate::{
    explorer::Edit,
    theme::{
        ThemeTokens,
        fonts::{Type, Weight, sans},
    },
    ui::icons,
};
use egui::{Align, Id, Key, Layout, Rect, Stroke, Ui, UiBuilder, pos2, vec2};

pub(super) enum Outcome {
    Keep,
    Submit,
    Cancel,
}

pub(super) fn draw(
    ui: &mut Ui,
    t: &ThemeTokens,
    edit: &mut Edit,
    busy: bool,
    rect: Rect,
    depth: usize,
    dir: bool,
) -> Outcome {
    let left = (rect.left() + 24.0 + depth as f32 * 12.0).min(rect.right() - 105.0);
    let y = rect.center().y;
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(left + 7.0, y), vec2(14.0, 14.0)),
        if dir { "folder" } else { "file" },
        t.c.text_dim,
    );
    let r = Rect::from_min_max(
        pos2(left + 18.0, y - 10.0),
        pos2(rect.right() - 8.0, y + 10.0),
    );
    let border = if edit.error.is_some() {
        t.c.status_stopped
    } else {
        t.c.accent_primary
    };
    ui.painter().rect(
        r,
        3.0,
        t.c.chat_input_bg,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(r.shrink2(vec2(4.0, 1.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    let id = Id::unique(("explorer-edit", &edit.ws, &edit.parent, &edit.original));
    let focused = ui.memory(|m| m.has_focus(id));
    // egui would clear focus at the start of the frame, turning Escape
    // into a blur (and therefore submitting the name).
    let escape = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
    if busy {
        child.disable();
    }
    let mut output = egui::TextEdit::singleline(&mut edit.name)
        .id(id)
        .event_filter(egui::EventFilter {
            escape: true,
            horizontal_arrows: true,
            ..Default::default()
        })
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .font(sans(Type::Body.size(), Weight::Regular))
        .desired_width(child.available_width())
        .text_color(t.c.text_primary)
        .show(&mut child);
    let name = match &edit.original {
        Some(original) => {
            let file = original.rsplit('/').next().unwrap_or(original);
            crate::i18n::tf("modals", "files_rename_aria_label", &[("name", &file)])
        }
        None => crate::i18n::t("modals", "files_new_file_name_aria_label").to_string(),
    };
    crate::views::settings::a11y::label(ui.ctx(), id, &name);
    if busy {
        return Outcome::Keep;
    }
    if output.response.changed() {
        edit.error = None;
    }
    if let Some(e) = &edit.error {
        (*output.response).clone().on_hover_text(e);
    }
    if std::mem::take(&mut edit.focus) {
        output.response.request_focus();
        output
            .state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(edit.name.chars().count()),
            )));
        output.state.store(ui.ctx(), id);
    } else if escape {
        return Outcome::Cancel;
    } else if output.response.lost_focus() || (focused && ui.input(|i| i.key_pressed(Key::Enter))) {
        return Outcome::Submit;
    }
    Outcome::Keep
}
