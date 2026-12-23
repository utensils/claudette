//! Stop and Queue while the agent runs (`ComposerSendControls`), with
//! `usePendingStop`: a stop can take a while to land (a factory run's first
//! send, say), so the button says it was pressed.
use super::*;
use crate::i18n::t as tr;
use egui::{Align, Layout, UiBuilder};

/// How long a stop must be in flight before the button shows it.
const PENDING_AFTER: f64 = 0.2;
/// How long the pending state shows before a press sends another stop.
const RESEND_AFTER: f64 = PENDING_AFTER + 3.;

/// When this turn's first stop was pressed.
fn pressed_id(cs: &str) -> Id {
    Id::unique(("composer-stop", cs))
}

/// Nothing is left to stop.
pub(super) fn clear(ctx: &egui::Context, cs: &str) {
    ctx.data_mut(|d| d.remove::<f64>(pressed_id(cs)));
}

/// Seconds since the first press of this turn.
fn waiting(ctx: &egui::Context, cs: &str) -> Option<f64> {
    let at = ctx.data(|d| d.get_temp::<f64>(pressed_id(cs)))?;
    Some((ctx.input(|i| i.time) - at).max(0.))
}

/// Stop the turn, unless a stop is already on its way.
pub(super) fn press(ctx: &egui::Context, s: &mut AppState, cs: &str) {
    match waiting(ctx, cs) {
        Some(since) if since < RESEND_AFTER => return,
        Some(_) => {}
        None => {
            let now = ctx.input(|i| i.time);
            ctx.data_mut(|d| d.insert_temp(pressed_id(cs), now));
        }
    }
    s.act(Action::Stop(cs.to_owned()));
}

/// Both buttons at the right end of `bar`. Returns their width.
pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    bar: Rect,
    workspace_id: &str,
    cs: &str,
    empty: bool,
) -> f32 {
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(bar)
            .layout(Layout::right_to_left(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 6.;
    let queue = Button::primary(tr("chat", "composer_queue"))
        .enabled(!empty)
        .show(&mut row, t)
        .control_hint(tr("chat", "composer_queue_tooltip"));
    if queue.clicked() {
        s.act(Action::Send {
            workspace_id: workspace_id.into(),
            chat_session_id: cs.into(),
        });
    }
    let since = waiting(row.ctx(), cs).filter(|s| *s >= PENDING_AFTER);
    let mut label = tr("chat", "composer_stop").to_owned();
    if let Some(since) = since {
        let shown = (since - PENDING_AFTER) as u64;
        if shown >= 1 {
            label = format!("{label} {}", crate::format::format_elapsed(shown));
        }
        let next = std::time::Duration::from_millis(250);
        row.ctx().request_repaint_after(next);
    } else if waiting(row.ctx(), cs).is_some() {
        let next = std::time::Duration::from_secs_f64(PENDING_AFTER);
        row.ctx().request_repaint_after(next);
    }
    if bar.width() < 330. {
        label.clear();
    }
    let blocked = since.is_some_and(|s| s < RESEND_AFTER);
    let stop = row
        .scope(|ui| {
            if blocked {
                ui.multiply_opacity(0.35);
            }
            Button::new(&label)
                .icon("stop")
                .variant(ButtonVariant::Destructive)
                .show(ui, t)
        })
        .inner
        .control_hint(tr("chat", "stop_agent"));
    if stop.clicked() {
        press(row.ctx(), s, cs);
    }
    row.min_rect().width()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ctx: &egui::Context, time: f64, mut run: impl FnMut(&egui::Context)) {
        let input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| run(ui.ctx()));
        out.textures_delta.clear();
    }

    #[test]
    fn a_second_press_waits_and_then_sends_another_stop() {
        let ctx = egui::Context::default();
        let mut s = AppState::default();
        let stops = |time, s: &mut AppState| {
            at(&ctx, time, |ctx| press(ctx, s, "c"));
            std::mem::take(&mut s.actions).len()
        };
        assert_eq!(stops(1., &mut s), 1);
        assert_eq!(stops(1.1, &mut s), 0);
        assert_eq!(stops(4., &mut s), 0);
        assert_eq!(stops(4.3, &mut s), 1);
        clear(&ctx, "c");
        assert_eq!(stops(4.4, &mut s), 1);
    }
}
