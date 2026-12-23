//! The read-only presentation of a completed turn.
use super::{ThemeTokens, Weight, blocks, icons, markdown, mono, sans};
use crate::file_links::{self, Origin};
use crate::i18n::t as tr;
use crate::ui::primitives::{divider, radius, truncated};
use claudette::model::AgentConclusion;
use egui::{Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::sync::Arc;

#[derive(Default)]
struct Parser;

impl egui::cache::ComputerMut<&str, Arc<Vec<markdown::Block>>> for Parser {
    fn compute(&mut self, text: &str) -> Arc<Vec<markdown::Block>> {
        Arc::new(markdown::parse_blocks(text))
    }
}

fn caption(ui: &Ui, rect: Rect, text: &str, weight: Weight, color: egui::Color32, tracking: f32) {
    let text = egui::RichText::new(text.to_uppercase())
        .font(sans(11., weight))
        .color(color)
        .extra_letter_spacing(tracking);
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        rect.width().max(1.),
        egui::TextStyle::Body,
    );
    let top = rect.center().y - galley.size().y * 0.5;
    ui.painter().galley(pos2(rect.left(), top), galley, color);
}

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, card: &AgentConclusion) {
    super::super::interactions::card_frame(ui, t, |ui| {
        let (label, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.), Sense::hover());
        let accent = t.c.accent_primary;
        icons::paint(
            ui.painter(),
            Rect::from_center_size(label.left_center() + vec2(6., 0.), vec2(13., 13.)),
            "check",
            accent,
        );
        caption(
            ui,
            Rect::from_min_max(label.min + vec2(19., 0.), label.max),
            tr("chat", "conclusion_label"),
            Weight::Bold,
            accent,
            0.55,
        );
        ui.add_space(10.);
        if let Some(title) = card
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(title)
                        .font(sans(15., Weight::SemiBold))
                        .line_height(Some(21.))
                        .color(t.c.text_primary),
                )
                .wrap(),
            );
            ui.add_space(10.);
        }
        let body = ui.ctx().memory_mut(|m| {
            m.caches
                .cache::<egui::cache::FrameCache<Arc<Vec<markdown::Block>>, Parser>>()
                .get(card.summary.as_str())
                .clone()
        });
        markdown::render_blocks(ui, t, &body, &markdown::Style::chat(t), card.id.as_str());
        let mut artifacts = card
            .artifacts
            .iter()
            .filter(|path| !path.trim().is_empty())
            .peekable();
        if artifacts.peek().is_none() {
            return;
        }
        ui.add_space(14.);
        divider(ui, t.c.divider);
        ui.add_space(12.);
        let (label, _) = ui.allocate_exact_size(vec2(ui.available_width(), 17.), Sense::hover());
        caption(
            ui,
            label,
            tr("chat", "conclusion_artifacts"),
            Weight::SemiBold,
            t.c.text_muted,
            0.33,
        );
        ui.add_space(6.);
        let host = blocks::current_host(ui.ctx());
        for (i, path) in artifacts.enumerate() {
            if i != 0 {
                ui.add_space(4.);
            }
            artifact(ui, t, host.as_ref(), path);
        }
    });
}

fn artifact(ui: &mut Ui, t: &ThemeTokens, host: Option<&blocks::BlockHost>, path: &str) {
    let target = host.and_then(|h| file_links::resolve(h, path, Origin::Tool));
    let available = ui.available_width();
    let fg = if target.is_some() {
        t.c.accent_primary
    } else {
        t.c.text_muted
    };
    let text = truncated(ui, path, mono(12., Weight::Regular), fg, available - 18.);
    let width = (text.size().x + 18.).min(available);
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, 26.),
        if target.is_some() {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let (fill, border) = if target.is_some() && resp.hovered() {
        (fg.gamma_multiply(0.05), fg.gamma_multiply(0.3))
    } else {
        (t.c.hover_bg_subtle, t.c.divider)
    };
    ui.painter().rect(
        rect,
        radius(t.radii.sm),
        fill,
        Stroke::new(1., border),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(rect.left() + 9., rect.center().y - text.size().y * 0.5),
        text,
        fg,
    );
    let resp = resp.on_hover_text(path);
    if let (Some(host), Some(target)) = (host, target)
        && resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    {
        target.open(ui, host, false);
    }
}
