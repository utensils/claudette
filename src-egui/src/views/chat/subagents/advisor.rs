//! `AdvisorBlock`: one advisor consultation, and its advice when readable.

use egui::{Frame, Margin, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::chat_state::AdvisorNote;
use crate::format::snippet;
use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{radius, text_font};

/// How an advisor call ended.
#[derive(Debug, PartialEq)]
enum Outcome {
    Consulting,
    Stopped,
    Consulted(Option<String>),
    Failed(String),
}

/// The live note wins; a saved result is the React app's JSON or plain text.
fn outcome(note: Option<&AdvisorNote>, result: Option<&str>, live: bool) -> Outcome {
    if let Some(code) = note.and_then(|n| n.error.clone()) {
        return Outcome::Failed(code);
    }
    if let Some(text) = note.and_then(|n| n.text.clone()) {
        return Outcome::Consulted(Some(text));
    }
    let Some(raw) = result.filter(|r| !r.is_empty()) else {
        return if live && note.is_none() {
            Outcome::Consulting
        } else if note.is_some() {
            Outcome::Consulted(None)
        } else {
            Outcome::Stopped
        };
    };
    let Ok(serde_json::Value::Object(o)) = serde_json::from_str(raw) else {
        return Outcome::Consulted(Some(raw.to_string()));
    };
    let field = |k: &str| o.get(k).and_then(|v| v.as_str());
    match field("type") {
        Some("advisor_tool_result_error") => {
            Outcome::Failed(field("error_code").unwrap_or_default().to_string())
        }
        Some("advisor_result") => Outcome::Consulted(
            field("text")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        ),
        _ => Outcome::Consulted(None),
    }
}

fn label(o: &Outcome) -> &'static str {
    tr(
        "chat",
        match o {
            Outcome::Consulting => "advisor_consulting",
            Outcome::Stopped => "advisor_stopped",
            Outcome::Consulted(_) => "advisor_consulted",
            Outcome::Failed(_) => "advisor_failed",
        },
    )
}

pub fn advisor_card(
    ui: &mut Ui,
    t: &ThemeTokens,
    id_salt: &str,
    note: Option<&AdvisorNote>,
    result: Option<&str>,
    live: bool,
) {
    let id = ui.make_persistent_id(("advisor-card", id_salt));
    let outcome = outcome(note, result, live);
    let advice = match &outcome {
        Outcome::Consulted(a) => a.as_deref(),
        _ => None,
    };
    let mut open = advice.is_some() && ui.data(|m| m.get_temp::<bool>(id)).unwrap_or(false);
    Frame::NONE
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::symmetric(10, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let sense = if advice.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), sense);
            let name = label(&outcome);
            let role = if advice.is_some() {
                egui::Role::Button
            } else {
                egui::Role::Label
            };
            resp.widget_info(|| egui::WidgetInfo::labeled(role, true, name));
            let cy = rect.center().y;
            if advice.is_some() && resp.hovered() {
                ui.painter().rect_filled(
                    rect.expand2(vec2(10.0, 0.0)),
                    radius(t.radii.md),
                    t.c.hover_bg_subtle,
                );
            }
            icons::paint(
                ui.painter(),
                Rect::from_min_size(pos2(rect.left(), cy - 7.0), Vec2::splat(14.0)),
                "advisor",
                t.c.text_muted,
            );
            ui.painter().text(
                pos2(rect.left() + 22.0, cy),
                egui::Align2::LEFT_CENTER,
                name,
                sans(12.0, Weight::Medium),
                t.c.text_dim,
            );
            if let Outcome::Failed(code) = &outcome {
                ui.painter().text(
                    pos2(rect.right() - 24.0, cy),
                    egui::Align2::RIGHT_CENTER,
                    code,
                    mono(11.0, Weight::Regular),
                    t.c.text_faint,
                );
            }
            if advice.is_some() {
                icons::paint(
                    ui.painter(),
                    Rect::from_min_size(pos2(rect.right() - 16.0, cy - 7.0), Vec2::splat(14.0)),
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    t.c.text_dim,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    open = !open;
                    super::super::transcript::hold::hold(ui);
                    ui.data_mut(|m| m.insert_temp(id, open));
                }
            }
            if open && let Some(advice) = advice {
                crate::ui::primitives::divider(ui, t.c.divider);
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(text_font(
                        snippet(advice, 2000),
                        sans(12.5, Weight::Regular),
                        t.c.text_muted,
                    ))
                    .wrap(),
                );
                ui.add_space(8.0);
            }
        });
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_consultation_reads_back_as_it_happened() {
        use claudette::agent::AdvisorResultContent as C;
        let saved = |c: C| serde_json::to_string(&c).unwrap();
        let failed = saved(C::Error {
            error_code: "max_uses_exceeded".into(),
        });
        assert_eq!(
            outcome(None, Some(&failed), false),
            Outcome::Failed("max_uses_exceeded".into())
        );
        let redacted = saved(C::Redacted { stop_reason: None });
        assert_eq!(
            outcome(None, Some(&redacted), false),
            Outcome::Consulted(None)
        );
    }

    #[test]
    fn outcomes_follow_the_react_parser() {
        assert_eq!(outcome(None, None, true), Outcome::Consulting);
        assert_eq!(outcome(None, Some(""), false), Outcome::Stopped);
        assert_eq!(
            outcome(
                None,
                Some(r#"{"type":"advisor_tool_result_error","error_code":"x"}"#),
                false
            ),
            Outcome::Failed("x".into())
        );
        assert_eq!(
            outcome(None, Some(r#"{"type":"advisor_redacted_result"}"#), false),
            Outcome::Consulted(None)
        );
        assert_eq!(
            outcome(None, Some("plain advice"), false),
            Outcome::Consulted(Some("plain advice".into()))
        );
    }
}
