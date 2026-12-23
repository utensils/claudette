//! The file-backed blocks: `CodeBlock` (lines of a file at a commit),
//! `CompareBlock` (two files or images) and `AnnotateBlock` (an image with
//! numbered pins).

use egui::{Align2, Color32, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::Draw;
use super::frame::{BlockFrame, Caption, body_note, error_frame, foot_text, link, paragraph};
use super::host::{BlockIntent, push_intent};
use super::loader::{self, ExcerptView, LineKind, Load, Picture};
use super::spec::{AnnotateSpec, CodeSpec, CompareMode, CompareSpec};
use crate::i18n::{interpolate, word};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::radius;

const SHORT_SHA: usize = 7;
/// Most lines of a text side that are drawn.
const MAX_TEXT_LINES: usize = 200;

fn loading(ui: &mut Ui, t: &ThemeTokens, d: &Draw, caption: Caption, path: &str) {
    BlockFrame {
        kind: d.kind(),
        caption,
        source: d.source,
        copy: None,
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            body_note(
                ui,
                t,
                &interpolate(
                    word!("chat", "rich_block_loading_source"),
                    &[("path", &path)],
                ),
            )
        },
        None,
    );
}

fn short(sha: &str) -> &str {
    let mut end = sha.len().min(SHORT_SHA);
    while end > 0 && !sha.is_char_boundary(end) {
        end -= 1;
    }
    &sha[..end]
}

struct Row<'a> {
    n: Option<u32>,
    text: &'a str,
    kind: LineKind,
}

fn rows_of(ex: &ExcerptView, show_head: bool) -> Vec<Row<'_>> {
    let lines = match (&ex.head_lines, show_head) {
        (Some(h), true) => h,
        _ => &ex.lines,
    };
    if !show_head && let Some(diff) = &ex.diff {
        return diff
            .iter()
            .map(|(k, n, text)| Row {
                n: *n,
                text,
                kind: *k,
            })
            .collect();
    }
    lines
        .iter()
        .map(|(n, text)| Row {
            n: Some(*n),
            text,
            kind: LineKind::Context,
        })
        .collect()
}

pub fn code(ui: &mut Ui, t: &ThemeTokens, spec: &CodeSpec, d: &Draw) {
    let ex = match loader::excerpt(ui, d, spec) {
        Load::Error(e) => return error_frame(ui, t, d.kind(), &e, d.source, d.id),
        Load::Loading => return loading(ui, t, d, spec.path.as_str().into(), &spec.path),
        Load::Ready(e) => e,
    };
    let sha = short(&ex.commit).to_string();
    if !ex.exists_at_commit {
        return error_frame(
            ui,
            t,
            d.kind(),
            &interpolate(
                word!("chat", "rich_block_code_missing"),
                &[("path", &spec.path), ("commit", &sha)],
            ),
            d.source,
            d.id,
        );
    }
    let head_id = d.id.with("show-head");
    let mut show_head = ui.data(|m| m.get_temp::<bool>(head_id)).unwrap_or(false);
    let rows = rows_of(&ex, show_head);
    let first = ex.lines.first().map_or(spec.from, |l| l.0);
    let last = ex.lines.last().map_or(spec.to, |l| l.0);
    let copy = || rows.iter().map(|r| r.text).collect::<Vec<_>>().join("\n");
    let can_show_head = ex.changed_at_head && ex.head_lines.is_some();
    let workspace = d.host.workspace_id.clone().filter(|_| d.doc.is_none());
    let open_line = spec.highlight.map_or(first, |h| h.0) as usize;
    let mut toggled = false;
    let mut foot = |ui: &mut Ui| {
        foot_text(
            ui,
            t,
            &interpolate(word!("chat", "rich_block_code_pinned"), &[("sha", &sha)]),
        );
        // No HEAD to compare with (a document, D11): claim nothing.
        if !ex.head_commit.is_empty() {
            foot_text(ui, t, "·");
            if !ex.exists_at_head {
                foot_text(ui, t, word!("chat", "rich_block_code_gone_at_head"));
            } else if ex.changed_at_head {
                foot_text(ui, t, word!("chat", "rich_block_code_changed"));
                if can_show_head
                    && link(
                        ui,
                        t,
                        if show_head {
                            word!("chat", "rich_block_code_show_pinned")
                        } else {
                            word!("chat", "rich_block_code_show_current")
                        },
                    )
                    .clicked()
                {
                    toggled = true;
                }
            } else {
                foot_text(ui, t, word!("chat", "rich_block_code_unchanged"));
            }
        }
        if let Some(ws) = &workspace
            && link(ui, t, word!("chat", "rich_block_code_open")).clicked()
        {
            push_intent(
                ui,
                BlockIntent::OpenFile {
                    workspace_id: ws.clone(),
                    path: spec.path.clone(),
                    line: open_line,
                },
            );
        }
    };
    BlockFrame {
        kind: d.kind(),
        caption: Caption {
            text: spec.path.clone(),
            meta: Some(interpolate(
                word!("chat", "rich_block_code_range"),
                &[("sha", &sha), ("from", &first), ("to", &last)],
            )),
        },
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            let font = mono(Type::Caption.size(), Weight::Regular);
            let lh = 18.0;
            let num_w = 44.0;
            let widest = rows
                .iter()
                .map(|r| {
                    ui.painter()
                        .layout_no_wrap(r.text.to_string(), font.clone(), t.c.text_muted)
                        .size()
                        .x
                })
                .fold(0.0, f32::max);
            let w = (num_w + widest + 16.0).max(ui.available_width());
            ScrollArea::horizontal()
                .id_salt("rich-code-scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(w, lh * rows.len() as f32), Sense::hover());
                    let p = ui.painter();
                    for (i, r) in rows.iter().enumerate() {
                        let rr = Rect::from_min_size(
                            pos2(rect.left(), rect.top() + i as f32 * lh),
                            vec2(w, lh),
                        );
                        if !ui.is_rect_visible(rr) {
                            continue;
                        }
                        let highlighted = r.kind == LineKind::Context
                            && r.n.is_some_and(|n| {
                                spec.highlight.is_some_and(|(a, b)| n >= a && n <= b)
                            });
                        let (bg, fg) = match r.kind {
                            LineKind::Add => (t.c.diff_added_bg, t.c.text_primary),
                            LineKind::Del => (t.c.diff_removed_bg, t.c.text_primary),
                            LineKind::Context if highlighted => (t.c.hover_bg, t.c.text_primary),
                            LineKind::Context => (Color32::TRANSPARENT, t.c.text_muted),
                        };
                        if bg != Color32::TRANSPARENT {
                            p.rect_filled(rr, 0.0, bg);
                        }
                        if highlighted {
                            p.vline(
                                rr.left() + 1.0,
                                rr.y_range(),
                                Stroke::new(2.0, t.c.text_muted),
                            );
                        }
                        let num = match r.kind {
                            LineKind::Add => "+".to_string(),
                            LineKind::Del => "\u{2212}".to_string(),
                            LineKind::Context => r.n.map(|n| n.to_string()).unwrap_or_default(),
                        };
                        p.text(
                            pos2(rr.left() + num_w - 12.0, rr.center().y),
                            Align2::RIGHT_CENTER,
                            num,
                            font.clone(),
                            t.c.diff_line_number,
                        );
                        p.text(
                            pos2(rr.left() + num_w, rr.center().y),
                            Align2::LEFT_CENTER,
                            r.text,
                            font.clone(),
                            fg,
                        );
                    }
                });
        },
        Some(&mut foot),
    );
    if toggled {
        show_head = !show_head;
        ui.data_mut(|m| m.insert_temp(head_id, show_head));
    }
}

/// An image scaled to fit `max_w` (never up-scaled), with a hairline.
fn draw_picture(ui: &mut Ui, t: &ThemeTokens, pic: &Picture, max_w: f32, max_h: f32) -> Rect {
    let [w, h] = pic.size;
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let scale = (max_w / w).min(max_h / h).min(1.0);
    let size = vec2(w * scale, h * scale);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().image(
            pic.texture.id(),
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        ui.painter().rect_stroke(
            rect,
            radius(t.radii.sm),
            Stroke::new(1.0, t.c.data_track),
            StrokeKind::Inside,
        );
    }
    rect
}

fn text_side(ui: &mut Ui, t: &ThemeTokens, text: &str) {
    let w = ui.available_width();
    egui::Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .stroke(Stroke::new(1.0, t.c.data_track))
        .corner_radius(radius(t.radii.sm))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(w - 18.0);
            ScrollArea::vertical()
                .id_salt("rich-compare-text")
                .max_height(320.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    paragraph(
                        ui,
                        text,
                        mono(Type::Meta.size(), Weight::Regular),
                        t.c.text_primary,
                    );
                });
        });
}

fn alt_line(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(4.0);
    paragraph(
        ui,
        s,
        sans(Type::Caption.size(), Weight::Regular),
        t.c.text_dim,
    );
}

pub fn compare(ui: &mut Ui, t: &ThemeTokens, spec: &CompareSpec, d: &Draw) {
    enum Sides {
        Text(String, String),
        Image(Picture, Picture),
    }
    let sides = if spec.image {
        match (
            loader::image(ui, d, &spec.before),
            loader::image(ui, d, &spec.after),
        ) {
            (Load::Error(e), _) | (_, Load::Error(e)) => {
                return error_frame(ui, t, d.kind(), &e, d.source, d.id);
            }
            (Load::Ready(a), Load::Ready(b)) => Sides::Image(a, b),
            _ => {
                return loading(
                    ui,
                    t,
                    d,
                    word!("chat", "rich_block_caption_compare").into(),
                    &spec.before,
                );
            }
        }
    } else {
        let read = |ui: &Ui, path: &str| -> Load<String> {
            match loader::text_file(ui, d, path) {
                Load::Ready(f) if f.is_binary || f.content.is_none() => Load::Error(interpolate(
                    word!("chat", "rich_block_source_binary"),
                    &[("path", &path)],
                )),
                Load::Ready(f) => Load::Ready(
                    f.content
                        .as_deref()
                        .unwrap_or("")
                        .split('\n')
                        .take(MAX_TEXT_LINES)
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                Load::Loading => Load::Loading,
                Load::Error(e) => Load::Error(e),
            }
        };
        match (read(ui, &spec.before), read(ui, &spec.after)) {
            (Load::Error(e), _) | (_, Load::Error(e)) => {
                return error_frame(ui, t, d.kind(), &e, d.source, d.id);
            }
            (Load::Ready(a), Load::Ready(b)) => Sides::Text(a, b),
            _ => {
                return loading(
                    ui,
                    t,
                    d,
                    word!("chat", "rich_block_caption_compare").into(),
                    &spec.before,
                );
            }
        }
    };
    let names = spec.labels.clone().unwrap_or_else(|| {
        [
            word!("chat", "rich_block_compare_before").into(),
            word!("chat", "rich_block_compare_after").into(),
        ]
    });
    let split_id = d.id.with("compare-split");
    BlockFrame {
        kind: d.kind(),
        caption: word!("chat", "rich_block_caption_compare").into(),
        source: d.source,
        copy: None,
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            let label_font = sans(Type::Caption.size(), Weight::Medium);
            let slider = spec.mode == CompareMode::Slider;
            match &sides {
                Sides::Image(a, b) if slider => {
                    let mut split: f32 = ui.data(|m| m.get_temp(split_id)).unwrap_or(50.0);
                    let rect = draw_picture(ui, t, a, ui.available_width(), 480.0);
                    if ui.is_rect_visible(rect) {
                        let cut = rect.left() + rect.width() * split / 100.0;
                        let clip = Rect::from_min_max(pos2(cut, rect.top()), rect.max);
                        let uv_left = (cut - rect.left()) / rect.width().max(1.0);
                        ui.painter().with_clip_rect(clip).image(
                            b.texture.id(),
                            Rect::from_min_max(pos2(cut, rect.top()), rect.max),
                            Rect::from_min_max(pos2(uv_left, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        ui.painter().vline(
                            cut,
                            rect.y_range(),
                            Stroke::new(2.0, t.c.surface_raised),
                        );
                    }
                    ui.add_space(6.0);
                    let before = split;
                    ui.add(
                        egui::Slider::new(&mut split, 0.0..=100.0)
                            .show_value(false)
                            .text(interpolate(
                                word!("chat", "rich_block_compare_slider"),
                                &[("before", &names[0]), ("after", &names[1])],
                            )),
                    );
                    if (split - before).abs() > f32::EPSILON {
                        ui.data_mut(|m| m.insert_temp(split_id, split));
                    }
                    ui.horizontal(|ui| {
                        crate::ui::primitives::label(
                            ui,
                            crate::ui::primitives::text_font(
                                &names[0],
                                label_font.clone(),
                                t.c.text_muted,
                            ),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            crate::ui::primitives::label(
                                ui,
                                crate::ui::primitives::text_font(
                                    &names[1],
                                    label_font.clone(),
                                    t.c.text_muted,
                                ),
                            );
                        });
                    });
                    if let Some(alt) = &spec.alt {
                        alt_line(ui, t, &format!("{} / {}", alt[0], alt[1]));
                    }
                }
                _ => {
                    let w = ui.available_width();
                    let col = (w - 12.0) / 2.0;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for i in 0..2 {
                            ui.allocate_ui_with_layout(
                                vec2(col, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(col);
                                    ui.push_id(i, |ui| {
                                        paragraph(
                                            ui,
                                            &names[i],
                                            label_font.clone(),
                                            t.c.text_muted,
                                        );
                                        ui.add_space(4.0);
                                        match &sides {
                                            Sides::Image(a, b) => {
                                                draw_picture(
                                                    ui,
                                                    t,
                                                    if i == 0 { a } else { b },
                                                    col,
                                                    480.0,
                                                );
                                            }
                                            Sides::Text(a, b) => {
                                                text_side(ui, t, if i == 0 { a } else { b })
                                            }
                                        }
                                        if let Some(alt) = &spec.alt {
                                            alt_line(ui, t, &alt[i]);
                                        }
                                    });
                                },
                            );
                        }
                    });
                }
            }
        },
        None,
    );
}

pub fn annotate(ui: &mut Ui, t: &ThemeTokens, spec: &AnnotateSpec, d: &Draw) {
    let pic = match loader::image(ui, d, &spec.image) {
        Load::Error(e) => return error_frame(ui, t, d.kind(), &e, d.source, d.id),
        Load::Loading => {
            return loading(
                ui,
                t,
                d,
                word!("chat", "rich_block_caption_annotate").into(),
                &spec.image,
            );
        }
        Load::Ready(p) => p,
    };
    let copy = || {
        spec.pins
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{}. {}", i + 1, p.text))
            .collect::<Vec<_>>()
            .join("\n")
    };
    BlockFrame {
        kind: d.kind(),
        caption: word!("chat", "rich_block_caption_annotate").into(),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            let rect = draw_picture(ui, t, &pic, ui.available_width(), 560.0);
            let num_font = sans(Type::Micro.size(), Weight::SemiBold);
            let pin = |ui: &Ui, c: egui::Pos2, i: usize| {
                let p = ui.painter();
                p.circle_filled(c, 12.0, t.c.surface_raised);
                p.circle_filled(c, 10.0, t.c.text_primary);
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    num_font.clone(),
                    t.c.surface_raised,
                );
            };
            if ui.is_rect_visible(rect) {
                for (i, p) in spec.pins.iter().enumerate() {
                    let c = pos2(
                        rect.left() + rect.width() * (p.x as f32 / 100.0),
                        rect.top() + rect.height() * (p.y as f32 / 100.0),
                    );
                    pin(ui, c, i);
                }
            }
            if let Some(alt) = &spec.alt {
                alt_line(ui, t, alt);
            }
            ui.add_space(8.0);
            for (i, p) in spec.pins.iter().enumerate() {
                if i > 0 {
                    ui.add_space(6.0);
                }
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 10.0, t.c.text_primary);
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        (i + 1).to_string(),
                        num_font.clone(),
                        t.c.surface_raised,
                    );
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        paragraph(
                            ui,
                            &p.text,
                            sans(Type::Body.size(), Weight::Regular),
                            t.c.text_primary,
                        );
                    });
                });
            }
        },
        None,
    );
}
