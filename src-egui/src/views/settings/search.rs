//! `SettingsSearchResults`: hits grouped by "Group › Section" in Level-2
//! cards; a row opens its section and flashes the setting, Reset puts the
//! default back.

use egui::{CursorIcon, Id, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::registry::{ResultGroup, count_results};
use super::widgets::{self, galley, galley_wrapped, paint_card};
use crate::i18n::{t, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::radius;

/// What the user did in the results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Open {
        section: &'static str,
        setting: Option<&'static str>,
    },
    Reset(&'static str),
}

pub fn show(
    ui: &mut Ui,
    t_: &ThemeTokens,
    groups: &[ResultGroup],
    modified_only: bool,
) -> Option<Hit> {
    super::a11y::group(ui, t("settings", "search_results_label"));
    let mut hit = None;
    let total = count_results(groups);
    let count_text = if total > 0 {
        tf(
            "settings",
            "search_results_count",
            &[("count", &total), ("sections", &groups.len())],
        )
    } else if modified_only {
        t("settings", "filter_modified_empty").to_string()
    } else {
        t("settings", "search_no_results").to_string()
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    let g = galley(ui, &count_text, Type::Caption.font(), t_.c.text_muted);
    ui.painter().galley(
        pos2(r.left(), r.center().y - g.size().y / 2.0),
        g,
        t_.c.text_muted,
    );

    let w = ui.available_width();
    for group in groups {
        ui.add_space(16.0);
        // Lay the card out first to know its height.
        let text_w = w - 32.0;
        struct Laid {
            label: std::sync::Arc<egui::Galley>,
            desc: Option<std::sync::Arc<egui::Galley>>,
            value: std::sync::Arc<egui::Galley>,
            h: f32,
        }
        let mut rows: Vec<Laid> = Vec::new();
        for row in &group.rows {
            let value = galley(ui, &row.value, mono(12.5, Weight::Regular), t_.c.text_muted);
            let reset_w = if row.modified && row.def.resettable {
                60.0
            } else {
                0.0
            };
            let inner_w = text_w - value.size().x - 16.0 - reset_w;
            let label = galley(ui, row.label, sans(13.0, Weight::Medium), t_.c.text_primary);
            let desc = (!row.description.is_empty()).then(|| {
                galley_wrapped(
                    ui,
                    row.description,
                    sans(13.0, Weight::Regular),
                    t_.c.text_muted,
                    inner_w.max(80.0),
                    20.0,
                )
            });
            let h = 24.0 + 20.0 + desc.as_ref().map_or(0.0, |d| d.size().y);
            rows.push(Laid {
                label,
                desc,
                value,
                h,
            });
        }
        let path_h = 10.0 + 16.0 + 10.0 + 1.0;
        let section_h = if group.section_match { 44.0 } else { 0.0 };
        let rows_h: f32 =
            rows.iter().map(|r| r.h).sum::<f32>() + rows.len().saturating_sub(1) as f32;
        let h = path_h + section_h + rows_h + 2.0;
        let (card, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        paint_card(ui, t_, card);
        let p = ui.painter().clone();
        let pg = galley(ui, &group.path, Type::Caption.font(), t_.c.text_muted);
        p.galley(
            pos2(card.left() + 16.0, card.top() + 11.0),
            pg,
            t_.c.text_muted,
        );
        let mut y = card.top() + 1.0 + 36.0;
        p.hline(card.x_range(), y + 0.5, Stroke::new(1.0, t_.c.divider));
        y += 1.0;
        if group.section_match {
            let rr = Rect::from_min_size(pos2(card.left() + 1.0, y), vec2(w - 2.0, 44.0));
            let resp = ui
                .interact(
                    rr,
                    Id::unique(("settings-hit-section", group.section_id)),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            if resp.hovered() {
                p.rect_filled(rr, radius(0.0), t_.c.hover_bg);
            }
            let name = group.path.rsplit(" › ").next().unwrap_or_default();
            let g = galley(ui, name, sans(13.0, Weight::Medium), t_.c.text_primary);
            p.galley(
                pos2(rr.left() + 15.0, rr.center().y - g.size().y / 2.0),
                g,
                t_.c.text_primary,
            );
            if resp.clicked() {
                hit = Some(Hit::Open {
                    section: group.section_id,
                    setting: None,
                });
            }
            y += 44.0;
        }
        for (i, (row, laid)) in group.rows.iter().zip(rows).enumerate() {
            if i > 0 {
                p.hline(card.x_range(), y + 0.5, Stroke::new(1.0, t_.c.divider));
                y += 1.0;
            }
            let reset_w = if row.modified && row.def.resettable {
                60.0
            } else {
                0.0
            };
            let main =
                Rect::from_min_size(pos2(card.left() + 1.0, y), vec2(w - 2.0 - reset_w, laid.h));
            let resp = ui
                .interact(
                    main,
                    Id::unique(("settings-hit", row.def.id)),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            if resp.hovered() {
                p.rect_filled(main, radius(0.0), t_.c.hover_bg);
            }
            let lx = main.left() + 15.0;
            let lw = laid.label.size().x;
            p.galley(
                pos2(lx, y + 12.0 + (20.0 - laid.label.size().y) / 2.0),
                laid.label,
                t_.c.text_primary,
            );
            if row.modified {
                let tag = galley(
                    ui,
                    t("settings", "row_modified"),
                    sans(11.0, Weight::Medium),
                    t_.c.text_muted,
                );
                let tr = Rect::from_min_size(
                    pos2(lx + lw + 8.0, y + 14.0),
                    vec2(tag.size().x + 12.0, 16.0),
                );
                p.rect_filled(tr, radius(3.0), t_.c.hover_bg);
                p.galley(
                    pos2(tr.left() + 6.0, tr.center().y - tag.size().y / 2.0),
                    tag,
                    t_.c.text_muted,
                );
            }
            if let Some(d) = laid.desc {
                p.galley(pos2(lx, y + 32.0), d, t_.c.text_muted);
            }
            let vx = main.right() - 16.0 - laid.value.size().x;
            p.galley(
                pos2(vx, main.center().y - laid.value.size().y / 2.0),
                laid.value,
                t_.c.text_muted,
            );
            if resp.clicked() {
                hit = Some(Hit::Open {
                    section: group.section_id,
                    setting: Some(row.def.id),
                });
            }
            if reset_w > 0.0 {
                let br = Rect::from_min_size(
                    pos2(card.right() - 12.0 - 48.0, main.center().y - 13.0),
                    vec2(48.0, 26.0),
                );
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br));
                let reset = widgets::ghost_button(&mut child, t_, t("settings", "row_reset"));
                super::a11y::button(
                    &reset,
                    &tf("settings", "row_reset_aria", &[("label", &row.label)]),
                );
                if reset.clicked() {
                    hit = Some(Hit::Reset(row.def.id));
                }
            }
            y += laid.h;
        }
    }
    hit
}
