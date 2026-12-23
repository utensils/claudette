//! The "background automation is off" strip: shown when another instance
//! holds this data dir's lock (`os::data_lock`), so this window runs no
//! schedules, factories, PR polling, remote reconnects or notifications.
//! `--no-background` (benchmarks) shows nothing. Dismissal lasts for the
//! session.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Align2, Area, Context, Id, Order, vec2};

use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::ui::primitives::{Button, Level, surface_frame, text};

static DISMISSED: AtomicBool = AtomicBool::new(false);

pub fn show(ctx: &Context, t_: &ThemeTokens) {
    if DISMISSED.load(Ordering::Relaxed) {
        return;
    }
    let Some(msg) = crate::os::background::blocked().and_then(crate::os::background::banner_text)
    else {
        return;
    };
    let y = t_.layout.workspace_header_h + 8.0;
    Area::new(Id::unique("background-off-banner"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -y))
        .interactable(true)
        .show(ctx, |ui| {
            surface_frame(t_, Level::Overlay, 10.0).show(ui, |ui| {
                ui.set_max_width(620.0);
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                ui.label(text(
                    "Background automation is off",
                    Type::BodyStrong,
                    t_.c.accent_warning,
                ));
                ui.add(egui::Label::new(text(msg, Type::Caption, t_.c.text_muted)).wrap());
                if Button::new("Dismiss").small().show(ui, t_).clicked() {
                    DISMISSED.store(true, Ordering::Relaxed);
                }
            });
        });
}
