//! The calendar and clock behind a `datetime-local` field: a button that
//! opens a month grid with hour and minute, writing local
//! `YYYY-MM-DD HH:MM` into the text the field already edits.

use chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, Timelike};
use egui::{
    Align, DragValue, Id, Layout, PopupCloseBehavior, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    vec2,
};

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::primitives::{icon_button, radius};

const FORMAT: &str = "%Y-%m-%d %H:%M";
const CELL: Vec2 = vec2(30.0, 24.0);

/// The field's value, with the separators and seconds it accepts.
fn parse(value: &str) -> Option<NaiveDateTime> {
    let value = value.trim().replace('T', " ");
    NaiveDateTime::parse_from_str(&value, FORMAT)
        .or_else(|_| NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S"))
        .ok()
}

/// Six weeks covering `month` (its first day), starting on Sunday or Monday.
fn month_grid(month: NaiveDate, sunday_first: bool) -> impl Iterator<Item = NaiveDate> {
    let lead = if sunday_first {
        month.weekday().num_days_from_sunday()
    } else {
        month.weekday().num_days_from_monday()
    };
    let start = month - Days::new(u64::from(lead));
    (0..42).map(move |i| start + Days::new(i))
}

/// The picker button. Returns true when it wrote a new value.
pub fn button(ui: &mut Ui, t: &ThemeTokens, value: &mut String, id: Id) -> bool {
    let resp = icon_button(ui, t, "schedule", "", false);
    let month_id = id.with("month");
    let now = chrono::Local::now().naive_local();
    let current = parse(value);
    if resp.clicked() {
        // Each opening starts on the chosen date's month.
        ui.data_mut(|d| d.remove::<NaiveDate>(month_id));
    }
    let before = value.clone();
    egui::Popup::menu(&resp)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let shown = ui.data(|d| d.get_temp::<NaiveDate>(month_id));
            let month = shown.unwrap_or_else(|| {
                let day = current.unwrap_or(now).date();
                day.with_day(1).unwrap_or(day)
            });
            let next = calendar(ui, t, value, month, current.unwrap_or(now), now.date());
            ui.data_mut(|d| d.insert_temp(month_id, next));
        });
    *value != before
}

/// Draw the month and clock; returns the month to show next frame.
fn calendar(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut String,
    month: NaiveDate,
    chosen: NaiveDateTime,
    today: NaiveDate,
) -> NaiveDate {
    let mut next = month;
    let font = sans(Type::Caption.size(), Weight::Regular);
    ui.set_width(CELL.x * 7.0);
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    ui.horizontal(|ui| {
        if icon_button(ui, t, "chevron-left", "", false).clicked() {
            next = month.checked_sub_months(Months::new(1)).unwrap_or(month);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon_button(ui, t, "chevron-right", "", false).clicked() {
                next = month.checked_add_months(Months::new(1)).unwrap_or(month);
            }
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(month.format("%B %Y").to_string())
                        .font(sans(Type::Body.size(), Weight::SemiBold))
                        .color(t.c.text_primary),
                );
            });
        });
    });
    let sunday_first = crate::i18n::language() == "en";
    let text = |ui: &Ui, r: Rect, s: String, color| {
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            s,
            font.clone(),
            color,
        );
    };
    ui.horizontal(|ui| {
        for day in month_grid(month, sunday_first).take(7) {
            let (r, _) = ui.allocate_exact_size(CELL, Sense::hover());
            let mut name = day.format("%a").to_string();
            name.truncate(2);
            text(ui, r, name, t.c.text_dim);
        }
    });
    let days: Vec<NaiveDate> = month_grid(month, sunday_first).collect();
    for week in days.chunks(7) {
        ui.horizontal(|ui| {
            for &day in week {
                let (r, resp) = ui.allocate_exact_size(CELL, Sense::click());
                let selected = day == chosen.date() && !value.trim().is_empty();
                if selected {
                    ui.painter()
                        .rect_filled(r, radius(t.radii.sm), t.c.accent_bg_strong);
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(r, radius(t.radii.sm), t.c.hover_bg);
                }
                if day == today {
                    ui.painter().rect_stroke(
                        r,
                        radius(t.radii.sm),
                        Stroke::new(1.0, t.c.accent_primary),
                        StrokeKind::Inside,
                    );
                }
                let color = if day.month() == month.month() {
                    t.c.text_primary
                } else {
                    t.c.text_faint
                };
                text(ui, r, day.day().to_string(), color);
                if resp.clicked() {
                    *value = day.and_time(chosen.time()).format(FORMAT).to_string();
                    next = day.with_day(1).unwrap_or(day);
                }
            }
        });
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (mut hour, mut minute) = (chosen.hour(), chosen.minute());
        let clock = |ui: &mut Ui, v: &mut u32, max: u32| {
            ui.add(
                DragValue::new(v)
                    .range(0..=max)
                    .speed(0.2)
                    .custom_formatter(|n, _| format!("{n:02.0}")),
            )
            .changed()
        };
        let mut changed = clock(ui, &mut hour, 23);
        ui.label(egui::RichText::new(":").color(t.c.text_muted));
        changed |= clock(ui, &mut minute, 59);
        if changed && let Some(at) = chosen.date().and_hms_opt(hour, minute, 0) {
            *value = at.format(FORMAT).to_string();
        }
    });
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn the_grid_covers_the_month_from_its_first_weekday() {
        // December 2026 starts on a Tuesday.
        let sunday: Vec<_> = month_grid(day(2026, 12, 1), true).collect();
        assert_eq!(sunday[0], day(2026, 11, 29));
        assert_eq!(sunday.len(), 42);
        let monday: Vec<_> = month_grid(day(2026, 12, 1), false).collect();
        assert_eq!(monday[0], day(2026, 11, 30));
        assert!(monday.contains(&day(2026, 12, 31)));
    }

    #[test]
    fn the_field_formats_are_read() {
        let at = day(2027, 1, 12).and_hms_opt(8, 30, 0);
        assert_eq!(parse("2027-01-12 08:30"), at);
        assert_eq!(parse(" 2027-01-12T08:30:00 "), at);
        assert_eq!(parse("tomorrow"), None);
    }
}
