//! Original launch command above the first page of chat. The source is
//! the redacted line in ChatSession, never a reconstruction from settings.
mod parse;

use super::banner;
use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};
use egui::{Color32, FontId, Id, Rect, Sense, Stroke, Ui, pos2, vec2};

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, cs: &str, raw: &str) {
    if let Some(cmd) = parse::cached(ui.ctx(), raw) {
        banner::show(
            ui,
            t,
            cs,
            &cmd.summary,
            banner::Source::Invocation(raw),
            |ui| detail(ui, t, &cmd),
        );
    }
}

fn cell(ui: &Ui, id: Id, r: Rect, text: &str, font: FontId, color: Color32, italic: bool) {
    if r.width() <= 0. || text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.sections[0].format.italics = italic;
    job.wrap = egui::text::TextWrapping {
        max_width: r.width(),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let g = ui.fonts_mut(|f| f.layout_job(job));
    if g.elided {
        ui.interact(r, id, Sense::hover()).on_hover_text(text);
    }
    let top = r.center().y - g.size().y * 0.5;
    ui.painter()
        .with_clip_rect(r)
        .galley(pos2(r.left(), top), g, color);
}

fn detail(ui: &mut Ui, t: &ThemeTokens, cmd: &parse::CommandLine) {
    let c = &t.c;
    let width = ui.available_width();
    let compact = width < 270.;
    let (left, right, gap) = if compact {
        (10., 10., 10.)
    } else {
        (30., 12., 18.)
    };
    let w = (width - left - right).max(1.);
    let measure = |ui: &Ui, text: &str, font: FontId| {
        ui.painter()
            .layout_no_wrap(text.into(), font, Color32::PLACEHOLDER)
            .size()
            .x
            .ceil()
    };
    ui.add_space(13.);
    let (r, resp) = ui.allocate_exact_size(vec2(width, 18.6), Sense::hover());
    let x = r.left() + left;
    let binary_font = mono(12., Weight::Medium);
    let bw = measure(ui, &cmd.binary, binary_font.clone()).min(w);
    cell(
        ui,
        resp.id.with("exe"),
        Rect::from_min_size(pos2(x, r.top()), vec2(bw, r.height())),
        &cmd.binary,
        binary_font,
        c.accent_primary,
        false,
    );
    if cmd.binary != cmd.path {
        cell(
            ui,
            resp.id.with("path"),
            Rect::from_min_size(
                pos2(x + bw + 10., r.top()),
                vec2((w - bw - 10.).max(0.), r.height()),
            ),
            &cmd.path,
            mono(11., Weight::Regular),
            c.text_faint,
            false,
        );
    }
    let y = r.bottom() + 6.5;
    ui.painter().extend(egui::Shape::dashed_line(
        &[pos2(x, y), pos2(x + w, y)],
        Stroke::new(1., c.divider),
        4.,
        3.,
    ));
    ui.add_space(13.);
    let font = mono(13., Weight::Regular);
    let prompt = cmd.prompt.as_deref().filter(|v| !v.is_empty());
    let label = tr("chat", "cli_invocation_prompt_label");
    let rows = cmd
        .flags
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_deref(), false))
        .chain(prompt.map(|p| (label, Some(p), true)));
    // Preserve the value column for standalone switches. At small widths
    // a long name must still leave room for its value and both tooltips.
    let names = rows
        .clone()
        .map(|(name, _, _)| measure(ui, name, font.clone()))
        .fold(0., f32::max)
        .min(((w - gap) * 0.5).max(1.));
    for (i, (key, value, positional)) in rows.enumerate() {
        if i > 0 {
            ui.add_space(2.);
        }
        let (r, resp) = ui.allocate_exact_size(vec2(width, 24.15), Sense::hover());
        let key_rect = Rect::from_min_size(pos2(x, r.top()), vec2(names, r.height()));
        cell(
            ui,
            resp.id.with("name"),
            key_rect,
            key,
            font.clone(),
            if positional {
                c.text_dim
            } else {
                c.accent_primary
            },
            positional,
        );
        if let Some(value) = value {
            let redacted = value == "<redacted>";
            let fg = if redacted {
                c.text_faint
            } else if positional {
                c.text_muted
            } else {
                c.text_primary
            };
            let value_rect = Rect::from_min_size(
                pos2(x + names + gap, r.top()),
                vec2((w - names - gap).max(0.), r.height()),
            );
            cell(
                ui,
                resp.id.with("value"),
                value_rect,
                value,
                font.clone(),
                fg,
                positional || redacted,
            );
        }
    }
    ui.add_space(12.);
}
