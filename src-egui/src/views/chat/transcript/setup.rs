//! SetupScriptBanner in the virtualized transcript. Results are local to
//! this session. Running notices follow the last message until completion.

use egui::{Frame, Margin, ScrollArea, Ui};
use std::time::Duration;

use super::{Row, RowKind, Transcript, hash_of};
use crate::i18n::t as tr;
use crate::setup_state::{Banner, Status};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};
use crate::ui::primitives::text_font;

pub(super) fn insert(rows: &mut Vec<Row>, tr: &Transcript, banner: &Banner) {
    let index = if matches!(banner.status, Status::Running(_)) {
        rows.len().saturating_sub(1)
    } else {
        rows.iter()
            .rposition(|row| match row.kind {
                RowKind::Header => true,
                RowKind::Message { msg, .. } => {
                    Some(&tr.messages[msg].id) == banner.after_message.as_ref()
                }
                _ => false,
            })
            .map_or(0, |i| i + 1)
    };
    rows.insert(
        index,
        Row {
            key: hash_of(("setup", banner.status)),
            kind: RowKind::Setup,
        },
    );
}

fn summary(ui: &Ui, b: &Banner) -> String {
    let status = match b.status {
        Status::Running(_) => "setup_script_status_running",
        Status::Completed => "setup_script_status_completed",
        Status::Failed => "setup_script_status_failed",
        Status::TimedOut => "setup_script_status_timed_out",
    };
    let mut label = format!(
        "{} ({}) · {}",
        tr("chat", "setup_script_label"),
        b.source,
        tr("chat", status)
    );
    if let Status::Running(start) = b.status {
        let elapsed = start.elapsed();
        if elapsed.as_secs() > 0 {
            label.push_str(&format!(" · {}s", elapsed.as_secs()));
        }
        ui.ctx().request_repaint_after(
            Duration::from_secs(1) - Duration::from_nanos(elapsed.subsec_nanos().into()),
        );
    }
    label
}

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, cs: &str, b: &Banner) {
    let label = summary(ui, b);
    super::banner::show(ui, t, cs, &label, super::banner::Source::Setup(b), |ui| {
        let c = &t.c;
        Frame::NONE
            .inner_margin(Margin {
                left: 30,
                right: 12,
                top: 12,
                bottom: 12,
            })
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt(("setup-output", cs))
                    .max_height(ui.ctx().content_rect().height() * 0.4)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(text_font(
                                &b.output,
                                mono(11.0, Weight::Regular),
                                c.text_primary,
                            ))
                            .wrap()
                            .selectable(true),
                        );
                    });
            });
    });
}
