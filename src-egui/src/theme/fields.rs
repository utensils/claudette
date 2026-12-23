//! egui gives every text field a minimum height but starts its text at the
//! top, so a single line sits high in its box and jumps as the placeholder
//! gives way to typing. Centre single lines; multi-line fields still start at
//! the top.

use egui::theme::{DefaultStyle, StyleProvider};
use egui::widget_style::{StyleArgs, TextEditStyle};

struct Centered;

impl StyleProvider<TextEditStyle> for Centered {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut style: TextEditStyle = DefaultStyle.style(args);
        // `None` leaves it to the field: a single line is centred.
        style.atom_layout.align2 = None;
        style
    }
}

pub fn install(ctx: &egui::Context) {
    ctx.replace_widget_theme::<TextEditStyle>(Centered);
}

#[cfg(test)]
mod tests {
    use egui::{Frame, Margin, TextEdit, pos2, vec2};

    /// How far the typed text's middle is from its field's middle.
    fn off_centre(multiline: bool) -> f32 {
        let ctx = egui::Context::default();
        super::install(&ctx);
        let mut off = 0.;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut text = "x".to_owned();
                let field = if multiline {
                    TextEdit::multiline(&mut text).desired_rows(1)
                } else {
                    TextEdit::singleline(&mut text)
                };
                let shown = egui::Area::new(egui::Id::unique("field"))
                    .fixed_pos(pos2(0., 0.))
                    .show(ui.ctx(), |ui| {
                        field
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .min_size(vec2(0., 60.))
                            .show(ui)
                    })
                    .inner;
                let text = shown.galley_pos.y + shown.galley.size().y / 2.;
                off = text - shown.response.response.rect.center().y;
            });
            out.textures_delta.clear();
        }
        off
    }

    #[test]
    fn a_single_line_is_centred_and_a_longer_field_starts_at_the_top() {
        assert!(off_centre(false).abs() <= 1., "{}", off_centre(false));
        assert!(off_centre(true) < -10., "{}", off_centre(true));
    }
}
