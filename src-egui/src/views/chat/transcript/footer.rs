//! One footer for all assistant fragments after a prompt. Keep the turn
//! borrowed and only concatenate its reply when the user presses Copy.
use crate::format::format_count;
use crate::i18n::t;
use crate::theme::fonts::{Weight, mono};
use crate::ui::{icons, primitives::text_font};
use claudette::model::{ChatMessage, ChatRole};
use egui::{Frame, Margin, Rect, Response, Sense, Ui, Vec2, vec2};

/// A copy button: `name` for assistive tech, `tips` before and after.
pub(super) fn copy(
    ui: &Ui,
    r: Response,
    name: &'static str,
    tips: [&'static str; 2],
    content: impl FnOnce() -> String,
) -> bool {
    let id = r.id.with("copied");
    let now = ui.input(|i| i.time);
    let copied = if r.clicked() {
        ui.ctx().copy_text(content());
        ui.data_mut(|d| d.insert_temp(id, now + 1.5));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(1500));
        true
    } else {
        ui.data(|d| d.get_temp::<f64>(id))
            .is_some_and(|end| now < end)
    };
    let name = t("chat", name);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("chat", tips[usize::from(copied)]));
    copied
}

pub(in crate::views::chat) fn elapsed(ms: i64) -> String {
    let s = (ms / 1000).max(1);
    let mut text = String::new();
    if s >= 86_400 {
        text.push_str(&format!("{}d ", s / 86_400));
    }
    if s >= 3_600 {
        text.push_str(&format!("{}h ", s / 3600 % 24));
    }
    if s >= 60 {
        text.push_str(&format!("{}m ", s / 60 % 60));
    }
    format!("{text}{}s", s % 60)
}

pub(super) fn ends_turn(messages: &[ChatMessage], i: usize) -> bool {
    messages[i].role != ChatRole::User
        && messages.get(i + 1).is_none_or(|m| m.role == ChatRole::User)
}

fn output(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .filter(|m| m.role == ChatRole::Assistant)
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
        .trim()
        .to_owned()
}

pub(super) enum Intent {
    Fork(String),
    Rollback(crate::chat_state::history::Dialog),
    SignIn(super::sign_in::Act),
    Failure(super::failure::Act),
    /// Subagents, by task.
    Stop(Vec<String>),
}

impl Intent {
    pub fn apply(self, ui: &Ui, s: &mut crate::state::AppState, ws: &str, cs: &str) {
        match self {
            Self::Fork(id) => {
                crate::chat_state::history::fork(s, ws.into(), Some(cs.into()), Some(id))
            }
            Self::Rollback(d) => s.agents.rollback = Some(d),
            Self::SignIn(act) => act.apply(s, cs),
            Self::Failure(act) => act.apply(ui, s, ws, cs),
            Self::Stop(tasks) => {
                let stop = s.agents.stop(cs, tasks);
                s.send(stop);
            }
        }
    }
}

pub(super) fn show(ui: &mut Ui, rc: &super::RowCx, index: usize) {
    let theme = rc.t;
    let messages = &rc.transcript.messages;
    let Some(start) = messages[..index]
        .iter()
        .rposition(|m| m.role == ChatRole::User)
    else {
        return;
    };
    let reply = &messages[start + 1..=index];
    let (mut input, mut out, mut ms) = (0_i64, 0_i64, 0_i64);
    let mut has_output = false;
    for m in reply.iter().filter(|m| m.role == ChatRole::Assistant) {
        input = input.saturating_add(m.input_tokens.unwrap_or_default());
        out = out.saturating_add(m.output_tokens.unwrap_or_default());
        ms = ms.saturating_add(m.duration_ms.unwrap_or_default());
        has_output |= !m.content.trim().is_empty();
    }
    let tokens = input > 0 && out > 0;
    let prompt = &messages[start];
    let actions = rc
        .transcript
        .history
        .get(&prompt.id)
        .filter(|_| !rc.archived);
    let fork = actions.and_then(|a| a.fork.as_deref());
    let rollback = actions
        .and_then(|a| a.rollback.as_ref())
        .filter(|_| rc.live.is_none());
    let buttons = has_output || fork.is_some() || rollback.is_some();
    if !buttons && !tokens && ms <= 0 {
        return;
    }
    let c = &theme.c;
    ui.add_space(-2.);
    Frame::NONE
        .inner_margin(Margin {
            top: 4,
            bottom: 2,
            left: 10,
            right: 10,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6., 2.);
            ui.spacing_mut().interact_size.y = 20.;
            ui.horizontal_wrapped(|ui| {
                let meta = |v: String| {
                    text_font(v, mono(12., Weight::Regular), c.text_dim).line_height(Some(18.6))
                };
                let dot = |ui: &mut Ui| {
                    let font = crate::theme::fonts::sans(12., Weight::Regular);
                    ui.label(text_font("·", font, c.text_faint).line_height(Some(18.6)));
                };
                if tokens {
                    ui.label(meta(format!(
                        "{} in · {} out",
                        format_count(input as f64),
                        format_count(out as f64)
                    )));
                    if ms > 0 {
                        dot(ui);
                    }
                }
                if ms > 0 {
                    ui.label(meta(elapsed(ms)));
                }
                if buttons && (tokens || ms > 0) {
                    dot(ui);
                }
                if has_output {
                    let (rect, r) = ui.allocate_exact_size(Vec2::splat(20.), Sense::click());
                    let color = if r.hovered() || r.has_focus() {
                        ui.painter().rect_filled(rect, 4., c.hover_bg_subtle);
                        c.text_primary
                    } else {
                        c.text_dim
                    };
                    let copied = copy(
                        ui,
                        r,
                        "copy_agent_output_aria",
                        ["copy_output", "copy_output_done"],
                        || output(reply),
                    );
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(rect.center(), Vec2::splat(14.)),
                        if copied { "check" } else { "copy" },
                        color,
                    );
                }
                let action = |ui: &mut Ui, icon: &str, key| {
                    crate::ui::primitives::icon_button_sized(
                        ui,
                        theme,
                        icon,
                        t("chat", key),
                        false,
                        14.,
                        3.,
                    )
                    .clicked()
                };
                if let Some(id) = fork
                    && action(ui, "fork", "fork_workspace")
                {
                    rc.intent.set(Some(Intent::Fork(id.to_owned())));
                }
                if let Some(target) = rollback
                    && action(ui, "reset", "rollback_turn")
                {
                    let dialog = crate::chat_state::history::Dialog::new(
                        prompt,
                        rc.cs,
                        &messages[messages.len() - 1].id,
                        target,
                    );
                    rc.intent.set(Some(Intent::Rollback(dialog)));
                }
            });
        });
    // The row already includes the 2px flex gap.
    ui.add_space(4.);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duration_floors_subsecond_and_retains_all_units() {
        assert_eq!(elapsed(975), "1s");
        assert_eq!(elapsed(61_980), "1m 1s");
        assert_eq!(elapsed(91_504_000), "1d 1h 25m 4s");
    }
}
