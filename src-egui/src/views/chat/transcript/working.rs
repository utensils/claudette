//! The status card under a running turn.

use egui::{Frame, Margin, Stroke, Ui};
use std::time::Duration;

use crate::i18n::{t as tr, tf};
use crate::state::LiveTurn;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::agent_status::{AgentState, GlyphSize, agent_status};
use crate::ui::primitives::{label, radius, text_font};

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, live: &LiveTurn) {
    let elapsed = live.started.elapsed();
    let time = match elapsed.as_secs() {
        0 => "0s".to_owned(),
        secs => super::footer::elapsed(secs as i64 * 1000),
    };
    let accent = t.c.accent_primary;
    ui.add_space(4.);
    let resp = Frame::NONE
        .fill(accent.gamma_multiply(0.03))
        .stroke(Stroke::new(1., accent.gamma_multiply(0.06)))
        .corner_radius(radius(8.))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 18.6;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.;
                ui.set_height(18.6);
                agent_status(ui, t, AgentState::Running, GlyphSize::X1);
                if live.compacting {
                    let wave = (elapsed.as_secs_f32() * std::f32::consts::TAU / 1.6).cos();
                    let fg = accent.gamma_multiply(0.85 - 0.15 * wave);
                    let font = sans(12., Weight::Medium);
                    label(ui, text_font(tr("chat", "compacting_label"), font, fg));
                } else if live.stopping {
                    let font = sans(12., Weight::Medium);
                    label(ui, text_font("Stopping", font, t.c.text_muted));
                }
                let font = mono(12., Weight::Regular);
                label(ui, text_font(time.as_str(), font, t.c.text_dim));
            });
        })
        .response;
    let key = if live.compacting {
        "compacting_aria"
    } else {
        "processing_aria"
    };
    let aria = tf("chat", key, &[("elapsed", &time)]);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &aria));
    ui.ctx().request_repaint_after(
        Duration::from_secs(1) - Duration::from_nanos(elapsed.subsec_nanos().into()),
    );
}
